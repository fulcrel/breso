//! Multi-Platform Zero-Server Outbound IM Bot & Webhook Remote Control Engine for Breso.
//!
//! Supported channels (ALL outbound from desktop — zero public IP, zero tunnel, zero relay server):
//! - **Telegram Bot**: HTTPS Long Polling (`getUpdates`) + Inline Keyboard approval buttons.
//! - **Feishu / Lark Bot**: Outbound WebSocket Long Connection (`/callback/ws/endpoint`) with pure-Rust
//!   `pbbp2.Frame` Protobuf wire codec + native Interactive Cards (`im/v1/messages`).
//! - **Discord Bot**: Outbound Gateway WebSocket v10 + Button Components.
//! - **Generic Webhook**: 1-way instant Attention push alerts (WeCom markdown / DingTalk / Feishu / custom JSON).
//!
//! Security:
//! - Every bidirectional channel enforces a 1-time 6-digit `/pair <CODE>` displayed on Breso Desktop.
//! - Unauthorized senders can NEVER execute prompts or inspect session outputs.
//! - Secrets live strictly in owner-only `0600` `config.json` and are NEVER logged.

use crate::models::{
    ImBotChannelConfig, ImBotKind, ImBotsConfig, SessionInfo, SessionStatus, UiLanguage,
};
use crate::session_manager::{extract_new_turn_lines, RemoteQuickAction, SessionManager};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message as WsMessage;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImBotStatus {
    Stopped,
    Connecting,
    Online,
    Error(String),
}

#[derive(Clone, Debug)]
pub struct ImBotsSnapshot {
    pub statuses: HashMap<ImBotKind, ImBotStatus>,
    pub pairing_code: String,
    pub config: ImBotsConfig,
    pub config_dirty_gen: u64,
}

#[derive(Debug)]
pub enum ImBotWorkspaceAction {
    ResumeSession {
        session_id: String,
    },
    ListProjectsAndAgents,
    GetSessionDiffSummary {
        session_id: String,
    },
    NewTask {
        project_query: String,
        agent_query: Option<String>,
        prompt: Option<String>,
    },
}

#[derive(Debug)]
pub enum ImBotActionReply {
    Ack,
    Text(String),
    CreatedTask(Result<(String, String), String>),
}

pub struct ImBotActionEnvelope {
    pub action: ImBotWorkspaceAction,
    pub reply: tokio::sync::oneshot::Sender<ImBotActionReply>,
}

#[derive(Clone, Debug)]
pub struct ImProjectMeta {
    pub name: String,
    pub path: String,
}

#[derive(Clone, Debug)]
pub struct ImAttentionAlert {
    pub session_id: String,
    pub project_name: String,
    pub agent_name: String,
    pub title: String,
    pub clean_tail: String,
    pub actions: Vec<RemoteQuickAction>,
}

struct ImShared {
    config: Mutex<ImBotsConfig>,
    config_dirty_gen: AtomicU64,
    statuses: Mutex<HashMap<ImBotKind, ImBotStatus>>,
    pairing_code: Mutex<String>,
    selected_sessions: Mutex<HashMap<ImBotKind, String>>,
    projects: Mutex<HashMap<String, ImProjectMeta>>,
    language: Mutex<UiLanguage>,
    sessions: Arc<SessionManager>,
    action_tx: mpsc::Sender<ImBotActionEnvelope>,
    stop: AtomicBool,
    stop_notify: Notify,
    ui_version: Arc<AtomicU64>,
}

impl ImShared {
    fn set_status(&self, kind: ImBotKind, st: ImBotStatus) {
        self.statuses
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(kind, st);
        self.ui_version.fetch_add(1, Ordering::Release);
    }

    fn is_zh(&self) -> bool {
        self.language
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_zh()
    }

    fn current_config(&self, kind: ImBotKind) -> ImBotChannelConfig {
        self.config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(kind)
            .clone()
    }

    fn is_authorized(&self, kind: ImBotKind, sender_id: &str) -> bool {
        let cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        let ch = cfg.get(kind);
        ch.allowed_ids.iter().any(|id| id == sender_id)
    }

    fn try_pair_sender(
        &self,
        kind: ImBotKind,
        code: &str,
        sender_id: &str,
        push_target: &str,
    ) -> bool {
        let expected = self
            .pairing_code
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let norm_sub: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        if !constant_time_eq(norm_sub.as_bytes(), expected.as_bytes()) {
            return false;
        }
        {
            let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
            let ch = cfg.get_mut(kind);
            if !ch.allowed_ids.iter().any(|x| x == sender_id) {
                ch.allowed_ids.push(sender_id.to_string());
            }
            if !push_target.trim().is_empty() {
                ch.push_target = Some(push_target.to_string());
            }
        }
        // Rotate pairing code after successful binding
        *self.pairing_code.lock().unwrap_or_else(|e| e.into_inner()) = generate_6digit_code();
        self.config_dirty_gen.fetch_add(1, Ordering::AcqRel);
        self.ui_version.fetch_add(1, Ordering::Release);
        true
    }

    fn remember_push_target(&self, kind: ImBotKind, push_target: &str) {
        if push_target.trim().is_empty() {
            return;
        }
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        let ch = cfg.get_mut(kind);
        if ch.push_target.as_deref() != Some(push_target) {
            ch.push_target = Some(push_target.to_string());
            self.config_dirty_gen.fetch_add(1, Ordering::AcqRel);
        }
    }
}

pub struct ImBotManagerHandle {
    runtime: Arc<tokio::runtime::Runtime>,
    shared: Arc<ImShared>,
    sleep_child: Mutex<Option<Child>>,
}

impl ImBotManagerHandle {
    pub fn start(
        runtime: &Arc<tokio::runtime::Runtime>,
        config: &ImBotsConfig,
        prevent_sleep: bool,
        language: UiLanguage,
        projects: HashMap<String, ImProjectMeta>,
        sessions: Arc<SessionManager>,
        ui_version: Arc<AtomicU64>,
    ) -> (Self, mpsc::Receiver<ImBotActionEnvelope>) {
        let (action_tx, action_rx) = mpsc::channel();
        let mut init_statuses = HashMap::new();
        for kind in ImBotKind::ALL {
            init_statuses.insert(kind, ImBotStatus::Stopped);
        }
        let shared = Arc::new(ImShared {
            config: Mutex::new(config.clone()),
            config_dirty_gen: AtomicU64::new(0),
            statuses: Mutex::new(init_statuses),
            pairing_code: Mutex::new(generate_6digit_code()),
            selected_sessions: Mutex::new(HashMap::new()),
            projects: Mutex::new(projects),
            language: Mutex::new(language),
            sessions,
            action_tx,
            stop: AtomicBool::new(false),
            stop_notify: Notify::new(),
            ui_version,
        });

        for kind in ImBotKind::ALL {
            let ch = config.get(kind);
            if !ch.enabled {
                continue;
            }
            let s = Arc::clone(&shared);
            match kind {
                ImBotKind::Telegram => {
                    runtime.spawn(async move { run_telegram_bot(s).await });
                }
                ImBotKind::Feishu => {
                    runtime.spawn(async move { run_feishu_bot(s).await });
                }
                ImBotKind::Discord => {
                    runtime.spawn(async move { run_discord_bot(s).await });
                }
                ImBotKind::Webhook => {
                    if ch.primary_secret.trim().starts_with("http") {
                        shared.set_status(ImBotKind::Webhook, ImBotStatus::Online);
                    } else {
                        shared.set_status(
                            ImBotKind::Webhook,
                            ImBotStatus::Error("Invalid webhook URL".to_string()),
                        );
                    }
                }
            }
        }

        let sleep_child = if prevent_sleep && config.any_enabled() {
            spawn_sleep_inhibitor()
        } else {
            None
        };

        (
            Self {
                runtime: Arc::clone(runtime),
                shared,
                sleep_child: Mutex::new(sleep_child),
            },
            action_rx,
        )
    }

    pub fn snapshot(&self) -> ImBotsSnapshot {
        ImBotsSnapshot {
            statuses: self
                .shared
                .statuses
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            pairing_code: self
                .shared
                .pairing_code
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            config: self
                .shared
                .config
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            config_dirty_gen: self.shared.config_dirty_gen.load(Ordering::Acquire),
        }
    }

    pub fn refresh_pairing_code(&self) {
        *self
            .shared
            .pairing_code
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = generate_6digit_code();
        self.shared.ui_version.fetch_add(1, Ordering::Release);
    }

    pub fn set_language(&self, lang: UiLanguage) {
        *self
            .shared
            .language
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = lang;
    }

    pub fn set_projects(&self, projects: HashMap<String, ImProjectMeta>) {
        *self
            .shared
            .projects
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = projects;
    }

    pub fn notify_attention(&self, alert: ImAttentionAlert) {
        let s = Arc::clone(&self.shared);
        self.runtime.spawn(async move {
            broadcast_attention_alert(&s, &alert).await;
        });
    }

    pub fn shutdown(&self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.stop_notify.notify_waiters();
        if let Some(mut child) = self
            .sleep_child
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        for kind in ImBotKind::ALL {
            self.shared.set_status(kind, ImBotStatus::Stopped);
        }
    }
}

impl Drop for ImBotManagerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// ============================================================================
// Unified Command Router & Rich Reply Model (Shared Across All IM Platforms)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImReplyTone {
    Info,
    Success,
    Warning,
    Accent,
    Danger,
}

