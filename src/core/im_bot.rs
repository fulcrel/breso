//! Multi-Platform Zero-Server Outbound IM Bot & Webhook Remote Control Engine for Breso.
//!
//! Supported channels (ALL outbound from desktop — zero public IP, zero tunnel, zero relay server):
//! - **Telegram Bot**: HTTPS Long Polling (`getUpdates`) + Inline Keyboard approval buttons.
//! - **Discord Bot**: Outbound Gateway WebSocket v10 + Button Components.
//! - **Slack Bot**: Outbound Socket Mode (`apps.connections.open`) + `chat.postMessage`.
//! - **Feishu / Lark Bot**: Outbound WebSocket Long Connection (`/callback/ws/endpoint`) with pure-Rust
//!   `pbbp2.Frame` Protobuf wire codec + `im/v1/messages` replies.
//! - **DingTalk Bot**: Outbound Stream Mode (`/v1.0/gateway/connections/open`) JSON WebSocket + `sessionWebhook`.
//! - **WeCom / Generic Webhook**: 1-way instant Attention push alerts (WeCom markdown / DingTalk / Feishu / custom JSON).
//!
//! Security:
//! - Every bidirectional channel enforces a 1-time 6-digit `/pair <CODE>` displayed on Breso Desktop.
//! - Unauthorized senders can NEVER execute prompts or inspect session outputs.
//! - Secrets live strictly in owner-only `0600` `config.json` and are NEVER logged.

use crate::models::{ImBotChannelConfig, ImBotKind, ImBotsConfig, SessionStatus, UiLanguage};
use crate::remote_control::encode_mobile_quick_key;
use crate::session_manager::{RemoteQuickAction, SessionManager};
use futures_util::{SinkExt, StreamExt};
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::HashMap;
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
    ResumeSession { session_id: String },
}

pub struct ImBotActionEnvelope {
    pub action: ImBotWorkspaceAction,
    pub reply: tokio::sync::oneshot::Sender<bool>,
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
}