impl ImReplyTone {
    pub const fn feishu_template(self) -> &'static str {
        match self {
            Self::Info => "blue",
            Self::Success => "green",
            Self::Warning => "orange",
            Self::Accent => "indigo",
            Self::Danger => "red",
        }
    }

    pub const fn discord_color(self) -> u32 {
        match self {
            Self::Info => 0x3B82F6,
            Self::Success => 0x22C55E,
            Self::Warning => 0xF59E0B,
            Self::Accent => 0x6366F1,
            Self::Danger => 0xEF4444,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImCardButton {
    pub label: String,
    /// `"primary"` | `"default"` | `"danger"`
    pub style: &'static str,
    /// `"use"` | `"key"` | `"tail"` | `"diff"` | `"list"` | `"projects"`
    pub action: String,
    pub session_id: String,
    pub value: String,
}

impl ImCardButton {
    pub fn encode_compact(&self) -> String {
        format!("{}:{}:{}", self.action, self.value, self.session_id)
    }
}

#[derive(Clone, Debug)]
struct PromptFollowUp {
    kind: ImBotKind,
    push_target: String,
    session_id: String,
    before_lines: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ImReply {
    pub tone: ImReplyTone,
    pub title: String,
    pub meta: Option<String>,
    pub markdown: String,
    pub code_block: Option<String>,
    pub code_lang: &'static str,
    pub footer: Option<String>,
    pub buttons: Vec<ImCardButton>,
    follow_up: Option<PromptFollowUp>,
}

impl ImReply {
    fn simple(tone: ImReplyTone, title: impl Into<String>, markdown: impl Into<String>) -> Self {
        Self {
            tone,
            title: title.into(),
            meta: None,
            markdown: markdown.into(),
            code_block: None,
            code_lang: "",
            footer: None,
            buttons: Vec::new(),
            follow_up: None,
        }
    }

    pub fn to_plain_fallback(&self) -> String {
        let mut parts = Vec::new();
        if !self.title.is_empty() {
            parts.push(self.title.clone());
        }
        if let Some(ref m) = self.meta {
            if !m.is_empty() {
                parts.push(m.clone());
            }
        }
        if !self.markdown.trim().is_empty() {
            parts.push(self.markdown.trim().to_string());
        }
        if let Some(ref code) = self.code_block {
            if !code.trim().is_empty() {
                parts.push(code.trim().to_string());
            }
        }
        if let Some(ref f) = self.footer {
            if !f.is_empty() {
                parts.push(f.clone());
            }
        }
        parts.join("\n\n")
    }
}

async fn handle_incoming_im_message(
    shared: &Arc<ImShared>,
    kind: ImBotKind,
    sender_id: &str,
    push_target: &str,
    raw_text: &str,
) -> ImReply {
    let zh = shared.is_zh();
    let trimmed = strip_bot_mention(raw_text).trim().to_string();
    if trimmed.is_empty() {
        return build_help_reply(zh);
    }

    // 1. Pairing flow (`/pair <code>`)
    if let Some(rest) = trimmed
        .strip_prefix("/pair")
        .or_else(|| trimmed.strip_prefix("pair "))
    {
        let code = rest.trim();
        if shared.try_pair_sender(kind, code, sender_id, push_target) {
            let mut rep = ImReply::simple(
                ImReplyTone::Success,
                if zh {
                    "✅ 配对成功 · Breso 远程控制已就绪"
                } else {
                    "✅ Paired · Breso Remote Ready"
                },
                if zh {
                    "已授权当前账号控制你的 Breso 桌面端。\n\n• 点击下方按钮查看任务或项目\n• 直接发送文字或语音指令，Agent 完成后会自动回传结果卡片"
                } else {
                    "This chat is now authorized to control Breso Desktop.\n\n• Tap a button below to browse tasks or projects\n• Send any text or voice prompt — results will be pushed automatically when ready"
                },
            );
            rep.buttons = vec![
                ImCardButton {
                    label: if zh {
                        "📋 查看任务".into()
                    } else {
                        "📋 Tasks".into()
                    },
                    style: "primary",
                    action: "list".into(),
                    session_id: String::new(),
                    value: String::new(),
                },
                ImCardButton {
                    label: if zh {
                        "📁 项目列表".into()
                    } else {
                        "📁 Projects".into()
                    },
                    style: "default",
                    action: "projects".into(),
                    session_id: String::new(),
                    value: String::new(),
                },
            ];
            return rep;
        }
        return ImReply::simple(
            ImReplyTone::Danger,
            if zh {
                "❌ 配对码无效"
            } else {
                "❌ Invalid Pairing Code"
            },
            if zh {
                "配对码错误或已过期，请在 Breso 桌面端 **设置 → 手机远程** 查看最新 6 位配对码。"
            } else {
                "Invalid or expired code. Check the 6-digit code in **Breso Desktop → Settings → Mobile Remote**."
            },
        );
    }

    // 2. Authorization gate (strangers can NEVER inspect or execute anything)
    if !shared.is_authorized(kind, sender_id) {
        return ImReply::simple(
            ImReplyTone::Warning,
            if zh {
                "🔒 尚未授权"
            } else {
                "🔒 Authorization Required"
            },
            if zh {
                "请先发送 `/pair <桌面端6位配对码>` 完成一次性安全绑定。"
            } else {
                "Send `/pair <6-digit code from Breso Desktop>` to link this chat."
            },
        );
    }
    shared.remember_push_target(kind, push_target);

    let lower = trimmed.to_ascii_lowercase();
    if matches!(lower.as_str(), "/help" | "/start" | "help") {
        return build_help_reply(zh);
    }

    if matches!(lower.as_str(), "/list" | "/ls" | "list") {
        return format_session_list(shared, kind, zh);
    }

    if matches!(lower.as_str(), "/projects" | "/proj") {
        return format_projects_reply(shared, zh).await;
    }

    if matches!(lower.as_str(), "/diff" | "/changes") {
        return format_diff_reply(shared, kind, zh).await;
    }

    if let Some(rest) = trimmed.strip_prefix("/new") {
        let args = rest.trim();
        let Some((project_query, agent_query, prompt)) = parse_new_task_args(args) else {
            return ImReply::simple(
                ImReplyTone::Info,
                if zh {
                    "➕ 新建任务用法"
                } else {
                    "➕ Start a New Task"
                },
                if zh {
                    "用法：`/new <项目名> [agent] [初始指令]`\n\n示例：\n• `/new breso claude 检查最新单测`\n• `/new breso 跑一遍 clippy`（自动使用项目默认 Agent）"
                } else {
                    "Usage: `/new <project> [agent] [initial prompt]`\n\nExamples:\n• `/new breso claude run unit tests`\n• `/new breso check clippy` (uses project's default agent)"
                },
            );
        };
        return match dispatch_workspace_action(
            shared,
            ImBotWorkspaceAction::NewTask {
                project_query,
                agent_query,
                prompt,
            },
        )
        .await
        {
            Some(ImBotActionReply::CreatedTask(Ok((new_sid, summary)))) => {
                shared
                    .selected_sessions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(kind, new_sid.clone());
                let mut rep = ImReply::simple(
                    ImReplyTone::Success,
                    if zh {
                        format!("🚀 已启动新任务 · {summary}")
                    } else {
                        format!("🚀 Started New Task · {summary}")
                    },
                    if zh {
                        "已自动切换为当前操控任务，执行完成或需要审批时将自动通知你。"
                    } else {
                        "Switched to this task. I'll push a result card when it finishes or needs approval."
                    },
                );
                rep.buttons = vec![
                    ImCardButton {
                        label: if zh {
                            "🔄 查看输出".into()
                        } else {
                            "🔄 View Output".into()
                        },
                        style: "primary",
                        action: "tail".into(),
                        session_id: new_sid.clone(),
                        value: String::new(),
                    },
                    ImCardButton {
                        label: if zh {
                            "📋 任务列表".into()
                        } else {
                            "📋 Tasks".into()
                        },
                        style: "default",
                        action: "list".into(),
                        session_id: String::new(),
                        value: String::new(),
                    },
                ];
                rep.follow_up = Some(PromptFollowUp {
                    kind,
                    push_target: push_target.to_string(),
                    session_id: new_sid,
                    before_lines: Vec::new(),
                });
                rep
            }
            Some(ImBotActionReply::CreatedTask(Err(e))) => ImReply::simple(
                ImReplyTone::Danger,
                if zh {
                    "❌ 创建任务失败"
                } else {
                    "❌ Failed to Start Task"
                },
                e,
            ),
            _ => ImReply::simple(
                ImReplyTone::Danger,
                if zh {
                    "⏱ 创建任务超时"
                } else {
                    "⏱ Timed Out"
                },
                if zh {
                    "桌面端未及时响应，请稍后重试。"
                } else {
                    "Desktop workspace did not respond in time."
                },
            ),
        };
    }

    if let Some(arg) = trimmed.strip_prefix("/use ") {
        return switch_active_session(shared, kind, arg.trim(), zh);
    }

    if matches!(lower.as_str(), "/tail" | "/status" | "tail") {
        return format_active_tail(shared, kind, zh);
    }

    // Quick approval / control keys
    if let Some(key) = map_im_slash_key(&lower) {
        return send_quick_key_via_im(shared, kind, push_target, key, zh).await;
    }

    // Mobile ergonomics: when active task is waiting for approval (`Attention`), allow bare `y`/`n`/`1`..`4`
    if let Some(sid) = resolve_target_session_id(shared, kind) {
        let is_attention = shared
            .sessions
            .get(&sid)
            .is_some_and(|s| s.info_snapshot().status == SessionStatus::Attention);
        if is_attention {
            if let Some(key) = map_bare_attention_reply(&lower) {
                return send_quick_key_via_im(shared, kind, push_target, key, zh).await;
            }
        }
    }

    // Default: inject plain text instruction into the currently selected task + auto-push reply!
    send_prompt_via_im(shared, kind, push_target, &trimmed, zh).await
}

async fn handle_im_card_action(
    shared: &Arc<ImShared>,
    kind: ImBotKind,
    sender_id: &str,
    push_target: &str,
    action: &str,
    session_id: &str,
    value: &str,
) -> ImReply {
    let zh = shared.is_zh();
    if !shared.is_authorized(kind, sender_id) {
        return ImReply::simple(
            ImReplyTone::Warning,
            if zh {
                "🔒 未授权操作"
            } else {
                "🔒 Unauthorized"
            },
            if zh {
                "请先发送 `/pair <配对码>` 完成绑定。"
            } else {
                "Send `/pair <code>` first to authorize."
            },
        );
    }
    shared.remember_push_target(kind, push_target);
    if !session_id.is_empty() && shared.sessions.get(session_id).is_some() {
        shared
            .selected_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(kind, session_id.to_string());
    }
    match action {
        "list" => format_session_list(shared, kind, zh),
        "projects" => format_projects_reply(shared, zh).await,
        "diff" => format_diff_reply(shared, kind, zh).await,
        "use" | "tail" => format_active_tail(shared, kind, zh),
        "key" if !value.is_empty() => {
            send_quick_key_via_im(shared, kind, push_target, value, zh).await
        }
        _ => format_active_tail(shared, kind, zh),
    }
}

async fn handle_im_callback_data(
    shared: &Arc<ImShared>,
    kind: ImBotKind,
    sender_id: &str,
    push_target: &str,
    callback_data: &str,
) -> ImReply {
    let mut parts = callback_data.splitn(3, ':');
    let action = parts.next().unwrap_or("tail");
    let value = parts.next().unwrap_or("");
    let sid = parts.next().unwrap_or("");
    handle_im_card_action(shared, kind, sender_id, push_target, action, sid, value).await
}

fn sorted_sessions(shared: &ImShared) -> Vec<SessionInfo> {
    let mut infos: Vec<_> = shared.sessions.list_infos().into_values().collect();
    infos.sort_by(|a, b| {
        let rank = |s: &SessionInfo| match s.status {
            SessionStatus::Attention => 0,
            SessionStatus::Running => 1,
            _ if s.is_live => 2,
            _ => 3,
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| b.created_at.cmp(&a.created_at))
    });
    infos
}

fn shorten_home_path(raw: &str) -> String {
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() && raw.starts_with(&home) {
            return format!("~{}", &raw[home.len()..]);
        }
    }
    raw.to_string()
}

fn resolve_session_context(
    shared: &ImShared,
    info: &SessionInfo,
) -> (String, String, Option<String>) {
    let meta = shared
        .projects
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&info.project_id)
        .cloned();
    let project_name = meta
        .as_ref()
        .map(|m| m.name.clone())
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| {
            std::path::Path::new(&info.cwd)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Workspace")
                .to_string()
        });
    let raw_dir = if info.cwd.trim().is_empty() {
        meta.as_ref().map(|m| m.path.as_str()).unwrap_or("")
    } else {
        info.cwd.as_str()
    };
    let short_dir = if let Some(host) = info.target.ssh_host() {
        format!("SSH {host}:{raw_dir}")
    } else {
        shorten_home_path(raw_dir)
    };
    let branch = info
        .worktree_branch
        .clone()
        .or_else(|| info.git_branch.clone())
        .filter(|b| !b.trim().is_empty());
    (project_name, short_dir, branch)
}

fn format_session_meta_line(shared: &ImShared, info: &SessionInfo, include_title: bool) -> String {
    let (proj, short_dir, branch) = resolve_session_context(shared, info);
    let mut segs = vec![
        format!("📁 **{proj}**"),
        format!("🤖 `{}`", info.agent_name),
    ];
    if let Some(br) = branch {
        segs.push(format!("🌿 `{br}`"));
    }
    segs.push(format!("`{short_dir}`"));
    let mut line = segs.join("  ·  ");
    if include_title
        && !info.title.trim().is_empty()
        && !info.title.eq_ignore_ascii_case(&info.agent_name)
    {
        line.push_str(&format!("\n{}", truncate_im_text(info.title.trim(), 90)));
    }
    line
}

fn status_badge(info: &SessionInfo, zh: bool) -> (&'static str, &'static str, ImReplyTone) {
    match info.status {
        SessionStatus::Attention => (
            "🟠",
            if zh { "等待审批" } else { "Waiting" },
            ImReplyTone::Warning,
        ),
        SessionStatus::Running | SessionStatus::Starting => (
            "🟢",
            if zh { "运行中" } else { "Running" },
            ImReplyTone::Info,
        ),
        _ if info.is_live => ("⚪", if zh { "就绪" } else { "Idle" }, ImReplyTone::Accent),
        _ => (
            "💤",
            if zh { "休眠" } else { "Dormant" },
            ImReplyTone::Accent,
        ),
    }
}

fn resolve_target_session_id(shared: &ImShared, kind: ImBotKind) -> Option<String> {
    let saved = shared
        .selected_sessions
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&kind)
        .cloned();
    if let Some(ref sid) = saved {
        if shared.sessions.get(sid).is_some() {
            return Some(sid.clone());
        }
    }
    let list = sorted_sessions(shared);
    let pick = list.first()?.id.clone();
    shared
        .selected_sessions
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(kind, pick.clone());
    Some(pick)
}

fn format_session_list(shared: &ImShared, kind: ImBotKind, zh: bool) -> ImReply {
    let list = sorted_sessions(shared);
    if list.is_empty() {
        let mut rep = ImReply::simple(
            ImReplyTone::Info,
            if zh {
                "📋 Breso 任务总览"
            } else {
                "📋 Breso Tasks"
            },
            if zh {
                "当前没有打开任何 Agent 任务。发送 `/projects` 查看可用项目，或 `/new <项目名>` 远程新建任务。"
            } else {
                "No tasks found on Breso Desktop. Send `/projects` or `/new <project>` to launch one."
            },
        );
        rep.buttons = vec![ImCardButton {
            label: if zh {
                "📁 查看项目".into()
            } else {
                "📁 Projects".into()
            },
            style: "primary",
            action: "projects".into(),
            session_id: String::new(),
            value: String::new(),
        }];
        return rep;
    }

    let active = resolve_target_session_id(shared, kind);
    // Group visible tasks by project while keeping priority order of first appearance
    let mut group_order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<(usize, SessionInfo)>> = HashMap::new();
    for (idx, s) in list.iter().take(12).enumerate() {
        let key = if s.project_id.is_empty() {
            s.cwd.clone()
        } else {
            s.project_id.clone()
        };
        if !groups.contains_key(&key) {
            group_order.push(key.clone());
        }
        groups.entry(key).or_default().push((idx + 1, s.clone()));
    }

    let mut sections: Vec<String> = Vec::new();
    let mut buttons: Vec<ImCardButton> = Vec::new();
    for gkey in &group_order {
        let Some(items) = groups.get(gkey) else {
            continue;
        };
        let first = &items[0].1;
        let (proj_name, short_dir, branch) = resolve_session_context(shared, first);
        let branch_tag = branch.map(|b| format!("  ·  🌿 `{b}`")).unwrap_or_default();
        let mut block = format!("**📁 {proj_name}**{branch_tag}\n`{short_dir}`");
        for (num, s) in items {
            let (dot, st_txt, _) = status_badge(s, zh);
            let is_cur = active.as_deref() == Some(s.id.as_str());
            let cur_badge = if is_cur {
                if zh {
                    "  **[当前]**"
                } else {
                    "  **[ACTIVE]**"
                }
            } else {
                ""
            };
            let title_part =
                if s.title.trim().is_empty() || s.title.eq_ignore_ascii_case(&s.agent_name) {
                    String::new()
                } else {
                    format!(" — {}", truncate_im_text(s.title.trim(), 36))
                };
            block.push_str(&format!(
                "\n{num}. {dot} **{}** ({st_txt}){title_part}{cur_badge}",
                s.agent_name
            ));

            if buttons.len() < 4 {
                let short_agent = s
                    .agent_name
                    .split_whitespace()
                    .next()
                    .unwrap_or(&s.agent_name);
                buttons.push(ImCardButton {
                    label: truncate_im_text(&format!("#{num} {proj_name} · {short_agent}"), 24),
                    style: if s.status == SessionStatus::Attention {
                        "primary"
                    } else {
                        "default"
                    },
                    action: "use".into(),
                    session_id: s.id.clone(),
                    value: num.to_string(),
                });
            }
        }
        sections.push(block);
    }

    buttons.push(ImCardButton {
        label: if zh {
            "🔄 刷新".into()
        } else {
            "🔄 Refresh".into()
        },
        style: "default",
        action: "list".into(),
        session_id: String::new(),
        value: String::new(),
    });
    buttons.push(ImCardButton {
        label: if zh {
            "📁 项目".into()
        } else {
            "📁 Projects".into()
        },
        style: "default",
        action: "projects".into(),
        session_id: String::new(),
        value: String::new(),
    });

    ImReply {
        tone: ImReplyTone::Info,
        title: if zh {
            format!("📋 Breso 任务总览（{} 个）", list.len())
        } else {
            format!("📋 Breso Tasks ({})", list.len())
        },
        meta: None,
        markdown: sections.join("\n\n"),
        code_block: None,
        code_lang: "",
        footer: Some(
            if zh {
                "点击下方按钮切换任务，或回复 `/use 编号` / `/use 项目名`；直接发文字即可向当前任务下发指令。"
            } else {
                "Tap a button or reply `/use <num|project>` to switch; send any plain text to instruct the active task."
            }
            .to_string(),
        ),
        buttons,
        follow_up: None,
    }
}

fn switch_active_session(shared: &ImShared, kind: ImBotKind, query: &str, zh: bool) -> ImReply {
    let list = sorted_sessions(shared);
    let found = if let Ok(num) = query.parse::<usize>() {
        num.checked_sub(1).and_then(|i| list.get(i))
    } else {
        let ql = query.to_ascii_lowercase();
        list.iter().find(|s| {
            let (proj_name, short_dir, _) = resolve_session_context(shared, s);
            s.id.starts_with(query)
                || proj_name.to_ascii_lowercase().contains(&ql)
                || short_dir.to_ascii_lowercase().contains(&ql)
                || s.title.to_ascii_lowercase().contains(&ql)
                || s.agent_name.to_ascii_lowercase().contains(&ql)
        })
    };
    let Some(target) = found else {
        let mut rep = ImReply::simple(
            ImReplyTone::Warning,
            if zh {
                "未找到匹配任务"
            } else {
                "No Matching Task"
            },
            if zh {
                format!("未找到匹配「{query}」的任务，请点击下方按钮查看完整任务列表。")
            } else {
                format!("No task matched '{query}'. Tap below to view all tasks.")
            },
        );
        rep.buttons = vec![ImCardButton {
            label: if zh {
                "📋 查看任务".into()
            } else {
                "📋 Tasks".into()
            },
            style: "primary",
            action: "list".into(),
            session_id: String::new(),
            value: String::new(),
        }];
        return rep;
    };
    shared
        .selected_sessions
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(kind, target.id.clone());
    format_active_tail(shared, kind, zh)
}

fn build_session_output_reply(
    shared: &ImShared,
    info: &SessionInfo,
    lines: &[String],
    detected_actions: &[RemoteQuickAction],
    is_auto_result: bool,
    zh: bool,
) -> ImReply {
    let (proj_name, _, _) = resolve_session_context(shared, info);
    let (dot, st_txt, base_tone) = status_badge(info, zh);
    let tone = if info.status == SessionStatus::Attention {
        ImReplyTone::Warning
    } else if is_auto_result {
        ImReplyTone::Success
    } else {
        base_tone
    };
    let title = if is_auto_result && info.status != SessionStatus::Attention {
        if zh {
            format!("✅ {proj_name} · 回复完成")
        } else {
            format!("✅ {proj_name} · Turn Finished")
        }
    } else {
        format!("{dot} {proj_name} · {st_txt}")
    };

    let tail_start = lines.len().saturating_sub(24);
    let body = truncate_im_text(&lines[tail_start..].join("\n"), 2200);
    let (markdown, code_block) = if body.trim().is_empty() {
        (
            if zh {
                "*（当前终端暂无新输出，可直接发送指令或稍后刷新）*".to_string()
            } else {
                "*(No new output yet — send a prompt or refresh)*".to_string()
            },
            None,
        )
    } else {
        (String::new(), Some(body))
    };

    let mut buttons: Vec<ImCardButton> = Vec::new();
    if info.status == SessionStatus::Attention {
        if !detected_actions.is_empty() {
            for a in detected_actions.iter().take(4) {
                buttons.push(ImCardButton {
                    label: truncate_im_text(&a.label, 24),
                    style: if a.style == "primary" {
                        "primary"
                    } else if a.style == "danger" {
                        "danger"
                    } else {
                        "default"
                    },
                    action: "key".into(),
                    session_id: info.id.clone(),
                    value: a.key.clone(),
                });
            }
        } else {
            buttons.push(ImCardButton {
                label: if zh {
                    "✅ 同意 (y)".into()
                } else {
                    "✅ Approve (y)".into()
                },
                style: "primary",
                action: "key".into(),
                session_id: info.id.clone(),
                value: "yes".into(),
            });
            buttons.push(ImCardButton {
                label: if zh {
                    "❌ 拒绝 (n)".into()
                } else {
                    "❌ Deny (n)".into()
                },
                style: "danger",
                action: "key".into(),
                session_id: info.id.clone(),
                value: "no".into(),
            });
        }
        buttons.push(ImCardButton {
            label: if zh {
                "⏹ 中断".into()
            } else {
                "⏹ Stop".into()
            },
            style: "danger",
            action: "key".into(),
            session_id: info.id.clone(),
            value: "ctrl_c".into(),
        });
    } else {
        buttons.push(ImCardButton {
            label: if zh {
                "🔄 刷新输出".into()
            } else {
                "🔄 Refresh".into()
            },
            style: "primary",
            action: "tail".into(),
            session_id: info.id.clone(),
            value: String::new(),
        });
        buttons.push(ImCardButton {
            label: if zh {
                "📝 查看 Diff".into()
            } else {
                "📝 Diff".into()
            },
            style: "default",
            action: "diff".into(),
            session_id: info.id.clone(),
            value: String::new(),
        });
        buttons.push(ImCardButton {
            label: if zh {
                "📋 切换任务".into()
            } else {
                "📋 Tasks".into()
            },
            style: "default",
            action: "list".into(),
            session_id: String::new(),
            value: String::new(),
        });
        if matches!(
            info.status,
            SessionStatus::Running | SessionStatus::Starting
        ) {
            buttons.push(ImCardButton {
                label: if zh {
                    "⏹ 中断".into()
                } else {
                    "⏹ Stop".into()
                },
                style: "danger",
                action: "key".into(),
                session_id: info.id.clone(),
                value: "ctrl_c".into(),
            });
        }
    }

    let footer = Some(
        if info.status == SessionStatus::Attention {
            if zh {
                "点击按钮确认，或直接回复 y / n / 1 / 2 放行；也可直接发文字继续指导。"
            } else {
                "Tap a button or reply y / n / 1 / 2 to respond, or send a follow-up prompt."
            }
        } else if zh {
            "直接发文字或语音即可继续对话，完成后自动推送结果卡片。"
        } else {
            "Send any text or voice prompt to continue — results auto-push when done."
        }
        .to_string(),
    );

    ImReply {
        tone,
        title,
        meta: Some(format_session_meta_line(shared, info, true)),
        markdown,
        code_block,
        code_lang: "",
        footer,
        buttons,
        follow_up: None,
    }
}

fn format_active_tail(shared: &ImShared, kind: ImBotKind, zh: bool) -> ImReply {
    let Some(sid) = resolve_target_session_id(shared, kind) else {
        return format_session_list(shared, kind, zh);
    };
    let Some(sess) = shared.sessions.get(&sid) else {
        return format_session_list(shared, kind, zh);
    };
    let info = sess.info_snapshot();
    let frame = sess.serialize_remote_screen(120);
    build_session_output_reply(shared, &info, &frame.clean_lines, &frame.actions, false, zh)
}

async fn format_projects_reply(shared: &ImShared, zh: bool) -> ImReply {
    let text = match dispatch_workspace_action(shared, ImBotWorkspaceAction::ListProjectsAndAgents)
        .await
    {
        Some(ImBotActionReply::Text(t)) => t,
        _ => {
            if zh {
                "无法读取桌面项目列表。".to_string()
            } else {
                "Could not read desktop projects.".to_string()
            }
        }
    };
    let mut rep = ImReply::simple(
        ImReplyTone::Info,
        if zh {
            "📁 Breso 桌面项目与可用 Agent"
        } else {
            "📁 Desktop Projects & Agents"
        },
        text,
    );
    rep.buttons = vec![ImCardButton {
        label: if zh {
            "📋 查看任务".into()
        } else {
            "📋 Tasks".into()
        },
        style: "primary",
        action: "list".into(),
        session_id: String::new(),
        value: String::new(),
    }];
    rep
}

async fn format_diff_reply(shared: &ImShared, kind: ImBotKind, zh: bool) -> ImReply {
    let Some(sid) = resolve_target_session_id(shared, kind) else {
        return format_session_list(shared, kind, zh);
    };
    let info_opt = shared.sessions.get(&sid).map(|s| s.info_snapshot());
    let raw = match dispatch_workspace_action(
        shared,
        ImBotWorkspaceAction::GetSessionDiffSummary {
            session_id: sid.clone(),
        },
    )
    .await
    {
        Some(ImBotActionReply::Text(t)) => t,
        _ => {
            return ImReply::simple(
                ImReplyTone::Danger,
                if zh {
                    "⏱ 读取 Diff 超时"
                } else {
                    "⏱ Diff Timed Out"
                },
                if zh {
                    "请稍后重试。"
                } else {
                    "Please try again shortly."
                },
            );
        }
    };

    let (title, meta) = if let Some(ref info) = info_opt {
        let (proj, _, _) = resolve_session_context(shared, info);
        (
            if zh {
                format!("📝 {proj} · 代码变更")
            } else {
                format!("📝 {proj} · Git Changes")
            },
            Some(format_session_meta_line(shared, info, false)),
        )
    } else {
        (
            if zh {
                "📝 代码变更".to_string()
            } else {
                "📝 Git Changes".to_string()
            },
            None,
        )
    };

    // Split file summary vs unified diff section (`\n--- `) for clean code-block rendering
    let (summary_md, diff_block) = if let Some(pos) = raw.find("\n--- ") {
        (
            raw[..pos].trim().to_string(),
            Some(truncate_im_text(raw[pos + 1..].trim(), 2200)),
        )
    } else {
        (raw.trim().to_string(), None)
    };

    ImReply {
        tone: ImReplyTone::Accent,
        title,
        meta,
        markdown: summary_md,
        code_block: diff_block,
        code_lang: "diff",
        footer: None,
        buttons: vec![
            ImCardButton {
                label: if zh {
                    "🔄 刷新 Diff".into()
                } else {
                    "🔄 Refresh Diff".into()
                },
                style: "primary",
                action: "diff".into(),
                session_id: sid.clone(),
                value: String::new(),
            },
            ImCardButton {
                label: if zh {
                    "📺 查看输出".into()
                } else {
                    "📺 Output".into()
                },
                style: "default",
                action: "tail".into(),
                session_id: sid,
                value: String::new(),
            },
            ImCardButton {
                label: if zh {
                    "📋 任务列表".into()
                } else {
                    "📋 Tasks".into()
                },
                style: "default",
                action: "list".into(),
                session_id: String::new(),
                value: String::new(),
            },
        ],
        follow_up: None,
    }
}