impl ImBotManagerHandle {
    pub fn start(
        runtime: &Arc<tokio::runtime::Runtime>,
        config: &ImBotsConfig,
        language: UiLanguage,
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
                ImBotKind::Discord => {
                    runtime.spawn(async move { run_discord_bot(s).await });
                }
                ImBotKind::Slack => {
                    runtime.spawn(async move { run_slack_bot(s).await });
                }
                ImBotKind::Feishu => {
                    runtime.spawn(async move { run_feishu_bot(s).await });
                }
                ImBotKind::DingTalk => {
                    runtime.spawn(async move { run_dingtalk_bot(s).await });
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

        (
            Self {
                runtime: Arc::clone(runtime),
                shared,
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

    pub fn notify_attention(&self, alert: ImAttentionAlert) {
        let s = Arc::clone(&self.shared);
        self.runtime.spawn(async move {
            broadcast_attention_alert(&s, &alert).await;
        });
    }

    pub fn shutdown(&self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.stop_notify.notify_waiters();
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
// Unified Command Router & Reply Formatter (Shared Across All 5 IM Platforms)
// ============================================================================

#[derive(Clone, Debug)]
struct ImReply {
    text: String,
    actions: Vec<RemoteQuickAction>,
    session_id: Option<String>,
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
        return ImReply {
            text: help_text(zh),
            actions: Vec::new(),
            session_id: None,
        };
    }

    // 1. Pairing flow (`/pair <code>`)
    if let Some(rest) = trimmed
        .strip_prefix("/pair")
        .or_else(|| trimmed.strip_prefix("pair "))
    {
        let code = rest.trim();
        if shared.try_pair_sender(kind, code, sender_id, push_target) {
            return ImReply {
                text: if zh {
                    "✓ 配对成功！已授权当前账号控制 Breso 桌面端。\n发送 /list 查看全部任务，或直接发送文字给当前 Agent。".to_string()
                } else {
                    "✓ Paired! This chat is now authorized to control Breso Desktop.\nSend /list to see tasks, or send any prompt to the active agent.".to_string()
                },
                actions: Vec::new(),
                session_id: None,
            };
        }
        return ImReply {
            text: if zh {
                "配对码错误或已失效，请在 Breso 桌面端「设置 → 手机远程 → IM 机器人」查看最新 6 位配对码。".to_string()
            } else {
                "Invalid pairing code. Check the 6-digit code in Breso Desktop → Settings → Mobile Remote → IM Bots.".to_string()
            },
            actions: Vec::new(),
            session_id: None,
        };
    }

    // 2. Authorization gate (strangers can NEVER inspect or execute anything)
    if !shared.is_authorized(kind, sender_id) {
        return ImReply {
            text: if zh {
                "当前账号尚未授权。请发送 `/pair <桌面端6位配对码>` 完成一次性绑定。".to_string()
            } else {
                "Unauthorized sender. Send `/pair <6-digit code from Breso Desktop>` to link this chat.".to_string()
            },
            actions: Vec::new(),
            session_id: None,
        };
    }
    shared.remember_push_target(kind, push_target);

    let lower = trimmed.to_ascii_lowercase();
    if matches!(lower.as_str(), "/help" | "/start" | "help") {
        return ImReply {
            text: help_text(zh),
            actions: Vec::new(),
            session_id: None,
        };
    }

    if matches!(lower.as_str(), "/list" | "/ls" | "list") {
        return format_session_list(shared, kind, zh);
    }

    if let Some(arg) = trimmed.strip_prefix("/use ") {
        return switch_active_session(shared, kind, arg.trim(), zh);
    }

    if matches!(lower.as_str(), "/tail" | "/status" | "tail") {
        return format_active_tail(shared, kind, zh);
    }

    // Quick approval / control keys
    if let Some(key) = map_im_slash_key(&lower) {
        return send_quick_key_via_im(shared, kind, key, zh).await;
    }

    // Default: inject plain text instruction into the currently selected task
    send_prompt_via_im(shared, kind, &trimmed, zh).await
}

async fn handle_im_callback_key(
    shared: &Arc<ImShared>,
    kind: ImBotKind,
    sender_id: &str,
    push_target: &str,
    callback_data: &str,
) -> ImReply {
    let zh = shared.is_zh();
    if !shared.is_authorized(kind, sender_id) {
        return ImReply {
            text: if zh {
                "未授权操作，请先使用 /pair 配对。".to_string()
            } else {
                "Unauthorized. Please /pair first.".to_string()
            },
            actions: Vec::new(),
            session_id: None,
        };
    }
    shared.remember_push_target(kind, push_target);

    // Format: "key:<key>:<session_id>" or "tail:<session_id>"
    if let Some(sid) = callback_data.strip_prefix("tail:") {
        if !sid.is_empty() {
            shared
                .selected_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(kind, sid.to_string());
        }
        return format_active_tail(shared, kind, zh);
    }
    if let Some(rest) = callback_data.strip_prefix("key:") {
        let mut parts = rest.splitn(2, ':');
        let key = parts.next().unwrap_or("");
        if let Some(sid) = parts.next() {
            if !sid.is_empty() {
                shared
                    .selected_sessions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(kind, sid.to_string());
            }
        }
        if !key.is_empty() {
            return send_quick_key_via_im(shared, kind, key, zh).await;
        }
    }
    format_active_tail(shared, kind, zh)
}

fn sorted_sessions(shared: &ImShared) -> Vec<crate::models::SessionInfo> {
    let mut infos: Vec<_> = shared.sessions.list_infos().into_values().collect();
    infos.sort_by(|a, b| {
        let rank = |s: &crate::models::SessionInfo| match s.status {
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
        return ImReply {
            text: if zh {
                "当前没有打开任何 Agent 任务。".to_string()
            } else {
                "No active agent tasks found on Breso Desktop.".to_string()
            },
            actions: Vec::new(),
            session_id: None,
        };
    }
    let active = resolve_target_session_id(shared, kind);
    let mut lines = Vec::new();
    lines.push(if zh {
        "Breso 任务列表（发送 `/use 编号` 切换）：".to_string()
    } else {
        "Breso Tasks (send `/use <number>` to switch):".to_string()
    });
    for (idx, s) in list.iter().take(12).enumerate() {
        let icon = match s.status {
            SessionStatus::Attention => "🟠",
            SessionStatus::Running => "🟢",
            _ if s.is_live => "⚪",
            _ => "💤",
        };
        let mark = if active.as_deref() == Some(s.id.as_str()) {
            " ←"
        } else {
            ""
        };
        lines.push(format!(
            "{}. {} [{}] {}{}",
            idx + 1,
            icon,
            s.agent_name,
            s.title,
            mark
        ));
    }
    ImReply {
        text: lines.join("\n"),
        actions: Vec::new(),
        session_id: active,
    }
}

fn switch_active_session(shared: &ImShared, kind: ImBotKind, query: &str, zh: bool) -> ImReply {
    let list = sorted_sessions(shared);
    let found = if let Ok(num) = query.parse::<usize>() {
        num.checked_sub(1).and_then(|i| list.get(i))
    } else {
        let ql = query.to_ascii_lowercase();
        list.iter().find(|s| {
            s.id.starts_with(query)
                || s.title.to_ascii_lowercase().contains(&ql)
                || s.agent_name.to_ascii_lowercase().contains(&ql)
        })
    };
    let Some(target) = found else {
        return ImReply {
            text: if zh {
                format!("未找到匹配 “{query}” 的任务，请先发送 /list 查看编号。")
            } else {
                format!("No task matched '{query}'. Send /list first.")
            },
            actions: Vec::new(),
            session_id: None,
        };
    };
    shared
        .selected_sessions
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(kind, target.id.clone());
    format_active_tail(shared, kind, zh)
}

fn format_active_tail(shared: &ImShared, kind: ImBotKind, zh: bool) -> ImReply {
    let Some(sid) = resolve_target_session_id(shared, kind) else {
        return ImReply {
            text: if zh {
                "当前没有可用任务。".to_string()
            } else {
                "No session available.".to_string()
            },
            actions: Vec::new(),
            session_id: None,
        };
    };
    let Some(sess) = shared.sessions.get(&sid) else {
        return ImReply {
            text: "Session not found.".to_string(),
            actions: Vec::new(),
            session_id: None,
        };
    };
    let info = sess.info_snapshot();
    let frame = sess.serialize_remote_screen(120);
    let tail_start = frame.clean_lines.len().saturating_sub(24);
    let body = truncate_im_text(&frame.clean_lines[tail_start..].join("\n"), 2400);
    let header = format!("[{}] {}", info.agent_name, info.title);
    let text = if body.trim().is_empty() {
        format!(
            "{header}\n{}",
            if zh {
                "（暂无输出）"
            } else {
                "(no output yet)"
            }
        )
    } else {
        format!("{header}\n\n{body}")
    };
    ImReply {
        text,
        actions: frame.actions,
        session_id: Some(sid),
    }
}

async fn send_quick_key_via_im(
    shared: &Arc<ImShared>,
    kind: ImBotKind,
    key: &str,
    zh: bool,
) -> ImReply {
    let Some(sid) = resolve_target_session_id(shared, kind) else {
        return ImReply {
            text: if zh {
                "没有选中的任务。".to_string()
            } else {
                "No active task selected.".to_string()
            },
            actions: Vec::new(),
            session_id: None,
        };
    };
    let Some(bytes) = encode_mobile_quick_key(key) else {
        return ImReply {
            text: format!("Unsupported key: {key}"),
            actions: Vec::new(),
            session_id: Some(sid),
        };
    };
    ensure_session_awake(shared, &sid).await;
    if let Some(sess) = shared.sessions.get(&sid) {
        if sess.is_live() {
            sess.write_bytes(bytes);
            tokio::time::sleep(Duration::from_millis(550)).await;
            let mut reply = format_active_tail(shared, kind, zh);
            reply.text = format!(
                "✓ {} `{key}`\n{}",
                if zh { "已发送按键" } else { "Sent key" },
                reply.text
            );
            return reply;
        }
    }
    ImReply {
        text: if zh {
            "任务当前处于休眠状态且未能唤醒。".to_string()
        } else {
            "Task is dormant and could not be woken.".to_string()
        },
        actions: Vec::new(),
        session_id: Some(sid),
    }
}

async fn send_prompt_via_im(
    shared: &Arc<ImShared>,
    kind: ImBotKind,
    prompt: &str,
    zh: bool,
) -> ImReply {
    let Some(sid) = resolve_target_session_id(shared, kind) else {
        return ImReply {
            text: if zh {
                "当前没有可用任务，请先在 Breso 桌面端打开任务。".to_string()
            } else {
                "No active task found. Open a task in Breso Desktop first.".to_string()
            },
            actions: Vec::new(),
            session_id: None,
        };
    };
    ensure_session_awake(shared, &sid).await;
    if let Some(sess) = shared.sessions.get(&sid) {
        if sess.is_live() {
            sess.write_bytes(prompt.as_bytes());
            tokio::time::sleep(Duration::from_millis(45)).await;
            sess.write_bytes(b"\r");
            let info = sess.info_snapshot();
            return ImReply {
                text: if zh {
                    format!(
                        "✓ 已发送指令到 [{}] {}。\n发送 /tail 查看最新输出，等待审批时我会自动提醒你。",
                        info.agent_name, info.title
                    )
                } else {
                    format!(
                        "✓ Sent instruction to [{}] {}.\nSend /tail to inspect output; I'll notify you when it needs approval.",
                        info.agent_name, info.title
                    )
                },
                actions: Vec::new(),
                session_id: Some(sid),
            };
        }
    }
    ImReply {
        text: if zh {
            "无法向该任务写入输入（会话未运行）。".to_string()
        } else {
            "Could not deliver prompt (session is not live).".to_string()
        },
        actions: Vec::new(),
        session_id: Some(sid),
    }
}

async fn ensure_session_awake(shared: &ImShared, sid: &str) {
    if shared.sessions.get(sid).is_some_and(|s| s.is_live()) {
        return;
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    if shared
        .action_tx
        .send(ImBotActionEnvelope {
            action: ImBotWorkspaceAction::ResumeSession {
                session_id: sid.to_string(),
            },
            reply: tx,
        })
        .is_ok()
    {
        let _ = tokio::time::timeout(Duration::from_secs(4), rx).await;
        tokio::time::sleep(Duration::from_millis(350)).await;
    }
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

fn help_text(zh: bool) -> String {
    if zh {
        "Breso 远程指令：\n• 直接发文字 → 发送指令给当前 Agent\n• /list → 查看全部任务\n• /use <编号或关键词> → 切换目标任务\n• /tail → 查看最新干净输出\n• /yes /no /1 /2 /3 /enter /esc /stop → 快捷审批与按键"
            .to_string()
    } else {
        "Breso Remote Commands:\n• Plain text → send prompt to active agent\n• /list → list all tasks\n• /use <num|name> → switch active task\n• /tail → show latest clean output\n• /yes /no /1 /2 /3 /enter /esc /stop → quick approvals & keys"
            .to_string()
    }
}

fn strip_bot_mention(raw: &str) -> String {
    // Strip Discord `<@123456>`, Slack `<@U12345>`, Feishu `@_user_1` mentions cleanly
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
// Proactive Attention Broadcast (All Paired Bots + WeCom / Generic Webhook)
// ============================================================================

async fn broadcast_attention_alert(shared: &Arc<ImShared>, alert: &ImAttentionAlert) {
    let zh = shared.is_zh();
    let headline = if zh {
        format!(
            "🔔 Breso 待处理：[{}] {} ({})",
            alert.project_name, alert.title, alert.agent_name
        )
    } else {
        format!(
            "🔔 Breso Waiting: [{}] {} ({})",
            alert.project_name, alert.title, alert.agent_name
        )
    };
    let tail = truncate_im_text(alert.clean_tail.trim(), 1400);
    let hint = if alert.actions.is_empty() {
        if zh {
            "直接回复消息即可继续对话，或发 /tail 查看详情。"
        } else {
            "Reply directly to instruct this agent, or send /tail."
        }
    } else if zh {
        "点击按钮或回复 /yes /no /1 /2 快速确认。"
    } else {
        "Tap a button or reply /yes /no /1 /2 to respond."
    };
    let body = if tail.is_empty() {
        format!("{headline}\n{hint}")
    } else {
        format!("{headline}\n\n{tail}\n\n{hint}")
    };

    // Remember this waiting session as the active target for quick 1-reply response
    {
        let mut sel = shared
            .selected_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for kind in [
            ImBotKind::Telegram,
            ImBotKind::Discord,
            ImBotKind::Slack,
            ImBotKind::Feishu,
            ImBotKind::DingTalk,
        ] {
            if shared.current_config(kind).enabled {
                sel.insert(kind, alert.session_id.clone());
            }
        }
    }

    // 1. Telegram
    let tg = shared.current_config(ImBotKind::Telegram);
    if tg.enabled && tg.push_on_attention && !tg.primary_secret.trim().is_empty() {
        if let Some(chat_id) = tg.push_target.as_deref() {
            if let Ok(client) = build_http_client(Some(&tg.secondary_secret)) {
                let _ = telegram_send_message(
                    &client,
                    tg.primary_secret.trim(),
                    chat_id,
                    &body,
                    &alert.actions,
                    Some(&alert.session_id),
                )
                .await;
            }
        }
    }

    // 2. Discord
    let dc = shared.current_config(ImBotKind::Discord);
    if dc.enabled && dc.push_on_attention && !dc.primary_secret.trim().is_empty() {
        if let Some(channel_id) = dc.push_target.as_deref() {
            if let Ok(client) = build_http_client(None) {
                let _ = discord_send_message(
                    &client,
                    dc.primary_secret.trim(),
                    channel_id,
                    &body,
                    &alert.actions,
                    Some(&alert.session_id),
                )
                .await;
            }
        }
    }

    // 3. Slack
    let sl = shared.current_config(ImBotKind::Slack);
    if sl.enabled && sl.push_on_attention && !sl.primary_secret.trim().is_empty() {
        if let Some(channel_id) = sl.push_target.as_deref() {
            if let Ok(client) = build_http_client(None) {
                let _ =
                    slack_post_message(&client, sl.primary_secret.trim(), channel_id, &body).await;
            }
        }
    }

    // 4. Feishu / Lark
    let fs = shared.current_config(ImBotKind::Feishu);
    if fs.enabled
        && fs.push_on_attention
        && !fs.primary_secret.trim().is_empty()
        && !fs.secondary_secret.trim().is_empty()
    {
        if let Some(chat_id) = fs.push_target.as_deref() {
            if let Ok(client) = build_http_client(None) {
                let base = feishu_api_base(fs.international);
                if let Ok(token) = feishu_fetch_tenant_token(
                    &client,
                    base,
                    fs.primary_secret.trim(),
                    fs.secondary_secret.trim(),
                )
                .await
                {
                    let _ = feishu_send_text(&client, base, &token, chat_id, &body).await;
                }
            }
        }
    }

    // 5. DingTalk
    let dt = shared.current_config(ImBotKind::DingTalk);
    if dt.enabled && dt.push_on_attention {
        if let Some(webhook) = dt.push_target.as_deref() {
            if webhook.starts_with("https://") {
                if let Ok(client) = build_http_client(None) {
                    let _ = dingtalk_reply_webhook(&client, webhook, &body).await;
                }
            }
        }
    }

    // 6. WeCom / Generic Webhook
    let wh = shared.current_config(ImBotKind::Webhook);
    if wh.enabled && wh.push_on_attention {
        let url = wh.primary_secret.trim();
        if url.starts_with("http://") || url.starts_with("https://") {
            if let Ok(client) = build_http_client(None) {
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
                                        let _ = telegram_send_message(
                                            &client,
                                            &token,
                                            &chat_id,
                                            &reply.text,
                                            &reply.actions,
                                            reply.session_id.as_deref(),
                                        )
                                        .await;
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
                                        let reply = handle_im_callback_key(
                                            &shared,
                                            ImBotKind::Telegram,
                                            &chat_id,
                                            &chat_id,
                                            data,
                                        )
                                        .await;
                                        let _ = telegram_send_message(
                                            &client,
                                            &token,
                                            &chat_id,
                                            &reply.text,
                                            &reply.actions,
                                            reply.session_id.as_deref(),
                                        )
                                        .await;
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

async fn telegram_send_message(
    client: &Client,
    token: &str,
    chat_id: &str,
    text: &str,
    actions: &[RemoteQuickAction],
    session_id: Option<&str>,
) -> Result<(), ()> {
    let url = format!("https://api.telegram.org/bot{token}/sendMessage");
    let sid = session_id.unwrap_or("");
    let mut payload = json!({
        "chat_id": chat_id,
        "text": truncate_im_text(text, 3900),
    });
    if !actions.is_empty() {
        let mut row = Vec::new();
        for a in actions.iter().take(4) {
            row.push(json!({
                "text": a.label,
                "callback_data": format!("key:{}:{sid}", a.key),
            }));
        }
        payload["reply_markup"] = json!({ "inline_keyboard": [row] });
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
                                        let _ = discord_send_message(
                                            &client,
                                            &token,
                                            channel_id,
                                            &reply.text,
                                            &reply.actions,
                                            reply.session_id.as_deref(),
                                        ).await;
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
                                    let reply = handle_im_callback_key(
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
                                            "data": { "content": truncate_im_text(&reply.text, 1900) }
                                        }))
                                        .send()
                                        .await;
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

async fn discord_send_message(
    client: &Client,
    token: &str,
    channel_id: &str,
    text: &str,
    actions: &[RemoteQuickAction],
    session_id: Option<&str>,
) -> Result<(), ()> {
    let url = format!("https://discord.com/api/v10/channels/{channel_id}/messages");
    let sid = session_id.unwrap_or("");
    let mut payload = json!({ "content": truncate_im_text(text, 1950) });
    if !actions.is_empty() {
        let mut btns = Vec::new();
        for a in actions.iter().take(4) {
            let style = match a.style {
                "primary" => 3, // Success green
                "danger" => 4,  // Danger red
                _ => 2,         // Secondary
            };
            btns.push(json!({
                "type": 2,
                "style": style,
                "label": a.label,
                "custom_id": format!("key:{}:{sid}", a.key),
            }));
        }
        payload["components"] = json!([{ "type": 1, "components": btns }]);
    }
    client
        .post(url)
        .header("Authorization", format!("Bot {token}"))
        .json(&payload)
        .send()
        .await
        .map_err(|_| ())?;
    Ok(())
}

// ============================================================================
// 3. Slack Bot (Outbound Socket Mode — Zero Public Webhook Needed)
// ============================================================================

async fn run_slack_bot(shared: Arc<ImShared>) {
    let cfg = shared.current_config(ImBotKind::Slack);
    let bot_token = cfg.primary_secret.trim().to_string();
    let app_token = cfg.secondary_secret.trim().to_string();
    if bot_token.is_empty() || app_token.is_empty() {
        shared.set_status(
            ImBotKind::Slack,
            ImBotStatus::Error("Need both Bot Token (xoxb-) and App Token (xapp-)".to_string()),
        );
        return;
    }
    let Ok(client) = build_http_client(None) else {
        return;
    };
    let mut backoff = Duration::from_secs(3);

    while !shared.stop.load(Ordering::Acquire) {
        shared.set_status(ImBotKind::Slack, ImBotStatus::Connecting);
        let open_res = client
            .post("https://slack.com/api/apps.connections.open")
            .header("Authorization", format!("Bearer {app_token}"))
            .send()
            .await;
        let ws_url = match open_res {
            Ok(r) if r.status().is_success() => {
                let v = r.json::<Value>().await.unwrap_or_default();
                if v.get("ok").and_then(Value::as_bool) == Some(true) {
                    v.get("url").and_then(Value::as_str).map(str::to_string)
                } else {
                    let err = v
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("auth failed");
                    shared.set_status(
                        ImBotKind::Slack,
                        ImBotStatus::Error(format!("Slack: {err}")),
                    );
                    None
                }
            }
            _ => {
                shared.set_status(
                    ImBotKind::Slack,
                    ImBotStatus::Error("Cannot reach Slack API".to_string()),
                );
                None
            }
        };
        let Some(ws_url) = ws_url else {
            sleep_or_stop(&shared, backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(30));
            continue;
        };

        let Ok((ws_stream, _)) = tokio_tungstenite::connect_async(&ws_url).await else {
            sleep_or_stop(&shared, backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(30));
            continue;
        };
        shared.set_status(ImBotKind::Slack, ImBotStatus::Online);
        backoff = Duration::from_secs(3);

        let (mut write, mut read) = ws_stream.split();
        loop {
            tokio::select! {
                _ = shared.stop_notify.notified() => {
                    let _ = write.close().await;
                    return;
                }
                frame = read.next() => {
                    let Some(Ok(msg)) = frame else { break; };
                    match msg {
                        WsMessage::Ping(p) => {
                            let _ = write.send(WsMessage::Pong(p)).await;
                        }
                        WsMessage::Text(txt) => {
                            let Ok(v) = serde_json::from_str::<Value>(&txt) else { continue; };
                            if let Some(eid) = v.get("envelope_id").and_then(Value::as_str) {
                                let ack = json!({ "envelope_id": eid }).to_string();
                                let _ = write.send(WsMessage::Text(ack)).await;
                            }
                            if v.get("type").and_then(Value::as_str) == Some("disconnect") {
                                break;
                            }
                            if v.get("type").and_then(Value::as_str) == Some("events_api") {
                                let ev = &v["payload"]["event"];
                                let ev_type = ev.get("type").and_then(Value::as_str).unwrap_or("");
                                let has_bot = ev.get("bot_id").is_some() || ev.get("subtype").is_some();
                                if !has_bot && matches!(ev_type, "message" | "app_mention") {
                                    let user = ev.get("user").and_then(Value::as_str).unwrap_or("");
                                    let channel = ev.get("channel").and_then(Value::as_str).unwrap_or("");
                                    let text = ev.get("text").and_then(Value::as_str).unwrap_or("");
                                    if !user.is_empty() && !channel.is_empty() && !text.is_empty() {
                                        let reply = handle_incoming_im_message(
                                            &shared,
                                            ImBotKind::Slack,
                                            user,
                                            channel,
                                            text,
                                        ).await;
                                        let _ = slack_post_message(&client, &bot_token, channel, &reply.text).await;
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

async fn slack_post_message(
    client: &Client,
    bot_token: &str,
    channel: &str,
    text: &str,
) -> Result<(), ()> {
    client
        .post("https://slack.com/api/chat.postMessage")
        .header("Authorization", format!("Bearer {bot_token}"))
        .json(&json!({
            "channel": channel,
            "text": truncate_im_text(text, 3500),
        }))
        .send()
        .await
        .map_err(|_| ())?;
    Ok(())
}

// ============================================================================
// 4. Feishu / Lark Bot (Outbound WebSocket Long Connection + Pure-Rust Protobuf)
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
                                // Data frame -> ACK immediately with {"code":200}
                                let mut ack = f.clone();
                                ack.payload = br#"{"code":200}"#.to_vec();
                                let _ = write.send(WsMessage::Binary(ack.encode())).await;

                                // Parse Feishu im.message.receive_v1 event
                                let Ok(ev) = serde_json::from_slice::<Value>(&f.payload) else { continue; };
                                let ev_type = ev.pointer("/header/event_type").and_then(Value::as_str).unwrap_or("");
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
                                            let _ = feishu_send_text(&client, base, &tok, chat_id, &reply.text).await;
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
// 5. DingTalk Bot (Outbound Stream Mode — Pure JSON WebSocket)
// ============================================================================

async fn run_dingtalk_bot(shared: Arc<ImShared>) {
    let cfg = shared.current_config(ImBotKind::DingTalk);
    let client_id = cfg.primary_secret.trim().to_string();
    let client_secret = cfg.secondary_secret.trim().to_string();
    if client_id.is_empty() || client_secret.is_empty() {
        shared.set_status(
            ImBotKind::DingTalk,
            ImBotStatus::Error("Need both Client ID and Client Secret".to_string()),
        );
        return;
    }
    let Ok(client) = build_http_client(None) else {
        return;
    };
    let mut backoff = Duration::from_secs(3);

    while !shared.stop.load(Ordering::Acquire) {
        shared.set_status(ImBotKind::DingTalk, ImBotStatus::Connecting);
        let open_res = client
            .post("https://api.dingtalk.com/v1.0/gateway/connections/open")
            .json(&json!({
                "clientId": client_id,
                "clientSecret": client_secret,
                "subscriptions": [{ "type": "CALLBACK", "topic": "/v1.0/im/bot/messages/get" }],
                "ua": "breso-rust/0.1.0"
            }))
            .send()
            .await;

        let ws_url = match open_res {
            Ok(r) if r.status().is_success() => {
                let v = r.json::<Value>().await.unwrap_or_default();
                match (
                    v.get("endpoint").and_then(Value::as_str),
                    v.get("ticket").and_then(Value::as_str),
                ) {
                    (Some(ep), Some(tk)) => Some(format!("{ep}?ticket={tk}")),
                    _ => {
                        shared.set_status(
                            ImBotKind::DingTalk,
                            ImBotStatus::Error(
                                "DingTalk returned empty stream endpoint".to_string(),
                            ),
                        );
                        None
                    }
                }
            }
            Ok(r) => {
                shared.set_status(
                    ImBotKind::DingTalk,
                    ImBotStatus::Error(format!("DingTalk HTTP {}", r.status().as_u16())),
                );
                None
            }
            Err(_) => {
                shared.set_status(
                    ImBotKind::DingTalk,
                    ImBotStatus::Error("Cannot reach DingTalk API".to_string()),
                );
                None
            }
        };
        let Some(ws_url) = ws_url else {
            sleep_or_stop(&shared, backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(30));
            continue;
        };

        let Ok((ws_stream, _)) = tokio_tungstenite::connect_async(&ws_url).await else {
            sleep_or_stop(&shared, backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(30));
            continue;
        };
        shared.set_status(ImBotKind::DingTalk, ImBotStatus::Online);
        backoff = Duration::from_secs(3);

        let (mut write, mut read) = ws_stream.split();
        loop {
            tokio::select! {
                _ = shared.stop_notify.notified() => {
                    let _ = write.close().await;
                    return;
                }
                frame = read.next() => {
                    let Some(Ok(msg)) = frame else { break; };
                    match msg {
                        WsMessage::Ping(p) => {
                            let _ = write.send(WsMessage::Pong(p)).await;
                        }
                        WsMessage::Text(txt) => {
                            let Ok(v) = serde_json::from_str::<Value>(&txt) else { continue; };
                            let msg_type = v.get("type").and_then(Value::as_str).unwrap_or("");
                            let topic = v.pointer("/headers/topic").and_then(Value::as_str).unwrap_or("");
                            let msg_id = v.pointer("/headers/messageId").and_then(Value::as_str).unwrap_or("");
                            let raw_data = v.get("data").and_then(Value::as_str).unwrap_or("{}");

                            if msg_type == "SYSTEM" && topic == "ping" {
                                let pong = json!({
                                    "code": 200,
                                    "headers": { "contentType": "application/json", "messageId": msg_id },
                                    "message": "OK",
                                    "data": raw_data
                                }).to_string();
                                if write.send(WsMessage::Text(pong)).await.is_err() {
                                    break;
                                }
                            } else if msg_type == "SYSTEM" && topic == "disconnect" {
                                break;
                            } else if msg_type == "CALLBACK" {
                                let ack = json!({
                                    "code": 200,
                                    "headers": { "contentType": "application/json", "messageId": msg_id },
                                    "message": "OK",
                                    "data": "{}"
                                }).to_string();
                                let _ = write.send(WsMessage::Text(ack)).await;

                                let Ok(ev) = serde_json::from_str::<Value>(raw_data) else { continue; };
                                let sender = ev.get("senderStaffId")
                                    .or_else(|| ev.get("senderId"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                let webhook = ev.get("sessionWebhook").and_then(Value::as_str).unwrap_or("");
                                let text = ev.pointer("/text/content").and_then(Value::as_str).unwrap_or("");
                                if !sender.is_empty() && !webhook.is_empty() && !text.is_empty() {
                                    let reply = handle_incoming_im_message(
                                        &shared,
                                        ImBotKind::DingTalk,
                                        sender,
                                        webhook,
                                        text,
                                    ).await;
                                    let _ = dingtalk_reply_webhook(&client, webhook, &reply.text).await;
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

async fn dingtalk_reply_webhook(client: &Client, webhook: &str, text: &str) -> Result<(), ()> {
    client
        .post(webhook)
        .json(&json!({
            "msgtype": "text",
            "text": { "content": truncate_im_text(text, 3500) }
        }))
        .send()
        .await
        .map_err(|_| ())?;
    Ok(())
}

// ============================================================================
// Utilities
// ============================================================================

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
}