async fn send_quick_key_via_im(
    shared: &Arc<ImShared>,
    kind: ImBotKind,
    push_target: &str,
    key: &str,
    zh: bool,
) -> ImReply {
    let Some(sid) = resolve_target_session_id(shared, kind) else {
        return format_session_list(shared, kind, zh);
    };
    let Some(bytes) = encode_im_quick_key(key) else {
        return ImReply::simple(
            ImReplyTone::Warning,
            if zh {
                "不支持的按键"
            } else {
                "Unsupported Key"
            },
            format!("`{key}`"),
        );
    };
    ensure_session_awake(shared, &sid).await;
    if let Some(sess) = shared.sessions.get(&sid) {
        if sess.is_live() {
            let before_lines = sess.serialize_remote_screen(120).clean_lines;
            sess.write_bytes(bytes);
            tokio::time::sleep(Duration::from_millis(750)).await;
            let info = sess.info_snapshot();
            let frame = sess.serialize_remote_screen(120);
            let mut reply = build_session_output_reply(
                shared,
                &info,
                &frame.clean_lines,
                &frame.actions,
                false,
                zh,
            );
            let key_lbl = match (key, zh) {
                ("yes", true) => "同意 (y)",
                ("no", true) => "拒绝 (n)",
                ("ctrl_c", true) => "中断 (Ctrl+C)",
                ("ctrl_c", false) => "Stop (Ctrl+C)",
                _ => key,
            };
            reply.markdown = if zh {
                format!("✓ 已执行 **{key_lbl}**")
            } else {
                format!("✓ Sent **{key_lbl}**")
            };
            if key != "ctrl_c"
                && matches!(
                    info.status,
                    SessionStatus::Running | SessionStatus::Starting
                )
            {
                reply.follow_up = Some(PromptFollowUp {
                    kind,
                    push_target: push_target.to_string(),
                    session_id: sid,
                    before_lines,
                });
            }
            return reply;
        }
    }
    ImReply::simple(
        ImReplyTone::Danger,
        if zh {
            "⚠️ 无法唤醒任务"
        } else {
            "⚠️ Task Dormant"
        },
        if zh {
            "任务当前处于休眠状态且未能唤醒，请在桌面端检查。"
        } else {
            "Task is dormant and could not be woken."
        },
    )
}

async fn send_prompt_via_im(
    shared: &Arc<ImShared>,
    kind: ImBotKind,
    push_target: &str,
    prompt: &str,
    zh: bool,
) -> ImReply {
    let Some(sid) = resolve_target_session_id(shared, kind) else {
        return format_session_list(shared, kind, zh);
    };
    ensure_session_awake(shared, &sid).await;
    if let Some(sess) = shared.sessions.get(&sid) {
        if sess.is_live() {
            let before_lines = sess.serialize_remote_screen(120).clean_lines;
            sess.write_bytes(prompt.as_bytes());
            tokio::time::sleep(Duration::from_millis(45)).await;
            sess.write_bytes(b"\r");
            let info = sess.info_snapshot();
            let (proj, _, _) = resolve_session_context(shared, &info);
            let preview_prompt = truncate_im_text(prompt, 120);
            return ImReply {
                tone: ImReplyTone::Info,
                title: if zh {
                    format!("⏳ 已发送至 {proj} · 执行中…")
                } else {
                    format!("⏳ Sent to {proj} · Working…")
                },
                meta: Some(format_session_meta_line(shared, &info, false)),
                markdown: format!("> {preview_prompt}"),
                code_block: None,
                code_lang: "",
                footer: Some(
                    if zh {
                        "完成后将自动推送结果卡片（无需手动刷 /tail）。"
                    } else {
                        "I'll automatically push the result card once this turn finishes."
                    }
                    .to_string(),
                ),
                buttons: vec![
                    ImCardButton {
                        label: if zh {
                            "🔄 查看实时输出".into()
                        } else {
                            "🔄 View Output".into()
                        },
                        style: "default",
                        action: "tail".into(),
                        session_id: sid.clone(),
                        value: String::new(),
                    },
                    ImCardButton {
                        label: if zh {
                            "⏹ 中断".into()
                        } else {
                            "⏹ Stop".into()
                        },
                        style: "danger",
                        action: "key".into(),
                        session_id: sid.clone(),
                        value: "ctrl_c".into(),
                    },
                ],
                follow_up: Some(PromptFollowUp {
                    kind,
                    push_target: push_target.to_string(),
                    session_id: sid,
                    before_lines,
                }),
            };
        }
    }
    ImReply::simple(
        ImReplyTone::Danger,
        if zh {
            "❌ 发送失败"
        } else {
            "❌ Delivery Failed"
        },
        if zh {
            "无法向该任务写入输入（会话未运行）。"
        } else {
            "Could not deliver prompt (session is not live)."
        },
    )
}

fn spawn_prompt_follow_up(shared: Arc<ImShared>, fu: PromptFollowUp) {
    tokio::spawn(async move {
        sleep_or_stop(&shared, Duration::from_millis(1400)).await;
        let mut saw_running = false;
        let mut sent_progress = false;

        for tick in 0..90u32 {
            if shared.stop.load(Ordering::Acquire) {
                return;
            }
            let Some(sess) = shared.sessions.get(&fu.session_id) else {
                return;
            };
            let info = sess.info_snapshot();
            if matches!(
                info.status,
                SessionStatus::Running | SessionStatus::Starting
            ) {
                saw_running = true;
            }

            // If session hit Attention, let `broadcast_attention_alert` push the orange card
            // (unless `push_on_attention` is disabled for this channel, in which case we push it).
            if info.status == SessionStatus::Attention {
                let ch = shared.current_config(fu.kind);
                if !ch.push_on_attention {
                    let frame = sess.serialize_remote_screen(120);
                    let delta = extract_new_turn_lines(&fu.before_lines, &frame.clean_lines);
                    let lines = if delta.is_empty() {
                        &frame.clean_lines
                    } else {
                        &delta
                    };
                    let rep = build_session_output_reply(
                        &shared,
                        &info,
                        lines,
                        &frame.actions,
                        true,
                        shared.is_zh(),
                    );
                    deliver_im_reply(&shared, fu.kind, &fu.push_target, &rep).await;
                }
                return;
            }

            let frame = sess.serialize_remote_screen(120);
            let delta = extract_new_turn_lines(&fu.before_lines, &frame.clean_lines);
            let settled_idle = !matches!(
                info.status,
                SessionStatus::Running | SessionStatus::Starting
            ) && (saw_running || (!delta.is_empty() && tick >= 2));

            if settled_idle {
                // Short settle check so rapid streaming finishes before we capture the final card
                sleep_or_stop(&shared, Duration::from_millis(1200)).await;
                if shared.stop.load(Ordering::Acquire) {
                    return;
                }
                let Some(sess2) = shared.sessions.get(&fu.session_id) else {
                    return;
                };
                let info2 = sess2.info_snapshot();
                if matches!(
                    info2.status,
                    SessionStatus::Running | SessionStatus::Starting
                ) {
                    saw_running = true;
                    continue;
                }
                if info2.status == SessionStatus::Attention {
                    if !shared.current_config(fu.kind).push_on_attention {
                        let f2 = sess2.serialize_remote_screen(120);
                        let d2 = extract_new_turn_lines(&fu.before_lines, &f2.clean_lines);
                        let lines = if d2.is_empty() { &f2.clean_lines } else { &d2 };
                        let rep = build_session_output_reply(
                            &shared,
                            &info2,
                            lines,
                            &f2.actions,
                            true,
                            shared.is_zh(),
                        );
                        deliver_im_reply(&shared, fu.kind, &fu.push_target, &rep).await;
                    }
                    return;
                }
                let f2 = sess2.serialize_remote_screen(120);
                let d2 = extract_new_turn_lines(&fu.before_lines, &f2.clean_lines);
                let lines = if d2.is_empty() { &f2.clean_lines } else { &d2 };
                let rep = build_session_output_reply(
                    &shared,
                    &info2,
                    lines,
                    &f2.actions,
                    true,
                    shared.is_zh(),
                );
                deliver_im_reply(&shared, fu.kind, &fu.push_target, &rep).await;
                return;
            }

            // Long-running turn gentle progress update at ~25s
            if tick == 25 && !sent_progress && !delta.is_empty() {
                sent_progress = true;
                let mut prog = build_session_output_reply(
                    &shared,
                    &info,
                    &delta,
                    &frame.actions,
                    false,
                    shared.is_zh(),
                );
                let (proj, _, _) = resolve_session_context(&shared, &info);
                prog.title = if shared.is_zh() {
                    format!("⏳ {proj} · 仍在执行中（实时进度）")
                } else {
                    format!("⏳ {proj} · Still Running (Progress)")
                };
                deliver_im_reply(&shared, fu.kind, &fu.push_target, &prog).await;
            }

            sleep_or_stop(&shared, Duration::from_secs(1)).await;
        }
    });
}

async fn dispatch_workspace_action(
    shared: &ImShared,
    action: ImBotWorkspaceAction,
) -> Option<ImBotActionReply> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    if shared
        .action_tx
        .send(ImBotActionEnvelope { action, reply: tx })
        .is_err()
    {
        return None;
    }
    tokio::time::timeout(Duration::from_secs(6), rx)
        .await
        .ok()
        .and_then(Result::ok)
}

async fn ensure_session_awake(shared: &ImShared, sid: &str) {
    if shared.sessions.get(sid).is_some_and(|s| s.is_live()) {
        return;
    }
    let _ = dispatch_workspace_action(
        shared,
        ImBotWorkspaceAction::ResumeSession {
            session_id: sid.to_string(),
        },
    )
    .await;
    tokio::time::sleep(Duration::from_millis(350)).await;
}

pub fn encode_im_quick_key(key: &str) -> Option<&'static [u8]> {
    match key {
        "enter" => Some(b"\r"),
        "esc" => Some(b"\x1b"),
        "ctrl_c" => Some(b"\x03"),
        "up" => Some(b"\x1b[A"),
        "down" => Some(b"\x1b[B"),
        "tab" => Some(b"\t"),
        "space" => Some(b" "),
        "yes" => Some(b"y\r"),
        "no" => Some(b"n\r"),
        "1" => Some(b"1"),
        "2" => Some(b"2"),
        "3" => Some(b"3"),
        "4" => Some(b"4"),
        _ => None,
    }
}

pub fn parse_new_task_args(raw: &str) -> Option<(String, Option<String>, Option<String>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = trimmed.splitn(3, char::is_whitespace);
    let project = parts.next()?.trim().to_string();
    if project.is_empty() {
        return None;
    }
    let second = parts
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let third = parts
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some((project, second, third))
}

pub fn map_im_slash_key(lower: &str) -> Option<&'static str> {
    match lower {
        "/yes" | "/y" => Some("yes"),
        "/no" | "/n" => Some("no"),
        "/1" => Some("1"),
        "/2" => Some("2"),
        "/3" => Some("3"),
        "/4" => Some("4"),
        "/enter" => Some("enter"),
        "/esc" => Some("esc"),
        "/stop" | "/ctrlc" => Some("ctrl_c"),
        _ => None,
    }
}

fn map_bare_attention_reply(lower: &str) -> Option<&'static str> {
    match lower {
        "y" | "yes" => Some("yes"),
        "n" | "no" => Some("no"),
        "1" => Some("1"),
        "2" => Some("2"),
        "3" => Some("3"),
        "4" => Some("4"),
        _ => None,
    }
}

fn build_help_reply(zh: bool) -> ImReply {
    let mut rep = ImReply::simple(
        ImReplyTone::Info,
        if zh {
            "📖 Breso 手机远程指令"
        } else {
            "📖 Breso Remote Commands"
        },
        if zh {
            "• **直接发文字 / 语音**：发给当前 Agent，完成后自动推送结果卡片\n• **`/list`**：按项目分组查看全部任务与状态（支持点按钮秒切）\n• **`/use <编号|项目名>`**：切换目标任务\n• **`/tail`**：查看当前任务最新干净输出\n• **`/diff`**：查看工作区 Git 变更与 Diff 摘要\n• **`/projects` · `/new <项目> [agent] [指令]`**：远程新建任务\n• **审批快捷操作**：直接点卡片按钮，或回复 `y` / `n` / `1` / `2` / `/stop`"
        } else {
            "• **Plain text / voice**: send prompt to active agent (auto-pushes result card when done)\n• **`/list`**: browse all tasks grouped by project (tap to switch)\n• **`/use <num|project>`**: switch active task\n• **`/tail`**: fetch latest clean output\n• **`/diff`**: inspect workspace Git changes & diff\n• **`/projects` · `/new <project> [agent] [prompt]`**: start a new task remotely\n• **Quick approvals**: tap card buttons or reply `y` / `n` / `1` / `2` / `/stop`"
        },
    );
    rep.buttons = vec![
        ImCardButton {
            label: if zh {
                "📋 任务列表".into()
            } else {
                "📋 Tasks".into()
            },
            style: "primary",
            action: "list".into(),
            session_id: String::new(),
            value: String::new(),
        },
        ImCardButton {
            label: if zh {
                "📁 项目列表".into()
            } else {
                "📁 Projects".into()
            },
            style: "default",
            action: "projects".into(),
            session_id: String::new(),
            value: String::new(),
        },
    ];
    rep
}

fn strip_bot_mention(raw: &str) -> String {
    // Strip Discord `<@123456>`, Feishu `@_user_1` mentions cleanly
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(idx) = rest.find("<@") {
        out.push_str(&rest[..idx]);
        if let Some(end) = rest[idx..].find('>') {
            rest = &rest[idx + end + 1..];
        } else {
            out.push_str(&rest[idx..]);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out.replace("@_user_1", "")
}

fn truncate_im_text(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

// ============================================================================
// Unified Rich Reply Delivery & Proactive Attention Broadcast
// ============================================================================

async fn deliver_im_reply(
    shared: &Arc<ImShared>,
    kind: ImBotKind,
    push_target: &str,
    reply: &ImReply,
) {
    let ch = shared.current_config(kind);
    if !ch.enabled || push_target.trim().is_empty() {
        return;
    }
    match kind {
        ImBotKind::Telegram => {
            if !ch.primary_secret.trim().is_empty() {
                if let Ok(client) = build_http_client(Some(&ch.secondary_secret)) {
                    let _ =
                        telegram_send_reply(&client, ch.primary_secret.trim(), push_target, reply)
                            .await;
                }
            }
        }
        ImBotKind::Discord => {
            if !ch.primary_secret.trim().is_empty() {
                if let Ok(client) = build_http_client(None) {
                    let _ =
                        discord_send_reply(&client, ch.primary_secret.trim(), push_target, reply)
                            .await;
                }
            }
        }
        ImBotKind::Feishu => {
            if !ch.primary_secret.trim().is_empty() && !ch.secondary_secret.trim().is_empty() {
                if let Ok(client) = build_http_client(None) {
                    let base = feishu_api_base(ch.international);
                    if let Ok(token) = feishu_fetch_tenant_token(
                        &client,
                        base,
                        ch.primary_secret.trim(),
                        ch.secondary_secret.trim(),
                    )
                    .await
                    {
                        let card = build_feishu_reply_card(reply);
                        if feishu_send_card(&client, base, &token, push_target, &card)
                            .await
                            .is_err()
                        {
                            let _ = feishu_send_text(
                                &client,
                                base,
                                &token,
                                push_target,
                                &reply.to_plain_fallback(),
                            )
                            .await;
                        }
                    }
                }
            }
        }
        ImBotKind::Webhook => {}
    }
}

async fn broadcast_attention_alert(shared: &Arc<ImShared>, alert: &ImAttentionAlert) {
    let zh = shared.is_zh();
    let headline = if zh {
        format!("🟠 {} · 等待审批", alert.project_name)
    } else {
        format!("🟠 {} · Waiting for Approval", alert.project_name)
    };
    let tail = truncate_im_text(alert.clean_tail.trim(), 1400);
    let hint = if alert.actions.is_empty() {
        if zh {
            "直接点击按钮或回复 y / n / 文字继续指导。"
        } else {
            "Tap a button or reply y / n / text to continue."
        }
    } else if zh {
        "直接点击下方按钮审批，或回复 y / n / 1 / 2。"
    } else {
        "Tap a button below or reply y / n / 1 / 2."
    };

    let meta_line = if let Some(sess) = shared.sessions.get(&alert.session_id) {
        let info = sess.info_snapshot();
        format_session_meta_line(shared, &info, true)
    } else {
        format!(
            "📁 **{}**  ·  🤖 `{}`\n{}",
            alert.project_name, alert.agent_name, alert.title
        )
    };

    let mut buttons: Vec<ImCardButton> = Vec::new();
    if !alert.actions.is_empty() {
        for a in alert.actions.iter().take(4) {
            buttons.push(ImCardButton {
                label: truncate_im_text(&a.label, 24),
                style: if a.style == "primary" {
                    "primary"
                } else if a.style == "danger" {
                    "danger"
                } else {
                    "default"
                },
                action: "key".into(),
                session_id: alert.session_id.clone(),
                value: a.key.clone(),
            });
        }
    } else {
        buttons.push(ImCardButton {
            label: if zh {
                "✅ 同意 (y)".into()
            } else {
                "✅ Approve (y)".into()
            },
            style: "primary",
            action: "key".into(),
            session_id: alert.session_id.clone(),
            value: "yes".into(),
        });
        buttons.push(ImCardButton {
            label: if zh {
                "❌ 拒绝 (n)".into()
            } else {
                "❌ Deny (n)".into()
            },
            style: "danger",
            action: "key".into(),
            session_id: alert.session_id.clone(),
            value: "no".into(),
        });
    }
    buttons.push(ImCardButton {
        label: if zh {
            "⏹ 中断".into()
        } else {
            "⏹ Stop".into()
        },
        style: "danger",
        action: "key".into(),
        session_id: alert.session_id.clone(),
        value: "ctrl_c".into(),
    });

    let rich_reply = ImReply {
        tone: ImReplyTone::Warning,
        title: headline.clone(),
        meta: Some(meta_line),
        markdown: String::new(),
        code_block: if tail.is_empty() {
            None
        } else {
            Some(tail.clone())
        },
        code_lang: "",
        footer: Some(hint.to_string()),
        buttons,
        follow_up: None,
    };

    // Remember this waiting session as the active target for quick 1-reply response
    {
        let mut sel = shared
            .selected_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for kind in [ImBotKind::Telegram, ImBotKind::Feishu, ImBotKind::Discord] {
            if shared.current_config(kind).enabled {
                sel.insert(kind, alert.session_id.clone());
            }
        }
    }

    for kind in [ImBotKind::Telegram, ImBotKind::Discord, ImBotKind::Feishu] {
        let cfg = shared.current_config(kind);
        if cfg.enabled && cfg.push_on_attention {
            if let Some(target) = cfg.push_target.as_deref() {
                deliver_im_reply(shared, kind, target, &rich_reply).await;
            }
        }
    }

    // 4. Generic Webhook (WeCom / DingTalk / Feishu / Custom JSON)
    let wh = shared.current_config(ImBotKind::Webhook);
    if wh.enabled && wh.push_on_attention {
        let url = wh.primary_secret.trim();
        if url.starts_with("http://") || url.starts_with("https://") {
            if let Ok(client) = build_http_client(None) {
                let body = rich_reply.to_plain_fallback();
                let payload = build_webhook_payload(url, alert, &headline, &body);
                let _ = client.post(url).json(&payload).send().await;
            }
        }
    }
}

pub fn build_webhook_payload(
    url: &str,
    alert: &ImAttentionAlert,
    headline: &str,
    body: &str,
) -> Value {
    let lower = url.to_ascii_lowercase();
    if lower.contains("qyapi.weixin.qq.com") {
        // WeCom (企业微信群机器人) Markdown format
        json!({
            "msgtype": "markdown",
            "markdown": { "content": body }
        })
    } else if lower.contains("oapi.dingtalk.com") {
        // DingTalk Custom Robot
        json!({
            "msgtype": "markdown",
            "markdown": { "title": headline, "text": body }
        })
    } else if lower.contains("open.feishu.cn/open-apis/bot/v2/hook")
        || lower.contains("open.larksuite.com/open-apis/bot/v2/hook")
    {
        // Feishu / Lark Custom Robot
        json!({
            "msgtype": "text",
            "content": { "text": body }
        })
    } else {
        // Generic Webhook (Bark / n8n / Custom)
        json!({
            "app": "Breso",
            "event": "attention",
            "session_id": alert.session_id,
            "project": alert.project_name,
            "agent": alert.agent_name,
            "title": alert.title,
            "headline": headline,
            "text": body
        })
    }
}

fn build_http_client(proxy_url: Option<&str>) -> Result<Client, String> {
    let mut b = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(35));
    if let Some(p) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        let proxy = reqwest::Proxy::all(p).map_err(|e| format!("Invalid proxy URL: {e}"))?;
        b = b.proxy(proxy);
    }
    b.build().map_err(|e| format!("HTTP client error: {e}"))
}

// ============================================================================
// 1. Telegram Bot (Outbound HTTPS Long Polling + Inline Keyboards)
// ============================================================================

async fn run_telegram_bot(shared: Arc<ImShared>) {
    let cfg = shared.current_config(ImBotKind::Telegram);
    let token = cfg.primary_secret.trim().to_string();
    if token.is_empty() {
        shared.set_status(
            ImBotKind::Telegram,
            ImBotStatus::Error("Missing Telegram Bot Token".to_string()),
        );
        return;
    }
    let client = match build_http_client(Some(&cfg.secondary_secret)) {
        Ok(c) => c,
        Err(e) => {
            shared.set_status(ImBotKind::Telegram, ImBotStatus::Error(e));
            return;
        }
    };

    shared.set_status(ImBotKind::Telegram, ImBotStatus::Connecting);
    let mut offset: i64 = 0;
    let mut backoff = Duration::from_secs(3);

    while !shared.stop.load(Ordering::Acquire) {
        let url = format!("https://api.telegram.org/bot{token}/getUpdates");
        let req_fut = client
            .post(&url)
            .json(&json!({
                "offset": offset,
                "timeout": 25,
                "allowed_updates": ["message", "callback_query"]
            }))
            .send();

        let resp = tokio::select! {
            _ = shared.stop_notify.notified() => break,
            r = req_fut => r,
        };

        match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(body) = r.json::<Value>().await {
                    if body.get("ok").and_then(Value::as_bool) == Some(true) {
                        shared.set_status(ImBotKind::Telegram, ImBotStatus::Online);
                        backoff = Duration::from_secs(3);
                        if let Some(updates) = body.get("result").and_then(Value::as_array) {
                            for upd in updates {
                                if let Some(uid) = upd.get("update_id").and_then(Value::as_i64) {
                                    offset = offset.max(uid + 1);
                                }
                                if let Some(msg) = upd.get("message") {
                                    let chat_id = msg
                                        .pointer("/chat/id")
                                        .and_then(Value::as_i64)
                                        .map(|n| n.to_string())
                                        .unwrap_or_default();
                                    let text =
                                        msg.get("text").and_then(Value::as_str).unwrap_or("");
                                    if !chat_id.is_empty() && !text.is_empty() {
                                        let reply = handle_incoming_im_message(
                                            &shared,
                                            ImBotKind::Telegram,
                                            &chat_id,
                                            &chat_id,
                                            text,
                                        )
                                        .await;
                                        let _ =
                                            telegram_send_reply(&client, &token, &chat_id, &reply)
                                                .await;
                                        if let Some(fu) = reply.follow_up {
                                            spawn_prompt_follow_up(Arc::clone(&shared), fu);
                                        }
                                    }
                                } else if let Some(cb) = upd.get("callback_query") {
                                    let cb_id = cb.get("id").and_then(Value::as_str).unwrap_or("");
                                    let chat_id = cb
                                        .pointer("/message/chat/id")
                                        .and_then(Value::as_i64)
                                        .map(|n| n.to_string())
                                        .unwrap_or_default();
                                    let data = cb.get("data").and_then(Value::as_str).unwrap_or("");
                                    if !cb_id.is_empty() {
                                        let _ = client
                                            .post(format!(
                                                "https://api.telegram.org/bot{token}/answerCallbackQuery"
                                            ))
                                            .json(&json!({ "callback_query_id": cb_id }))
                                            .send()
                                            .await;
                                    }
                                    if !chat_id.is_empty() && !data.is_empty() {
                                        let reply = handle_im_callback_data(
                                            &shared,
                                            ImBotKind::Telegram,
                                            &chat_id,
                                            &chat_id,
                                            data,
                                        )
                                        .await;
                                        let _ =
                                            telegram_send_reply(&client, &token, &chat_id, &reply)
                                                .await;
                                        if let Some(fu) = reply.follow_up {
                                            spawn_prompt_follow_up(Arc::clone(&shared), fu);
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        let desc = body
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or("Telegram API rejected token");
                        shared
                            .set_status(ImBotKind::Telegram, ImBotStatus::Error(desc.to_string()));
                        sleep_or_stop(&shared, backoff).await;
                        backoff = (backoff * 2).min(Duration::from_secs(30));
                    }
                }
            }
            Ok(r) => {
                shared.set_status(
                    ImBotKind::Telegram,
                    ImBotStatus::Error(format!("HTTP {}", r.status().as_u16())),
                );
                sleep_or_stop(&shared, backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
            Err(_) => {
                shared.set_status(
                    ImBotKind::Telegram,
                    ImBotStatus::Error("Network error (check proxy if needed)".to_string()),
                );
                sleep_or_stop(&shared, backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        }
    }
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn render_telegram_html(reply: &ImReply) -> String {
    let mut parts = Vec::new();
    if !reply.title.is_empty() {
        parts.push(format!("<b>{}</b>", escape_html(&reply.title)));
    }
    if let Some(ref meta) = reply.meta {
        if !meta.is_empty() {
            parts.push(escape_html(&meta.replace("**", "").replace('`', "")));
        }
    }
    if !reply.markdown.trim().is_empty() {
        parts.push(escape_html(
            &reply.markdown.trim().replace("**", "").replace('`', ""),
        ));
    }
    if let Some(ref code) = reply.code_block {
        if !code.trim().is_empty() {
            parts.push(format!(
                "<pre>{}</pre>",
                escape_html(&truncate_im_text(code.trim(), 2600))
            ));
        }
    }
    if let Some(ref footer) = reply.footer {
        if !footer.is_empty() {
            parts.push(format!("<i>{}</i>", escape_html(footer)));
        }
    }
    truncate_im_text(&parts.join("\n\n"), 3900)
}

async fn telegram_send_reply(
    client: &Client,
    token: &str,
    chat_id: &str,
    reply: &ImReply,
) -> Result<(), ()> {
    let url = format!("https://api.telegram.org/bot{token}/sendMessage");
    let mut payload = json!({
        "chat_id": chat_id,
        "text": render_telegram_html(reply),
        "parse_mode": "HTML",
    });
    if !reply.buttons.is_empty() {
        let mut rows: Vec<Vec<Value>> = Vec::new();
        for chunk in reply.buttons.chunks(2) {
            let row: Vec<Value> = chunk
                .iter()
                .map(|b| {
                    json!({
                        "text": b.label,
                        "callback_data": truncate_im_text(&b.encode_compact(), 64),
                    })
                })
                .collect();
            rows.push(row);
        }
        payload["reply_markup"] = json!({ "inline_keyboard": rows });
    }
    client
        .post(url)
        .json(&payload)
        .send()
        .await
        .map_err(|_| ())?;
    Ok(())
}

// ============================================================================
// 2. Discord Bot (Outbound Gateway WebSocket v10 + Button Components)
// ============================================================================

async fn run_discord_bot(shared: Arc<ImShared>) {
    let cfg = shared.current_config(ImBotKind::Discord);
    let token = cfg.primary_secret.trim().to_string();
    if token.is_empty() {
        shared.set_status(
            ImBotKind::Discord,
            ImBotStatus::Error("Missing Discord Bot Token".to_string()),
        );
        return;
    }
    let Ok(client) = build_http_client(None) else {
        shared.set_status(
            ImBotKind::Discord,
            ImBotStatus::Error("HTTP client error".to_string()),
        );
        return;
    };
    let mut backoff = Duration::from_secs(3);

    while !shared.stop.load(Ordering::Acquire) {
        shared.set_status(ImBotKind::Discord, ImBotStatus::Connecting);
        let gw_res = client
            .get("https://discord.com/api/v10/gateway/bot")
            .header("Authorization", format!("Bot {token}"))
            .send()
            .await;
        let gw_url = match gw_res {
            Ok(r) if r.status().is_success() => r
                .json::<Value>()
                .await
                .ok()
                .and_then(|v| v.get("url").and_then(Value::as_str).map(str::to_string))
                .map(|u| format!("{}/?v=10&encoding=json", u.trim_end_matches('/'))),
            Ok(r) => {
                shared.set_status(
                    ImBotKind::Discord,
                    ImBotStatus::Error(format!("Discord gateway HTTP {}", r.status().as_u16())),
                );
                sleep_or_stop(&shared, backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(30));
                continue;
            }
            Err(_) => {
                shared.set_status(
                    ImBotKind::Discord,
                    ImBotStatus::Error("Cannot reach Discord API".to_string()),
                );
                sleep_or_stop(&shared, backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(30));
                continue;
            }
        };
        let Some(gw_url) = gw_url else {
            sleep_or_stop(&shared, backoff).await;
            continue;
        };

        let Ok((ws_stream, _)) = tokio_tungstenite::connect_async(&gw_url).await else {
            shared.set_status(
                ImBotKind::Discord,
                ImBotStatus::Error("Discord WebSocket handshake failed".to_string()),
            );
            sleep_or_stop(&shared, backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(30));
            continue;
        };

        let (mut write, mut read) = ws_stream.split();
        let mut hb_interval = tokio::time::interval(Duration::from_secs(41));
        hb_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut seq: Option<u64> = None;
        let mut identified = false;

        loop {
            tokio::select! {
                _ = shared.stop_notify.notified() => {
                    let _ = write.close().await;
                    return;
                }
                _ = hb_interval.tick(), if identified => {
                    let hb = json!({ "op": 1, "d": seq }).to_string();
                    if write.send(WsMessage::Text(hb)).await.is_err() {
                        break;
                    }
                }
                frame = read.next() => {
                    let Some(Ok(msg)) = frame else { break; };
                    let WsMessage::Text(txt) = msg else { continue; };
                    let Ok(v) = serde_json::from_str::<Value>(&txt) else { continue; };
                    if let Some(s) = v.get("s").and_then(Value::as_u64) {
                        seq = Some(s);
                    }
                    let op = v.get("op").and_then(Value::as_u64).unwrap_or(99);
                    match op {
                        10 => {
                            // Hello -> set heartbeat interval & send Identify
                            if let Some(ms) = v.pointer("/d/heartbeat_interval").and_then(Value::as_u64) {
                                hb_interval = tokio::time::interval(Duration::from_millis(ms.max(5000)));
                                hb_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                            }
                            let identify = json!({
                                "op": 2,
                                "d": {
                                    "token": token,
                                    "intents": 37377,
                                    "properties": { "os": std::env::consts::OS, "browser": "Breso", "device": "Breso" }
                                }
                            }).to_string();
                            if write.send(WsMessage::Text(identify)).await.is_err() {
                                break;
                            }
                            identified = true;
                        }
                        0 => {
                            let ev_type = v.get("t").and_then(Value::as_str).unwrap_or("");
                            if ev_type == "READY" {
                                shared.set_status(ImBotKind::Discord, ImBotStatus::Online);
                                backoff = Duration::from_secs(3);
                            } else if ev_type == "MESSAGE_CREATE" {
                                let d = &v["d"];
                                let is_bot = d.pointer("/author/bot").and_then(Value::as_bool).unwrap_or(false);
                                if !is_bot {
                                    let author_id = d.pointer("/author/id").and_then(Value::as_str).unwrap_or("");
                                    let channel_id = d.get("channel_id").and_then(Value::as_str).unwrap_or("");
                                    let content = d.get("content").and_then(Value::as_str).unwrap_or("");
                                    if !author_id.is_empty() && !channel_id.is_empty() && !content.is_empty() {
                                        let reply = handle_incoming_im_message(
                                            &shared,
                                            ImBotKind::Discord,
                                            author_id,
                                            channel_id,
                                            content,
                                        ).await;
                                        let _ = discord_send_reply(
                                            &client,
                                            &token,
                                            channel_id,
                                            &reply,
                                        ).await;
                                        if let Some(fu) = reply.follow_up {
                                            spawn_prompt_follow_up(Arc::clone(&shared), fu);
                                        }
                                    }
                                }
                            } else if ev_type == "INTERACTION_CREATE" {
                                let d = &v["d"];
                                let it_id = d.get("id").and_then(Value::as_str).unwrap_or("");
                                let it_tok = d.get("token").and_then(Value::as_str).unwrap_or("");
                                let user_id = d.pointer("/member/user/id")
                                    .or_else(|| d.pointer("/user/id"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                let channel_id = d.get("channel_id").and_then(Value::as_str).unwrap_or("");
                                let custom_id = d.pointer("/data/custom_id").and_then(Value::as_str).unwrap_or("");
                                if !it_id.is_empty() && !it_tok.is_empty() && !user_id.is_empty() {
                                    let reply = handle_im_callback_data(
                                        &shared,
                                        ImBotKind::Discord,
                                        user_id,
                                        channel_id,
                                        custom_id,
                                    ).await;
                                    let _ = client
                                        .post(format!("https://discord.com/api/v10/interactions/{it_id}/{it_tok}/callback"))
                                        .json(&json!({
                                            "type": 4,
                                            "data": build_discord_message_payload(&reply),
                                        }))
                                        .send()
                                        .await;
                                    if let Some(fu) = reply.follow_up {
                                        spawn_prompt_follow_up(Arc::clone(&shared), fu);
                                    }
                                }
                            }
                        }
                        7 | 9 => break,
                        _ => {}
                    }
                }
            }
        }
        sleep_or_stop(&shared, backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

fn build_discord_message_payload(reply: &ImReply) -> Value {
    let mut desc_parts = Vec::new();
    if let Some(ref meta) = reply.meta {
        if !meta.is_empty() {
            desc_parts.push(meta.clone());
        }
    }
    if !reply.markdown.trim().is_empty() {
        desc_parts.push(reply.markdown.trim().to_string());
    }
    if let Some(ref code) = reply.code_block {
        if !code.trim().is_empty() {
            let safe = truncate_im_text(code.trim(), 2200).replace("```", "'''");
            desc_parts.push(format!("```{}\n{}\n```", reply.code_lang, safe));
        }
    }
    let mut embed = json!({
        "title": truncate_im_text(&reply.title, 250),
        "description": truncate_im_text(&desc_parts.join("\n\n"), 3900),
        "color": reply.tone.discord_color(),
    });
    if let Some(ref footer) = reply.footer {
        if !footer.is_empty() {
            embed["footer"] = json!({ "text": truncate_im_text(footer, 200) });
        }
    }
    let mut payload = json!({ "embeds": [embed] });
    if !reply.buttons.is_empty() {
        let mut rows = Vec::new();
        for chunk in reply.buttons.chunks(5).take(2) {
            let btns: Vec<Value> = chunk
                .iter()
                .map(|b| {
                    let style = match b.style {
                        "primary" => 3,
                        "danger" => 4,
                        _ => 2,
                    };
                    json!({
                        "type": 2,
                        "style": style,
                        "label": truncate_im_text(&b.label, 80),
                        "custom_id": truncate_im_text(&b.encode_compact(), 100),
                    })
                })
                .collect();
            rows.push(json!({ "type": 1, "components": btns }));
        }
        payload["components"] = Value::Array(rows);
    }
    payload
}

async fn discord_send_reply(
    client: &Client,
    token: &str,
    channel_id: &str,
    reply: &ImReply,
) -> Result<(), ()> {
    let url = format!("https://discord.com/api/v10/channels/{channel_id}/messages");
    client
        .post(url)
        .header("Authorization", format!("Bot {token}"))
        .json(&build_discord_message_payload(reply))
        .send()
        .await
        .map_err(|_| ())?;
    Ok(())
}

// ============================================================================
// 3. Feishu / Lark Bot (Outbound WebSocket Long Connection + Pure-Rust Protobuf)
// ============================================================================

fn feishu_api_base(international: bool) -> &'static str {
    if international {
        "https://open.larksuite.com"
    } else {
        "https://open.feishu.cn"
    }
}

async fn feishu_fetch_tenant_token(
    client: &Client,
    base: &str,
    app_id: &str,
    app_secret: &str,
) -> Result<String, String> {
    let resp = client
        .post(format!(
            "{base}/open-apis/auth/v3/tenant_access_token/internal"
        ))
        .json(&json!({ "app_id": app_id, "app_secret": app_secret }))
        .send()
        .await
        .map_err(|e| format!("Feishu auth error: {e}"))?;
    let v: Value = resp.json().await.map_err(|e| format!("Feishu JSON: {e}"))?;
    if v.get("code").and_then(Value::as_i64) != Some(0) {
        let msg = v
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or("auth failed");
        return Err(format!("Feishu: {msg}"));
    }
    v.get("tenant_access_token")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "Missing tenant_access_token".to_string())
}

async fn feishu_send_text(
    client: &Client,
    base: &str,
    tenant_token: &str,
    chat_id: &str,
    text: &str,
) -> Result<(), ()> {
    let content = json!({ "text": truncate_im_text(text, 3500) }).to_string();
    client
        .post(format!(
            "{base}/open-apis/im/v1/messages?receive_id_type=chat_id"
        ))
        .header("Authorization", format!("Bearer {tenant_token}"))
        .json(&json!({
            "receive_id": chat_id,
            "msg_type": "text",
            "content": content,
        }))
        .send()
        .await
        .map_err(|_| ())?;
    Ok(())
}

pub fn build_feishu_reply_card(reply: &ImReply) -> Value {
    let mut elements = Vec::new();
    if let Some(ref meta) = reply.meta {
        if !meta.trim().is_empty() {
            elements.push(json!({
                "tag": "div",
                "text": {
                    "tag": "lark_md",
                    "content": meta
                }
            }));
            elements.push(json!({ "tag": "hr" }));
        }
    }
    if !reply.markdown.trim().is_empty() {
        elements.push(json!({
            "tag": "markdown",
            "content": truncate_im_text(reply.markdown.trim(), 3000)
        }));
    }
    if let Some(ref code) = reply.code_block {
        if !code.trim().is_empty() {
            let safe = truncate_im_text(code.trim(), 2400).replace("```", "'''");
            elements.push(json!({
                "tag": "markdown",
                "content": format!("```{}\n{}\n```", reply.code_lang, safe)
            }));
        }
    }
    if !reply.buttons.is_empty() {
        let actions: Vec<Value> = reply
            .buttons
            .iter()
            .take(6)
            .map(|b| {
                json!({
                    "tag": "button",
                    "text": { "tag": "plain_text", "content": truncate_im_text(&b.label, 28) },
                    "type": b.style,
                    "value": {
                        "act": b.action,
                        "sid": b.session_id,
                        "val": b.value,
                    }
                })
            })
            .collect();
        elements.push(json!({
            "tag": "action",
            "actions": actions,
        }));
    }
    if let Some(ref footer) = reply.footer {
        if !footer.trim().is_empty() {
            elements.push(json!({
                "tag": "note",
                "elements": [{ "tag": "plain_text", "content": truncate_im_text(footer.trim(), 200) }]
            }));
        }
    }
    json!({
        "config": { "wide_screen_mode": true, "enable_forward": true },
        "header": {
            "template": reply.tone.feishu_template(),
            "title": { "tag": "plain_text", "content": truncate_im_text(&reply.title, 120) }
        },
        "elements": elements
    })
}

/// Builds the official Feishu Long-Connection `ws.Response` ACK payload for `card.action.trigger`
/// (`{"code": 200, "data": "<base64(toast JSON)>"}`) so Feishu shows a crisp native toast within 3s.
pub fn build_feishu_card_callback_ack(toast_type: &str, toast_content: &str) -> Vec<u8> {
    let inner = json!({
        "toast": {
            "type": toast_type,
            "content": truncate_im_text(toast_content, 80),
        }
    });
    let encoded = base64::engine::general_purpose::STANDARD.encode(inner.to_string().as_bytes());
    json!({
        "code": 200,
        "data": encoded,
    })
    .to_string()
    .into_bytes()
}

async fn feishu_send_card(
    client: &Client,
    base: &str,
    tenant_token: &str,
    chat_id: &str,
    card: &Value,
) -> Result<(), ()> {
    let resp = client
        .post(format!(
            "{base}/open-apis/im/v1/messages?receive_id_type=chat_id"
        ))
        .header("Authorization", format!("Bearer {tenant_token}"))
        .json(&json!({
            "receive_id": chat_id,
            "msg_type": "interactive",
            "content": card.to_string(),
        }))
        .send()
        .await
        .map_err(|_| ())?;
    if !resp.status().is_success() {
        return Err(());
    }
    let body = resp.json::<Value>().await.unwrap_or_default();
    if body.get("code").and_then(Value::as_i64) == Some(0) {
        Ok(())
    } else {
        Err(())
    }
}

async fn run_feishu_bot(shared: Arc<ImShared>) {
    let cfg = shared.current_config(ImBotKind::Feishu);
    let app_id = cfg.primary_secret.trim().to_string();
    let app_secret = cfg.secondary_secret.trim().to_string();
    let base = feishu_api_base(cfg.international);
    if app_id.is_empty() || app_secret.is_empty() {
        shared.set_status(
            ImBotKind::Feishu,
            ImBotStatus::Error("Need both App ID and App Secret".to_string()),
        );
        return;
    }
    let Ok(client) = build_http_client(None) else {
        return;
    };
    let mut backoff = Duration::from_secs(3);
    let mut cached_token: Option<(String, Instant)> = None;

    while !shared.stop.load(Ordering::Acquire) {
        shared.set_status(ImBotKind::Feishu, ImBotStatus::Connecting);
        let ep_res = client
            .post(format!("{base}/callback/ws/endpoint"))
            .header("locale", "zh")
            .json(&json!({ "AppID": app_id, "AppSecret": app_secret }))
            .send()
            .await;

        let (ws_url, ping_secs) = match ep_res {
            Ok(r) if r.status().is_success() => {
                let v = r.json::<Value>().await.unwrap_or_default();
                if v.get("code").and_then(Value::as_i64) == Some(0) {
                    let url = v
                        .pointer("/data/URL")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let pi = v
                        .pointer("/data/ClientConfig/PingInterval")
                        .and_then(Value::as_u64)
                        .unwrap_or(120)
                        .clamp(20, 180);
                    match url {
                        Some(u) => (u, pi),
                        None => {
                            shared.set_status(
                                ImBotKind::Feishu,
                                ImBotStatus::Error("Empty WS endpoint".to_string()),
                            );
                            sleep_or_stop(&shared, backoff).await;
                            continue;
                        }
                    }
                } else {
                    let msg = v
                        .get("msg")
                        .and_then(Value::as_str)
                        .unwrap_or("endpoint error");
                    shared.set_status(
                        ImBotKind::Feishu,
                        ImBotStatus::Error(format!("Feishu: {msg}")),
                    );
                    sleep_or_stop(&shared, backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(30));
                    continue;
                }
            }
            _ => {
                shared.set_status(
                    ImBotKind::Feishu,
                    ImBotStatus::Error("Cannot reach Feishu WS endpoint".to_string()),
                );
                sleep_or_stop(&shared, backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(30));
                continue;
            }
        };

        let service_id: i32 = url::Url::parse(&ws_url)
            .ok()
            .and_then(|u| {
                u.query_pairs()
                    .find(|(k, _)| k == "service_id")
                    .and_then(|(_, v)| v.parse::<i32>().ok())
            })
            .unwrap_or(0);

        let Ok((ws_stream, _)) = tokio_tungstenite::connect_async(&ws_url).await else {
            sleep_or_stop(&shared, backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(30));
            continue;
        };
        shared.set_status(ImBotKind::Feishu, ImBotStatus::Online);
        backoff = Duration::from_secs(3);

        let (mut write, mut read) = ws_stream.split();
        let mut ping_tick = tokio::time::interval(Duration::from_secs(ping_secs));
        ping_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                _ = shared.stop_notify.notified() => {
                    let _ = write.close().await;
                    return;
                }
                _ = ping_tick.tick() => {
                    let ping_frame = FeishuWsFrame {
                        seq_id: 0,
                        log_id: 0,
                        service: service_id,
                        method: 0,
                        headers: vec![("type".to_string(), "ping".to_string())],
                        payload: Vec::new(),
                    };
                    if write.send(WsMessage::Binary(ping_frame.encode())).await.is_err() {
                        break;
                    }
                }
                frame = read.next() => {
                    let Some(Ok(msg)) = frame else { break; };
                    match msg {
                        WsMessage::Ping(p) => {
                            let _ = write.send(WsMessage::Pong(p)).await;
                        }
                        WsMessage::Binary(bin) => {
                            let Ok(f) = FeishuWsFrame::decode(&bin) else { continue; };
                            if f.method == 1 {
                                let received_at = Instant::now();
                                let Ok(ev) = serde_json::from_slice::<Value>(&f.payload) else {
                                    let mut ack = f.clone();
                                    ack.payload = br#"{"code":200}"#.to_vec();
                                    let _ = write.send(WsMessage::Binary(ack.encode())).await;
                                    continue;
                                };
                                let ev_type = ev.pointer("/header/event_type").and_then(Value::as_str).unwrap_or("");
                                let frame_type = f
                                    .headers
                                    .iter()
                                    .find(|(k, _)| k == "type")
                                    .map(|(_, v)| v.as_str())
                                    .unwrap_or("");

                                if ev_type == "card.action.trigger" || frame_type == "card" {
                                    let open_id = ev.pointer("/event/operator/open_id")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string();
                                    let chat_id = ev.pointer("/event/context/open_chat_id")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string();
                                    let act = ev.pointer("/event/action/value/act")
                                        .and_then(Value::as_str)
                                        .unwrap_or("tail")
                                        .to_string();
                                    let sid = ev.pointer("/event/action/value/sid")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string();
                                    let val = ev.pointer("/event/action/value/val")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string();

                                    let zh = shared.is_zh();
                                    let authorized = !open_id.is_empty()
                                        && shared.is_authorized(ImBotKind::Feishu, &open_id);
                                    let (toast_type, toast_msg) = if !authorized {
                                        ("error", if zh { "未授权账号，请先 /pair 配对" } else { "Unauthorized — /pair first" })
                                    } else {
                                        match act.as_str() {
                                            "use" => ("success", if zh { "已切换任务" } else { "Switched task" }),
                                            "key" => ("success", if zh { "已发送操作" } else { "Action sent" }),
                                            "diff" => ("info", if zh { "正在读取代码变更…" } else { "Loading Git diff…" }),
                                            "list" => ("info", if zh { "正在刷新任务列表…" } else { "Refreshing tasks…" }),
                                            "projects" => ("info", if zh { "正在读取项目…" } else { "Loading projects…" }),
                                            _ => ("info", if zh { "正在刷新输出…" } else { "Refreshing output…" }),
                                        }
                                    };

                                    // ACK within milliseconds (Feishu enforces a 3s callback timeout)
                                    let mut ack = f.clone();
                                    ack.headers.push((
                                        "biz_rt".to_string(),
                                        received_at.elapsed().as_millis().to_string(),
                                    ));
                                    ack.payload = build_feishu_card_callback_ack(toast_type, toast_msg);
                                    let _ = write.send(WsMessage::Binary(ack.encode())).await;

                                    if authorized && !chat_id.is_empty() {
                                        let s_bg = Arc::clone(&shared);
                                        tokio::spawn(async move {
                                            let reply = handle_im_card_action(
                                                &s_bg,
                                                ImBotKind::Feishu,
                                                &open_id,
                                                &chat_id,
                                                &act,
                                                &sid,
                                                &val,
                                            )
                                            .await;
                                            deliver_im_reply(&s_bg, ImBotKind::Feishu, &chat_id, &reply).await;
                                            if let Some(fu) = reply.follow_up {
                                                spawn_prompt_follow_up(s_bg, fu);
                                            }
                                        });
                                    }
                                    continue;
                                }

                                // Standard event frame -> ACK immediately with {"code":200}
                                let mut ack = f.clone();
                                ack.payload = br#"{"code":200}"#.to_vec();
                                let _ = write.send(WsMessage::Binary(ack.encode())).await;

                                if ev_type == "im.message.receive_v1" {
                                    let open_id = ev.pointer("/event/sender/sender_id/open_id")
                                        .and_then(Value::as_str)
                                        .unwrap_or("");
                                    let chat_id = ev.pointer("/event/message/chat_id")
                                        .and_then(Value::as_str)
                                        .unwrap_or("");
                                    let content_str = ev.pointer("/event/message/content")
                                        .and_then(Value::as_str)
                                        .unwrap_or("");
                                    let text = serde_json::from_str::<Value>(content_str)
                                        .ok()
                                        .and_then(|c| c.get("text").and_then(Value::as_str).map(str::to_string))
                                        .unwrap_or_default();
                                    if !open_id.is_empty() && !chat_id.is_empty() && !text.is_empty() {
                                        let reply = handle_incoming_im_message(
                                            &shared,
                                            ImBotKind::Feishu,
                                            open_id,
                                            chat_id,
                                            &text,
                                        ).await;
                                        let token_opt = match &cached_token {
                                            Some((t, at)) if at.elapsed() < Duration::from_secs(5400) => Some(t.clone()),
                                            _ => match feishu_fetch_tenant_token(&client, base, &app_id, &app_secret).await {
                                                Ok(t) => {
                                                    cached_token = Some((t.clone(), Instant::now()));
                                                    Some(t)
                                                }
                                                Err(_) => None,
                                            },
                                        };
                                        if let Some(tok) = token_opt {
                                            let card = build_feishu_reply_card(&reply);
                                            if feishu_send_card(&client, base, &tok, chat_id, &card).await.is_err() {
                                                let _ = feishu_send_text(&client, base, &tok, chat_id, &reply.to_plain_fallback()).await;
                                            }
                                        }
                                        if let Some(fu) = reply.follow_up {
                                            spawn_prompt_follow_up(Arc::clone(&shared), fu);
                                        }
                                    }
                                }
                            }
                        }
                        WsMessage::Close(_) => break,
                        _ => {}
                    }
                }
            }
        }
        sleep_or_stop(&shared, backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

/// Minimal pure-Rust wire-format codec for Feishu/Lark `pbbp2.Frame` WebSocket protocol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeishuWsFrame {
    pub seq_id: u64,
    pub log_id: u64,
    pub service: i32,
    pub method: i32,
    pub headers: Vec<(String, String)>,
    pub payload: Vec<u8>,
}

impl FeishuWsFrame {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64 + self.payload.len());
        pb_write_varint_field(&mut out, 1, self.seq_id);
        pb_write_varint_field(&mut out, 2, self.log_id);
        pb_write_varint_field(&mut out, 3, self.service as u64);
        pb_write_varint_field(&mut out, 4, self.method as u64);
        for (k, v) in &self.headers {
            let mut sub = Vec::with_capacity(k.len() + v.len() + 4);
            pb_write_bytes_field(&mut sub, 1, k.as_bytes());
            pb_write_bytes_field(&mut sub, 2, v.as_bytes());
            pb_write_bytes_field(&mut out, 5, &sub);
        }
        if !self.payload.is_empty() {
            pb_write_bytes_field(&mut out, 8, &self.payload);
        }
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, ()> {
        let mut f = Self {
            seq_id: 0,
            log_id: 0,
            service: 0,
            method: 0,
            headers: Vec::new(),
            payload: Vec::new(),
        };
        let mut pos = 0;
        while pos < data.len() {
            let tag = pb_read_varint(data, &mut pos)?;
            let field_num = tag >> 3;
            let wire_type = tag & 0x07;
            match (field_num, wire_type) {
                (1, 0) => f.seq_id = pb_read_varint(data, &mut pos)?,
                (2, 0) => f.log_id = pb_read_varint(data, &mut pos)?,
                (3, 0) => f.service = pb_read_varint(data, &mut pos)? as i32,
                (4, 0) => f.method = pb_read_varint(data, &mut pos)? as i32,
                (5, 2) => {
                    let sub = pb_read_bytes(data, &mut pos)?;
                    let mut spos = 0;
                    let (mut k, mut v) = (String::new(), String::new());
                    while spos < sub.len() {
                        let stag = pb_read_varint(sub, &mut spos)?;
                        match (stag >> 3, stag & 0x07) {
                            (1, 2) => {
                                k = String::from_utf8_lossy(pb_read_bytes(sub, &mut spos)?)
                                    .into_owned()
                            }
                            (2, 2) => {
                                v = String::from_utf8_lossy(pb_read_bytes(sub, &mut spos)?)
                                    .into_owned()
                            }
                            (_, wt) => pb_skip_field(sub, &mut spos, wt)?,
                        }
                    }
                    f.headers.push((k, v));
                }
                (8, 2) => f.payload = pb_read_bytes(data, &mut pos)?.to_vec(),
                (_, wt) => pb_skip_field(data, &mut pos, wt)?,
            }
        }
        Ok(f)
    }
}

fn pb_write_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let mut b = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

fn pb_write_varint_field(out: &mut Vec<u8>, field: u64, val: u64) {
    pb_write_varint(out, field << 3);
    pb_write_varint(out, val);
}

fn pb_write_bytes_field(out: &mut Vec<u8>, field: u64, bytes: &[u8]) {
    pb_write_varint(out, (field << 3) | 2);
    pb_write_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

fn pb_read_varint(data: &[u8], pos: &mut usize) -> Result<u64, ()> {
    let mut result = 0u64;
    let mut shift = 0u32;
    while *pos < data.len() && shift < 64 {
        let b = data[*pos];
        *pos += 1;
        result |= ((b & 0x7F) as u64) << shift;
        if (b & 0x80) == 0 {
            return Ok(result);
        }
        shift += 7;
    }
    Err(())
}

fn pb_read_bytes<'a>(data: &'a [u8], pos: &mut usize) -> Result<&'a [u8], ()> {
    let len = pb_read_varint(data, pos)? as usize;
    if *pos + len > data.len() {
        return Err(());
    }
    let slice = &data[*pos..*pos + len];
    *pos += len;
    Ok(slice)
}

fn pb_skip_field(data: &[u8], pos: &mut usize, wire_type: u64) -> Result<(), ()> {
    match wire_type {
        0 => {
            pb_read_varint(data, pos)?;
            Ok(())
        }
        1 => {
            if *pos + 8 > data.len() {
                return Err(());
            }
            *pos += 8;
            Ok(())
        }
        2 => {
            pb_read_bytes(data, pos)?;
            Ok(())
        }
        5 => {
            if *pos + 4 > data.len() {
                return Err(());
            }
            *pos += 4;
            Ok(())
        }
        _ => Err(()),
    }
}

// ============================================================================
// Utilities
// ============================================================================

fn spawn_sleep_inhibitor() -> Option<Child> {
    #[cfg(target_os = "macos")]
    {
        let pid = std::process::id().to_string();
        std::process::Command::new("/usr/bin/caffeinate")
            .args(["-i", "-w", &pid])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

async fn sleep_or_stop(shared: &ImShared, dur: Duration) {
    tokio::select! {
        _ = shared.stop_notify.notified() => {}
        _ = tokio::time::sleep(dur) => {}
    }
}

fn generate_6digit_code() -> String {
    let raw = uuid::Uuid::new_v4();
    let b = raw.as_bytes();
    let num = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) % 900_000 + 100_000;
    format!("{num:06}")
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feishu_protobuf_frame_roundtrips_headers_and_payload() {
        let orig = FeishuWsFrame {
            seq_id: 42,
            log_id: 9876543210,
            service: 33554433,
            method: 1,
            headers: vec![
                ("type".to_string(), "event".to_string()),
                ("message_id".to_string(), "om_abc123".to_string()),
            ],
            payload: br#"{"header":{"event_type":"im.message.receive_v1"}}"#.to_vec(),
        };
        let encoded = orig.encode();
        let decoded = FeishuWsFrame::decode(&encoded).expect("decodes validly");
        assert_eq!(decoded, orig);
    }

    #[test]
    fn webhook_payload_auto_detects_wecom_dingtalk_feishu_and_generic() {
        let alert = ImAttentionAlert {
            session_id: "s1".to_string(),
            project_name: "breso".to_string(),
            agent_name: "Claude Code".to_string(),
            title: "fix bug".to_string(),
            clean_tail: "Proceed? [y/N]".to_string(),
            actions: Vec::new(),
        };
        let wecom = build_webhook_payload(
            "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=demo",
            &alert,
            "H",
            "B",
        );
        assert_eq!(wecom["msgtype"], "markdown");
        assert_eq!(wecom["markdown"]["content"], "B");

        let feishu = build_webhook_payload(
            "https://open.feishu.cn/open-apis/bot/v2/hook/demo",
            &alert,
            "H",
            "B",
        );
        assert_eq!(feishu["msgtype"], "text");
        assert_eq!(feishu["content"]["text"], "B");

        let generic = build_webhook_payload("https://hooks.example.com/notify", &alert, "H", "B");
        assert_eq!(generic["app"], "Breso");
        assert_eq!(generic["event"], "attention");
    }

    #[test]
    fn im_bot_pairing_gate_blocks_strangers_and_authorizes_valid_code() {
        let (tx, _rx) = mpsc::channel();
        let sessions = Arc::new(SessionManager::new());
        let shared = Arc::new(ImShared {
            config: Mutex::new(ImBotsConfig::default()),
            config_dirty_gen: AtomicU64::new(0),
            statuses: Mutex::new(HashMap::new()),
            pairing_code: Mutex::new("654321".to_string()),
            selected_sessions: Mutex::new(HashMap::new()),
            projects: Mutex::new(HashMap::new()),
            language: Mutex::new(UiLanguage::En),
            sessions,
            action_tx: tx,
            stop: AtomicBool::new(false),
            stop_notify: Notify::new(),
            ui_version: Arc::new(AtomicU64::new(0)),
        });

        assert!(!shared.is_authorized(ImBotKind::Telegram, "user-1"));
        assert!(!shared.try_pair_sender(ImBotKind::Telegram, "000000", "user-1", "chat-1"));
        assert!(!shared.is_authorized(ImBotKind::Telegram, "user-1"));

        assert!(shared.try_pair_sender(ImBotKind::Telegram, "654321", "user-1", "chat-1"));
        assert!(shared.is_authorized(ImBotKind::Telegram, "user-1"));
        assert_eq!(
            shared
                .current_config(ImBotKind::Telegram)
                .push_target
                .as_deref(),
            Some("chat-1")
        );
        // Pairing code rotated after one-time use
        assert_ne!(*shared.pairing_code.lock().unwrap(), "654321".to_string());
    }

    #[test]
    fn parses_new_task_args_and_builds_feishu_interactive_card_with_buttons_and_ack() {
        assert_eq!(parse_new_task_args(""), None);
        assert_eq!(
            parse_new_task_args("breso"),
            Some(("breso".to_string(), None, None))
        );
        assert_eq!(
            parse_new_task_args("breso claude run all unit tests"),
            Some((
                "breso".to_string(),
                Some("claude".to_string()),
                Some("run all unit tests".to_string()),
            ))
        );

        let reply = ImReply {
            tone: ImReplyTone::Warning,
            title: "🟠 breso · 等待审批".to_string(),
            meta: Some("📁 **breso** · 🤖 `Claude Code` · 🌿 `main`".to_string()),
            markdown: String::new(),
            code_block: Some("Apply patch? [y/N]".to_string()),
            code_lang: "",
            footer: Some("点击按钮审批".to_string()),
            buttons: vec![
                ImCardButton {
                    label: "✅ 同意".to_string(),
                    style: "primary",
                    action: "key".to_string(),
                    session_id: "s1".to_string(),
                    value: "yes".to_string(),
                },
                ImCardButton {
                    label: "❌ 拒绝".to_string(),
                    style: "danger",
                    action: "key".to_string(),
                    session_id: "s1".to_string(),
                    value: "no".to_string(),
                },
            ],
            follow_up: None,
        };
        let card = build_feishu_reply_card(&reply);
        assert_eq!(card["header"]["template"], "orange");
        let elems = card["elements"].as_array().unwrap();
        assert!(elems.iter().any(|e| e["tag"] == "action"));
        let action_el = elems.iter().find(|e| e["tag"] == "action").unwrap();
        assert_eq!(action_el["actions"][0]["value"]["act"], "key");
        assert_eq!(action_el["actions"][0]["value"]["val"], "yes");

        // Verify Feishu card.action.trigger WS ACK wraps base64 toast JSON under code=200
        let ack_bytes = build_feishu_card_callback_ack("success", "已切换任务");
        let ack_json: Value = serde_json::from_slice(&ack_bytes).unwrap();
        assert_eq!(ack_json["code"], 200);
        let b64 = ack_json["data"].as_str().unwrap();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap();
        let inner: Value = serde_json::from_slice(&decoded).unwrap();
        assert_eq!(inner["toast"]["type"], "success");
        assert_eq!(inner["toast"]["content"], "已切换任务");
    }
}
