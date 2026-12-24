use crate::hook_server::HOOK_TOKEN_ENV;
use crate::models::{AgentHookKind, AgentPreset, ProxyMode, WorkspaceTarget};
use crate::platform;
use crate::remote_ssh;
use md5::{Digest, Md5};
use portable_pty::CommandBuilder;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellKind {
    Zsh,
    Fish,
    PowerShell,
    Cmd,
    Wsl(Option<String>),
    PosixOther,
}

impl ShellKind {
    pub fn from_spec(shell: &str) -> Self {
        let trimmed = shell.trim();
        if let Some(rest) = trimmed
            .strip_prefix("wsl:")
            .or_else(|| trimmed.strip_prefix("WSL:"))
        {
            let distro = rest.trim();
            return Self::Wsl((!distro.is_empty()).then(|| distro.to_string()));
        }
        let base = trimmed
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(trimmed)
            .to_ascii_lowercase();
        let stem = base.strip_suffix(".exe").unwrap_or(&base);
        match stem {
            "zsh" => Self::Zsh,
            "fish" => Self::Fish,
            "pwsh" | "powershell" => Self::PowerShell,
            "cmd" => Self::Cmd,
            "wsl" => Self::Wsl(None),
            _ => Self::PosixOther,
        }
    }
}

pub struct ShellLaunchParams<'a> {
    pub shell: &'a str,
    pub session_id: &'a str,
    pub run_id: u64,
    pub cwd: &'a str,
    pub target: &'a WorkspaceTarget,
    pub proxy_mode: &'a ProxyMode,
    pub local_proxy_port: Option<u16>,
    pub no_proxy_rules: &'a [String],
    pub ca_cert_path: Option<&'a str>,
    pub agent: &'a AgentPreset,
    pub override_args: Option<&'a [String]>,
    pub initial_command: Option<&'a str>,
    pub hook_endpoint: Option<(u16, &'a str)>,
    /// When true on SSH tmux sessions, kills the existing tmux session before starting a fresh one
    /// so updated proxy/environment variables actually apply to the agent process.
    pub recreate_tmux: bool,
}

pub struct PreparedShellLaunch {
    pub cmd: CommandBuilder,
    pub runtime_dir: Option<PathBuf>,
    pub hooks_wired_working: bool,
    pub hooks_wired_done: bool,
    pub router_wired: bool,
}

pub struct SessionHookPlan {
    pub extra_args: Vec<String>,
    pub working_wired: bool,
    pub done_wired: bool,
}

fn breso_exe_for_hooks() -> String {
    std::env::current_exe()
        .ok()
        .map(|p| platform::strip_verbatim_prefix(&p.to_string_lossy()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Breso".to_string())
}

/// Writes ephemeral per-session hook configs inside the private session runtime directory
/// and returns extra CLI args + exact capability flags.
/// Uses Breso's own `--emit-hook` fast-path binary with `BRESO_HOOK_TOKEN` in env —
/// zero `/usr/bin/curl` dependency, zero tokens in URLs/argv, identical across macOS/Windows/Linux.
pub fn write_session_hook_plan(
    run_dir: &Path,
    session_id: &str,
    run_id: u64,
    agent: &AgentPreset,
    hook_endpoint: Option<(u16, &str)>,
    is_wsl: bool,
) -> SessionHookPlan {
    let Some((port, token)) = hook_endpoint else {
        return SessionHookPlan {
            extra_args: Vec::new(),
            working_wired: false,
            done_wired: false,
        };
    };

    // Inside WSL2, Linux agents cannot invoke a Windows PE binary without interop/path translation
    // and loopback port bridging; keep WSL hooks conservative unless explicitly wired.
    if is_wsl {
        return SessionHookPlan {
            extra_args: Vec::new(),
            working_wired: false,
            done_wired: false,
        };
    }

    let exe = breso_exe_for_hooks();
    let hook_kind = effective_hook_kind(agent);
    // Write a 0600 per-session token file so agent subprocesses that strip custom env vars
    // (such as Codex `notify`) can still authenticate `--emit-hook` without leaking secrets in argv.
    let token_file_path = run_dir.join("hook.token");
    let token_file_arg = if platform::write_private_file(&token_file_path, token.as_bytes()).is_ok()
    {
        Some(platform::strip_verbatim_prefix(
            &token_file_path.to_string_lossy(),
        ))
    } else {
        None
    };

    match hook_kind {
        AgentHookKind::ClaudeSettings => {
            let make_cmd = |state: &str| {
                // Double-quoted executable path works identically across POSIX sh/zsh/bash and Windows cmd.exe/pwsh
                let escaped_exe = exe.replace('"', "\\\"");
                let tf = token_file_arg
                    .as_deref()
                    .map(|p| format!(" --token-file \"{}\"", p.replace('"', "\\\"")))
                    .unwrap_or_default();
                format!(
                    "\"{escaped_exe}\" --emit-hook --port {port} --sid {session_id} --run {run_id} --state {state}{tf}"
                )
            };
            let settings_json = serde_json::json!({
                "hooks": {
                    "UserPromptSubmit": [{
                        "hooks": [{ "type": "command", "command": make_cmd("working") }]
                    }],
                    "PreToolUse": [{
                        "matcher": "*",
                        "hooks": [{ "type": "command", "command": make_cmd("working") }]
                    }],
                    "Notification": [{
                        "hooks": [{ "type": "command", "command": make_cmd("attention") }]
                    }],
                    "Stop": [{
                        "hooks": [{ "type": "command", "command": make_cmd("done") }]
                    }]
                }
            });
            let path = run_dir.join("claude-hooks.json");
            if let Ok(text) = serde_json::to_string(&settings_json) {
                if platform::write_private_file(&path, text.as_bytes()).is_ok() {
                    return SessionHookPlan {
                        extra_args: vec![
                            "--settings".to_string(),
                            platform::strip_verbatim_prefix(&path.to_string_lossy()),
                        ],
                        working_wired: true,
                        done_wired: true,
                    };
                }
            }
            SessionHookPlan {
                extra_args: Vec::new(),
                working_wired: false,
                done_wired: false,
            }
        }
        AgentHookKind::CodexNotify => {
            // Codex `notify=[...]` executes argv directly and appends a JSON payload arg at the end;
            // `Breso --emit-hook` cleanly ignores trailing positional args on all OSes.
            let port_str = port.to_string();
            let run_str = run_id.to_string();
            let mut notify_argv: Vec<&str> = vec![
                exe.as_str(),
                "--emit-hook",
                "--port",
                &port_str,
                "--sid",
                session_id,
                "--run",
                &run_str,
                "--state",
                "done",
            ];
            if let Some(ref tf) = token_file_arg {
                notify_argv.push("--token-file");
                notify_argv.push(tf.as_str());
            }
            let toml_array = notify_argv
                .iter()
                .map(|s| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")))
                .collect::<Vec<_>>()
                .join(",");
            SessionHookPlan {
                extra_args: vec!["-c".to_string(), format!("notify=[{toml_array}]")],
                working_wired: false,
                done_wired: true,
            }
        }
        AgentHookKind::OscOnly | AgentHookKind::None | AgentHookKind::Unknown => SessionHookPlan {
            extra_args: Vec::new(),
            working_wired: false,
            done_wired: false,
        },
    }
}

fn effective_hook_kind(agent: &AgentPreset) -> AgentHookKind {
    if agent.hook_kind != AgentHookKind::None {
        return agent.hook_kind.clone();
    }
    match agent.id.as_str() {
        "claude" => AgentHookKind::ClaudeSettings,
        "codex" => AgentHookKind::CodexNotify,
        _ => AgentHookKind::None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderHistoryState {
    /// Verified this exact folder strictly owns a resumable conversation for this agent.
    HasHistory,
    /// Verified this exact folder has NO strictly-owned resumable conversation -> launch fresh directly.
    NoHistory,
    /// Custom/remote CLI whose local storage isn't known.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderResumePlan {
    /// Verified this exact folder strictly owns a resumable session; launch with these exact args
    /// (e.g. `agy --conversation <id>`, `codex resume <id>`, `opencode --session <id>`).
    ResumeExact(Vec<String>),
    /// Verified this exact folder has NO strictly-owned resumable session -> launch fresh.
    Fresh,
    /// Custom/unrecognized CLI whose local storage isn't known -> fall back to configured `resume_args`.
    FallbackToPreset,
}

/// Resolves the exact, strictly folder-scoped resume arguments for any built-in agent CLI.
/// Guarantees NO built-in agent can silently cross-resume another folder's conversation
/// (even when `agy`'s `last_conversations.json` has been poisoned by an ancestor/global fallback,
/// or when `opencode` non-git folders share `projectId = "global"`).
/// Never reads any auth/oauth/token/settings file or transcript body.
pub fn resolve_agent_folder_resume(
    agent_id: &str,
    cwd: &str,
    default_resume_args: &[String],
) -> FolderResumePlan {
    match agent_id {
        "agy" => match resolve_agy_exact_conversation(cwd) {
            Some(cid) => FolderResumePlan::ResumeExact(vec!["--conversation".to_string(), cid]),
            None => FolderResumePlan::Fresh,
        },
        "codex" => match resolve_codex_exact_session(cwd) {
            Some(sid) => FolderResumePlan::ResumeExact(vec!["resume".to_string(), sid]),
            None => FolderResumePlan::Fresh,
        },
        "claude" => {
            if has_claude_cached_conversation(cwd) {
                let args = if default_resume_args.is_empty() {
                    vec!["--continue".to_string()]
                } else {
                    default_resume_args.to_vec()
                };
                FolderResumePlan::ResumeExact(args)
            } else {
                FolderResumePlan::Fresh
            }
        }
        "gemini" => {
            if has_gemini_cached_conversation(cwd) {
                let args = if default_resume_args.is_empty() {
                    vec!["--resume".to_string(), "latest".to_string()]
                } else {
                    default_resume_args.to_vec()
                };
                FolderResumePlan::ResumeExact(args)
            } else {
                FolderResumePlan::Fresh
            }
        }
        "opencode" => match resolve_opencode_exact_session(cwd) {
            SessionLookup::Found(sid) => {
                FolderResumePlan::ResumeExact(vec!["--session".to_string(), sid])
            }
            SessionLookup::NotFound => FolderResumePlan::Fresh,
            SessionLookup::Unavailable => FolderResumePlan::FallbackToPreset,
        },
        "pi" => match resolve_pi_exact_session(cwd) {
            Some(sid) => FolderResumePlan::ResumeExact(vec!["--session".to_string(), sid]),
            None => FolderResumePlan::Fresh,
        },
        "cursor" => match resolve_cursor_exact_session(cwd) {
            SessionLookup::Found(cid) => {
                FolderResumePlan::ResumeExact(vec!["--resume".to_string(), cid])
            }
            SessionLookup::NotFound => FolderResumePlan::Fresh,
            SessionLookup::Unavailable => FolderResumePlan::FallbackToPreset,
        },
        "qwen" => match resolve_qwen_exact_session(cwd) {
            SessionLookup::Found(sid) => {
                FolderResumePlan::ResumeExact(vec!["--resume".to_string(), sid])
            }
            SessionLookup::NotFound => FolderResumePlan::Fresh,
            SessionLookup::Unavailable => FolderResumePlan::FallbackToPreset,
        },
        "cline" => match resolve_cline_exact_session(cwd) {
            SessionLookup::Found(sid) => {
                FolderResumePlan::ResumeExact(vec!["--id".to_string(), sid])
            }
            SessionLookup::NotFound => FolderResumePlan::Fresh,
            SessionLookup::Unavailable => FolderResumePlan::FallbackToPreset,
        },
        "copilot" => match resolve_copilot_exact_session(cwd) {
            SessionLookup::Found(sid) => {
                FolderResumePlan::ResumeExact(vec![format!("--resume={sid}")])
            }
            SessionLookup::NotFound => FolderResumePlan::Fresh,
            SessionLookup::Unavailable => FolderResumePlan::FallbackToPreset,
        },
        "kilo" => match resolve_kilo_exact_session(cwd) {
            SessionLookup::Found(sid) => {
                FolderResumePlan::ResumeExact(vec!["--session".to_string(), sid])
            }
            SessionLookup::NotFound => FolderResumePlan::Fresh,
            SessionLookup::Unavailable => FolderResumePlan::FallbackToPreset,
        },
        _ => FolderResumePlan::FallbackToPreset,
    }
}

/// Unified folder-history probe across built-in agents so UI previews and launch decisions
/// share the exact same single source of truth.
pub fn probe_agent_folder_history(agent_id: &str, cwd: &str) -> FolderHistoryState {
    match resolve_agent_folder_resume(agent_id, cwd, &[]) {
        FolderResumePlan::ResumeExact(_) => FolderHistoryState::HasHistory,
        FolderResumePlan::Fresh => FolderHistoryState::NoHistory,
        FolderResumePlan::FallbackToPreset => FolderHistoryState::Unknown,
    }
}

/// Checks whether Gemini CLI has at least one non-empty chat session file for `cwd`
/// under `~/.gemini/tmp/<project>/{.project_root, chats/*}`.
pub fn has_gemini_cached_conversation(cwd: &str) -> bool {
    let Some(home) = dirs::home_dir() else {
        return false;
    };
    has_gemini_cached_conversation_in(&home.join(".gemini").join("tmp"), cwd)
}

pub(crate) fn has_gemini_cached_conversation_in(tmp_root: &Path, cwd: &str) -> bool {
    let case_insensitive = cfg!(windows);
    let mut target_keys = Vec::new();
    let k1 = platform::normalize_path_key(cwd, case_insensitive);
    if !k1.is_empty() {
        target_keys.push(k1);
    }
    if let Ok(canon) = platform::canonicalize_clean(Path::new(cwd)) {
        let k2 = platform::normalize_path_key(&canon.to_string_lossy(), case_insensitive);
        if !k2.is_empty() && !target_keys.contains(&k2) {
            target_keys.push(k2);
        }
    }
    if target_keys.is_empty() {
        return false;
    }

    let Ok(entries) = fs::read_dir(tmp_root) else {
        return false;
    };
    for entry in entries.flatten().take(256) {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Ok(root_raw) = fs::read_to_string(dir.join(".project_root")) else {
            continue;
        };
        let root_trimmed = root_raw.trim();
        let root_key = platform::normalize_path_key(root_trimmed, case_insensitive);
        let root_canon = platform::canonicalize_clean(Path::new(root_trimmed))
            .ok()
            .map(|p| platform::normalize_path_key(&p.to_string_lossy(), case_insensitive));
        let matches = target_keys
            .iter()
            .any(|t| t == &root_key || root_canon.as_deref() == Some(t.as_str()));
        if !matches {
            continue;
        }
        let Ok(chats) = fs::read_dir(dir.join("chats")) else {
            continue;
        };
        for chat in chats.flatten() {
            if chat.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
                return true;
            }
        }
    }
    false
}

/// Encodes a local directory path into Claude Code's `~/.claude/projects/<slug>` directory name
/// (all non-ASCII-alphanumeric characters are replaced with `-`, matching Claude Code's sanitizer).
pub fn claude_project_dir_slug(cwd: &str) -> String {
    let trimmed = cwd.trim_end_matches(['/', '\\']);
    trimmed
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Checks whether Claude Code has at least one non-empty `.jsonl` session transcript for `cwd`
/// under `~/.claude/projects/<slug>/`. Never reads auth/settings or transcript contents.
pub fn has_claude_cached_conversation(cwd: &str) -> bool {
    let Some(home) = dirs::home_dir() else {
        return false;
    };
    has_claude_cached_conversation_in(&home.join(".claude").join("projects"), cwd)
}

pub(crate) fn has_claude_cached_conversation_in(projects_root: &Path, cwd: &str) -> bool {
    let mut candidates = Vec::new();
    let s1 = claude_project_dir_slug(cwd);
    if !s1.is_empty() {
        candidates.push(s1);
    }
    if let Ok(canon) = platform::canonicalize_clean(Path::new(cwd)) {
        let s2 = claude_project_dir_slug(&canon.to_string_lossy());
        if !s2.is_empty() && !candidates.contains(&s2) {
            candidates.push(s2);
        }
    }
    for slug in candidates {
        let dir = projects_root.join(slug);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("jsonl")
                && entry.metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
            {
                return true;
            }
        }
    }
    false
}

/// Resolves the exact `agy` conversation ID strictly owned by `cwd` by cross-verifying
/// `~/.gemini/antigravity-cli/cache/last_conversations.json` against
/// `~/.gemini/antigravity-cli/cache/conversation_metadata.json`'s `WorkspaceURIs`.
/// Rejects poisoned entries where `agy --continue` previously wrote a parent/other folder's ID
/// into `last_conversations.json`, and returns the exact ID for `agy --conversation <id>`.
/// Never reads any auth/oauth/token/settings file or transcript body.
pub fn resolve_agy_exact_conversation(cwd: &str) -> Option<String> {
    let home = dirs::home_dir()?;
    let root = home.join(".gemini").join("antigravity-cli");
    resolve_agy_exact_conversation_in(&root.join("cache"), &root.join("conversations"), cwd)
}

pub(crate) fn resolve_agy_exact_conversation_in(
    cache_dir: &Path,
    conversations_dir: &Path,
    cwd: &str,
) -> Option<String> {
    let last_json = read_capped_string(&cache_dir.join("last_conversations.json"), 2 * 1024 * 1024);
    let meta_json = read_capped_string(
        &cache_dir.join("conversation_metadata.json"),
        16 * 1024 * 1024,
    );
    let check_db_exists = conversations_dir.is_dir();
    resolve_agy_conversation_from_json(last_json.as_deref(), meta_json.as_deref(), cwd, |cid| {
        !check_db_exists || conversations_dir.join(format!("{cid}.db")).is_file()
    })
}

fn read_capped_string(path: &Path, max_bytes: u64) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut raw = String::new();
    file.take(max_bytes).read_to_string(&mut raw).ok()?;
    Some(raw)
}

fn agy_strict_cwd_keys(cwd: &str) -> Vec<String> {
    let case_insensitive = cfg!(windows);
    let mut keys = Vec::new();
    let mut push_key = |p: &str| {
        let k = platform::normalize_path_key(p, case_insensitive);
        if !k.is_empty() && !keys.contains(&k) {
            keys.push(k);
        }
    };
    push_key(cwd);
    if let Ok(canon) = platform::canonicalize_clean(Path::new(cwd)) {
        push_key(&canon.to_string_lossy());
    }
    keys
}

fn agy_entry_strictly_matches_cwd(entry: &serde_json::Value, target_keys: &[String]) -> bool {
    if entry
        .get("is_internal")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return false;
    }
    let Some(summary) = entry.get("summary") else {
        return false;
    };
    if summary
        .get("Internal")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || summary
            .get("Archived")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    {
        return false;
    }
    let Some(uris) = summary.get("WorkspaceURIs").and_then(|v| v.as_array()) else {
        return false;
    };
    if uris.is_empty() {
        return false;
    }
    uris.iter().any(|u| {
        u.as_str()
            .is_some_and(|raw| matches_any_target(raw, target_keys))
    })
}

fn agy_entry_sort_key(entry: &serde_json::Value) -> &str {
    entry
        .get("summary")
        .and_then(|s| s.get("UpdatedAt"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty() && !s.starts_with("0001-01-01"))
        .or_else(|| entry.get("last_modified_time").and_then(|v| v.as_str()))
        .unwrap_or("")
}

pub(crate) fn resolve_agy_conversation_from_json<F>(
    last_json: Option<&str>,
    meta_json: Option<&str>,
    cwd: &str,
    db_exists: F,
) -> Option<String>
where
    F: Fn(&str) -> bool,
{
    let target_keys = agy_strict_cwd_keys(cwd);
    if target_keys.is_empty() {
        return None;
    }

    let meta_val = meta_json.and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok());
    let meta_convs = meta_val
        .as_ref()
        .and_then(|v| v.get("conversations"))
        .and_then(|v| v.as_object());

    // 1) Check `last_conversations.json` for an exact `cwd` entry, but ALWAYS cross-check
    //    ownership against `conversation_metadata.json` and uniqueness across folders.
    if let Some(last_val) =
        last_json.and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
    {
        if let Some(map) = last_val.as_object() {
            let mut cid_dir_counts: std::collections::HashMap<String, usize> =
                std::collections::HashMap::new();
            let mut matched_cid: Option<String> = None;

            for (k, v) in map {
                let cid_opt = v
                    .as_str()
                    .or_else(|| v.get("conversationId").and_then(|x| x.as_str()))
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let Some(cid) = cid_opt else {
                    continue;
                };
                *cid_dir_counts.entry(cid.to_string()).or_insert(0) += 1;
                if matches_any_target(k, &target_keys) {
                    matched_cid = Some(cid.to_string());
                }
            }

            if let Some(cid) = matched_cid {
                if let Some(entry) = meta_convs.and_then(|m| m.get(&cid)) {
                    // Metadata exists -> MUST strictly verify WorkspaceURIs == cwd
                    if agy_entry_strictly_matches_cwd(entry, &target_keys) && db_exists(&cid) {
                        return Some(cid);
                    }
                    // Otherwise this `last_conversations.json` entry was poisoned by a cross-folder fallback!
                } else {
                    // Brand-new conversation not yet flushed to `conversation_metadata.json`:
                    // accept ONLY when NO other directory shares this ID and the `.db` file exists.
                    let unique_in_cache = cid_dir_counts.get(&cid).copied().unwrap_or(0) == 1;
                    if unique_in_cache && db_exists(&cid) {
                        return Some(cid);
                    }
                }
            }
        }
    }

    // 2) Fallback: scan `conversation_metadata.json` for the latest conversation whose
    //    `WorkspaceURIs` strictly matches `cwd` (auto-recovers even when `last_conversations.json`
    //    was poisoned or missing).
    if let Some(convs) = meta_convs {
        let mut best: Option<(&str, &str)> = None;
        for (cid, entry) in convs {
            if !agy_entry_strictly_matches_cwd(entry, &target_keys) || !db_exists(cid) {
                continue;
            }
            let ts = agy_entry_sort_key(entry);
            if best.is_none_or(|(best_ts, _)| ts > best_ts) {
                best = Some((ts, cid.as_str()));
            }
        }
        if let Some((_, cid)) = best {
            return Some(cid.to_string());
        }
    }

    None
}

/// Resolves the most recent Codex CLI session strictly matching `cwd` by inspecting ONLY
/// line 1 (`session_meta`) of recent files in `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`.
/// Never reads auth files or transcript messages.
pub fn resolve_codex_exact_session(cwd: &str) -> Option<String> {
    let home = dirs::home_dir()?;
    resolve_codex_exact_session_in(&home.join(".codex").join("sessions"), cwd)
}

pub(crate) fn resolve_codex_exact_session_in(sessions_root: &Path, cwd: &str) -> Option<String> {
    let target_keys = agy_strict_cwd_keys(cwd);
    if target_keys.is_empty() || !sessions_root.is_dir() {
        return None;
    }

    let mut inspected = 0usize;
    let max_files = 256usize;

    let mut years: Vec<PathBuf> = fs::read_dir(sessions_root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    years.sort_by(|a, b| b.file_name().cmp(&a.file_name()));

    for year_dir in years {
        let mut months: Vec<PathBuf> = fs::read_dir(&year_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        months.sort_by(|a, b| b.file_name().cmp(&a.file_name()));

        for month_dir in months {
            let mut days: Vec<PathBuf> = fs::read_dir(&month_dir)
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            days.sort_by(|a, b| b.file_name().cmp(&a.file_name()));

            for day_dir in days {
                let mut files: Vec<PathBuf> = fs::read_dir(&day_dir)
                    .ok()
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("jsonl"))
                    .collect();
                files.sort_by(|a, b| b.file_name().cmp(&a.file_name()));

                for fp in files {
                    inspected += 1;
                    if inspected > max_files {
                        return None;
                    }
                    if let Some((sid, scwd)) = read_codex_session_meta_header(&fp) {
                        if matches_any_target(&scwd, &target_keys) {
                            return Some(sid);
                        }
                    }
                }
            }
        }
    }
    None
}

fn read_codex_session_meta_header(path: &Path) -> Option<(String, String)> {
    use std::io::BufRead;
    let file = File::open(path).ok()?;
    // Codex v0.180+ `session_meta` lines regularly exceed 29 KB due to `base_instructions`.
    let mut reader = std::io::BufReader::new(file.take(256 * 1024));
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let val: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    if val.get("type").and_then(|v| v.as_str()) != Some("session_meta") {
        return None;
    }
    let payload = val.get("payload")?;
    // Skip internal subagent rollouts (e.g. `{"subagent": {"other": "guardian"}}`) and headless `exec` runs.
    if let Some(source) = payload.get("source") {
        if source.is_object() || source.as_str() == Some("exec") {
            return None;
        }
    }
    let id = payload.get("id")?.as_str()?.trim();
    let cwd = payload.get("cwd")?.as_str()?.trim();
    if id.is_empty() || cwd.is_empty() {
        return None;
    }
    Some((id.to_string(), cwd.to_string()))
}

fn pi_sessions_root() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("PI_CODING_AGENT_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed).join("sessions"));
        }
    }
    dirs::home_dir().map(|h| h.join(".pi").join("agent").join("sessions"))
}

/// Resolves the most recent Pi session strictly matching `cwd` by inspecting ONLY the
/// first-line session header (`{"type":"session","id":...,"cwd":...}`) of session files under
/// `~/.pi/agent/sessions/` (or `$PI_CODING_AGENT_DIR/sessions/`). Never reads transcript bodies.
pub fn resolve_pi_exact_session(cwd: &str) -> Option<String> {
    let root = pi_sessions_root()?;
    resolve_pi_exact_session_in(&root, cwd)
}

pub(crate) fn resolve_pi_exact_session_in(sessions_root: &Path, cwd: &str) -> Option<String> {
    let target_keys = agy_strict_cwd_keys(cwd);
    if target_keys.is_empty() || !sessions_root.is_dir() {
        return None;
    }
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    let Ok(dirs) = fs::read_dir(sessions_root) else {
        return None;
    };
    for dir_entry in dirs.flatten() {
        let dir_path = dir_entry.path();
        if !dir_path.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir_path) else {
            continue;
        };
        for entry in entries.flatten() {
            let fp = entry.path();
            if fp.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let mtime = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            files.push((mtime, fp));
        }
    }
    files.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, fp) in files.into_iter().take(256) {
        if let Some((sid, scwd)) = read_pi_session_header(&fp) {
            if matches_any_target(&scwd, &target_keys) {
                return Some(sid);
            }
        }
    }
    None
}

fn read_pi_session_header(path: &Path) -> Option<(String, String)> {
    use std::io::BufRead;
    let file = File::open(path).ok()?;
    let mut reader = std::io::BufReader::new(file.take(16 * 1024));
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let val: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    if val.get("type").and_then(|v| v.as_str()) != Some("session") {
        return None;
    }
    let id = val.get("id")?.as_str()?.trim();
    let cwd = val.get("cwd")?.as_str()?.trim();
    if id.is_empty() || cwd.is_empty() {
        return None;
    }
    Some((id.to_string(), cwd.to_string()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SessionLookup {
    Found(String),
    NotFound,
    Unavailable,
}

fn opencode_db_path() -> Option<PathBuf> {
    if let Some(home) = dirs::home_dir() {
        let xdg = home
            .join(".local")
            .join("share")
            .join("opencode")
            .join("opencode.db");
        if xdg.is_file() {
            return Some(xdg);
        }
    }
    if let Some(data_local) = dirs::data_local_dir() {
        let p = data_local.join("opencode").join("opencode.db");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Resolves the latest OpenCode session strictly matching `cwd` (preventing `opencode --continue`
/// from crossing directories that share `projectId = "global"`).
/// Uses a read-only `sqlite3` query with zero user-input interpolation.
pub(crate) fn resolve_opencode_exact_session(cwd: &str) -> SessionLookup {
    let target_keys = agy_strict_cwd_keys(cwd);
    if target_keys.is_empty() {
        return SessionLookup::NotFound;
    }
    let Some(db_path) = opencode_db_path() else {
        return SessionLookup::NotFound;
    };
    let output = platform::background_command("sqlite3")
        .arg("-readonly")
        .arg("-separator")
        .arg("\t")
        .arg(&db_path)
        .arg("SELECT id, directory FROM session WHERE time_archived IS NULL ORDER BY time_updated DESC LIMIT 300;")
        .output();
    let Ok(out) = output else {
        return SessionLookup::Unavailable;
    };
    if !out.status.success() {
        return SessionLookup::Unavailable;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    match parse_opencode_session_rows(&stdout, &target_keys) {
        Some(sid) => SessionLookup::Found(sid),
        None => SessionLookup::NotFound,
    }
}

pub(crate) fn parse_opencode_session_rows(stdout: &str, target_keys: &[String]) -> Option<String> {
    for line in stdout.lines() {
        let Some((id, dir)) = line.split_once('\t') else {
            continue;
        };
        let id = id.trim();
        let dir = dir.trim();
        if !id.is_empty() && !dir.is_empty() && matches_any_target(dir, target_keys) {
            return Some(id.to_string());
        }
    }
    None
}

fn kilo_db_path() -> Option<PathBuf> {
    if let Some(home) = dirs::home_dir() {
        let p = home
            .join(".local")
            .join("share")
            .join("kilo")
            .join("kilo.db");
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(data_local) = dirs::data_local_dir() {
        let p = data_local.join("kilo").join("kilo.db");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Resolves the latest Kilo Code session strictly matching `cwd` from `kilo.db`
/// (`kilo db path` reports `~/.local/share/kilo/kilo.db`), launching `--session <id>`.
pub(crate) fn resolve_kilo_exact_session(cwd: &str) -> SessionLookup {
    let target_keys = agy_strict_cwd_keys(cwd);
    if target_keys.is_empty() {
        return SessionLookup::NotFound;
    }
    let Some(db_path) = kilo_db_path() else {
        return SessionLookup::NotFound;
    };
    query_kilo_sessions_db(&db_path, &target_keys)
}

pub(crate) fn query_kilo_sessions_db(db_path: &Path, target_keys: &[String]) -> SessionLookup {
    let output = platform::background_command("sqlite3")
        .arg("-readonly")
        .arg("-separator")
        .arg("\t")
        .arg(db_path)
        .arg("SELECT id, directory FROM session WHERE time_archived IS NULL AND parent_id IS NULL ORDER BY time_updated DESC LIMIT 300;")
        .output();
    let Ok(out) = output else {
        return SessionLookup::Unavailable;
    };
    if !out.status.success() {
        return SessionLookup::Unavailable;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    match parse_opencode_session_rows(&stdout, target_keys) {
        Some(sid) => SessionLookup::Found(sid),
        None => SessionLookup::NotFound,
    }
}

fn nonempty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn cursor_config_dir() -> Option<PathBuf> {
    if let Some(dir) = nonempty_env("CURSOR_CONFIG_DIR") {
        return Some(PathBuf::from(dir));
    }
    if let Some(xdg) = nonempty_env("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(xdg).join("cursor"));
    }
    dirs::home_dir().map(|h| h.join(".cursor"))
}

/// Cursor CLI hashes `path.resolve(cwd)` as lowercase MD5 hex and stores local chats under
/// `<config-dir>/chats/<hash>/<chat-id>/store.db`.
pub(crate) fn cursor_cwd_hash(cwd: &str) -> Option<String> {
    let resolved = std::path::absolute(Path::new(cwd)).ok()?;
    let digest = Md5::digest(resolved.to_string_lossy().as_bytes());
    Some(digest.iter().map(|b| format!("{b:02x}")).collect())
}

pub(crate) fn resolve_cursor_exact_session(cwd: &str) -> SessionLookup {
    let Some(config_dir) = cursor_config_dir() else {
        return SessionLookup::Unavailable;
    };
    let Some(hash) = cursor_cwd_hash(cwd) else {
        return SessionLookup::Unavailable;
    };
    resolve_cursor_exact_session_in(&config_dir.join("chats").join(hash))
}

pub(crate) fn resolve_cursor_exact_session_in(chats_dir: &Path) -> SessionLookup {
    if !chats_dir.is_dir() {
        return SessionLookup::NotFound;
    }
    let Ok(entries) = fs::read_dir(chats_dir) else {
        return SessionLookup::NotFound;
    };
    let mut best: Option<(std::time::SystemTime, String)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(chat_id) = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Ok(meta) = fs::metadata(path.join("store.db")) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(t, _)| mtime > *t) {
            best = Some((mtime, chat_id.to_string()));
        }
    }
    match best {
        Some((_, id)) => SessionLookup::Found(id),
        None => SessionLookup::NotFound,
    }
}

fn qwen_runtime_root() -> Option<PathBuf> {
    if let Some(dir) = nonempty_env("QWEN_RUNTIME_DIR") {
        return Some(PathBuf::from(dir));
    }
    dirs::home_dir().map(|h| h.join(".qwen"))
}

fn is_qwen_session_file(path: &Path) -> bool {
    if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
        return false;
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    (32..=36).contains(&stem.len()) && stem.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

fn read_qwen_session_header(path: &Path) -> Option<(String, String)> {
    use std::io::BufRead;
    let file = File::open(path).ok()?;
    let mut reader = std::io::BufReader::new(file.take(16 * 1024));
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let val: serde_json::Value =
        serde_json::from_str(line.trim_start_matches('\u{feff}').trim()).ok()?;
    let cwd = val.get("cwd")?.as_str()?.trim();
    if cwd.is_empty() {
        return None;
    }
    let header_id = val
        .get("sessionId")
        .or_else(|| val.get("session_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let id = match header_id {
        Some(id) => id.to_string(),
        None => path
            .file_stem()
            .and_then(|s| s.to_str())?
            .trim()
            .to_string(),
    };
    if id.is_empty() {
        return None;
    }
    Some((id, cwd.to_string()))
}

/// Resolves the newest Qwen Code session whose JSONL header strictly matches `cwd`.
/// Qwen stores chats under `<runtime-dir>/projects/<project>/chats/<session-id>.jsonl`.
pub(crate) fn resolve_qwen_exact_session(cwd: &str) -> SessionLookup {
    let Some(root) = qwen_runtime_root() else {
        return SessionLookup::Unavailable;
    };
    resolve_qwen_exact_session_in(&root, cwd)
}

pub(crate) fn resolve_qwen_exact_session_in(qwen_root: &Path, cwd: &str) -> SessionLookup {
    let target_keys = agy_strict_cwd_keys(cwd);
    if target_keys.is_empty() {
        return SessionLookup::NotFound;
    }
    let projects_dir = qwen_root.join("projects");
    if !projects_dir.is_dir() {
        return SessionLookup::NotFound;
    }
    let Ok(project_dirs) = fs::read_dir(&projects_dir) else {
        return SessionLookup::NotFound;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for project in project_dirs.flatten() {
        let chats_dir = project.path().join("chats");
        if !chats_dir.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&chats_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let fp = entry.path();
            if !is_qwen_session_file(&fp) {
                continue;
            }
            let mtime = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            files.push((mtime, fp));
        }
    }
    files.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, fp) in files.into_iter().take(256) {
        if let Some((sid, scwd)) = read_qwen_session_header(&fp) {
            if matches_any_target(&scwd, &target_keys) {
                return SessionLookup::Found(sid);
            }
        }
    }
    SessionLookup::NotFound
}

fn cline_sessions_db_path() -> Option<PathBuf> {
    let db_dir = if let Some(dir) = nonempty_env("CLINE_DB_DATA_DIR") {
        PathBuf::from(dir)
    } else if let Some(dir) = nonempty_env("CLINE_DATA_DIR") {
        PathBuf::from(dir).join("db")
    } else if let Some(dir) = nonempty_env("CLINE_DIR") {
        PathBuf::from(dir).join("data").join("db")
    } else {
        dirs::home_dir()?.join(".cline").join("data").join("db")
    };
    let db = db_dir.join("sessions.db");
    db.is_file().then_some(db)
}

/// Resolves the newest non-subagent Cline session strictly matching `cwd` (or workspace root).
/// Cline has no `--continue`; exact resume launches with `--id <session-id>`.
pub(crate) fn resolve_cline_exact_session(cwd: &str) -> SessionLookup {
    let target_keys = agy_strict_cwd_keys(cwd);
    if target_keys.is_empty() {
        return SessionLookup::NotFound;
    }
    let Some(db_path) = cline_sessions_db_path() else {
        return SessionLookup::NotFound;
    };
    let output = platform::background_command("sqlite3")
        .arg("-readonly")
        .arg("-separator")
        .arg("\t")
        .arg(&db_path)
        .arg("SELECT session_id, cwd, workspace_root FROM sessions WHERE is_subagent = 0 ORDER BY started_at DESC LIMIT 500;")
        .output();
    let Ok(out) = output else {
        return SessionLookup::Unavailable;
    };
    if !out.status.success() {
        return SessionLookup::Unavailable;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    match parse_cline_session_rows(&stdout, &target_keys) {
        Some(sid) => SessionLookup::Found(sid),
        None => SessionLookup::NotFound,
    }
}

pub(crate) fn parse_cline_session_rows(stdout: &str, target_keys: &[String]) -> Option<String> {
    for line in stdout.lines() {
        let mut cols = line.split('\t');
        let Some(id) = cols.next().map(str::trim) else {
            continue;
        };
        let Some(cwd) = cols.next().map(str::trim) else {
            continue;
        };
        let Some(workspace_root) = cols.next().map(str::trim) else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        if !cwd.is_empty() {
            if matches_any_target(cwd, target_keys) {
                return Some(id.to_string());
            }
            continue;
        }
        if !workspace_root.is_empty() && matches_any_target(workspace_root, target_keys) {
            return Some(id.to_string());
        }
    }
    None
}

fn copilot_home() -> Option<PathBuf> {
    nonempty_env("COPILOT_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".copilot")))
}

fn parse_copilot_workspace_cwd(yaml: &str) -> Option<String> {
    for line in yaml.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("cwd:") else {
            continue;
        };
        let value = rest.trim();
        // YAML scalar: strip matching single/double quotes (and unescape double-quoted values).
        let cwd = if let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
            let mut out = String::new();
            let mut chars = inner.chars();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    match chars.next() {
                        Some('\\') => out.push('\\'),
                        Some('"') => out.push('"'),
                        Some('n') => out.push('\n'),
                        Some('t') => out.push('\t'),
                        Some(other) => out.push(other),
                        None => out.push('\\'),
                    }
                } else {
                    out.push(c);
                }
            }
            out
        } else if let Some(inner) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
            inner.replace("''", "'")
        } else {
            value.to_string()
        };
        if !cwd.trim().is_empty() {
            return Some(cwd.trim().to_string());
        }
    }
    None
}

/// Resolves the newest GitHub Copilot CLI session whose `session-state/<id>/workspace.yaml`
/// declares the exact normalized `cwd` and whose `events.jsonl` exists (non-scaffold).
/// `--continue` falls back to the globally most recent session, so Breso uses exact `--resume=<id>`.
pub(crate) fn resolve_copilot_exact_session(cwd: &str) -> SessionLookup {
    let Some(home) = copilot_home() else {
        return SessionLookup::Unavailable;
    };
    resolve_copilot_exact_session_in(&home.join("session-state"), cwd)
}

pub(crate) fn resolve_copilot_exact_session_in(state_dir: &Path, cwd: &str) -> SessionLookup {
    let target_keys = agy_strict_cwd_keys(cwd);
    if target_keys.is_empty() {
        return SessionLookup::NotFound;
    }
    if !state_dir.is_dir() {
        return SessionLookup::NotFound;
    }
    let Ok(entries) = fs::read_dir(state_dir) else {
        return SessionLookup::NotFound;
    };
    let mut best: Option<(std::time::SystemTime, String)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(sid) = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let events_path = path.join("events.jsonl");
        let Ok(events_meta) = fs::metadata(&events_path) else {
            continue;
        };
        if !events_meta.is_file() || events_meta.len() == 0 {
            continue;
        }
        let Some(workspace) = read_capped_string(&path.join("workspace.yaml"), 64 * 1024) else {
            continue;
        };
        let Some(session_cwd) = parse_copilot_workspace_cwd(&workspace) else {
            continue;
        };
        if !matches_any_target(&session_cwd, &target_keys) {
            continue;
        }
        let mtime = events_meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(t, _)| mtime > *t) {
            best = Some((mtime, sid.to_string()));
        }
    }
    match best {
        Some((_, sid)) => SessionLookup::Found(sid),
        None => SessionLookup::NotFound,
    }
}

fn normalize_candidate_entry(raw: &str) -> String {
    let case_insensitive = cfg!(windows);
    let trimmed = raw.trim();
    if let Some(uri_path) = platform::normalize_file_uri_path(trimmed, false) {
        return platform::normalize_path_key(&uri_path, case_insensitive);
    }
    let decoded = percent_encoding::percent_decode_str(trimmed).decode_utf8_lossy();
    platform::normalize_path_key(&decoded, case_insensitive)
}

fn matches_any_target(candidate: &str, targets: &[String]) -> bool {
    let norm = normalize_candidate_entry(candidate);
    if norm.is_empty() {
        return false;
    }
    targets
        .iter()
        .any(|t| t == &norm || normalize_candidate_entry(t) == norm)
}

fn create_session_runtime_dir(session_id: &str, run_id: u64) -> Result<PathBuf, String> {
    let dir = platform::runtime_dir().join(format!(
        "breso-run-{}-{}-{}",
        std::process::id(),
        session_id,
        run_id
    ));
    platform::ensure_private_dir(&dir)?;
    Ok(dir)
}

/// Unified cross-platform PTY command builder supporting:
/// - macOS/Linux: `zsh` (private ZDOTDIR), `fish`, `bash`/`sh`
/// - Windows: `pwsh.exe` (PowerShell 7), `powershell.exe` (5.1 with UTF-8 BOM), `cmd.exe`, and `wsl.exe` (WSL2)
pub fn prepare_shell_launch(p: &ShellLaunchParams<'_>) -> Result<PreparedShellLaunch, String> {
    if p.target.is_ssh() {
        return build_ssh_launch(p);
    }

    let kind = ShellKind::from_spec(p.shell);
    let run_dir = create_session_runtime_dir(p.session_id, p.run_id)?;
    let is_wsl = matches!(kind, ShellKind::Wsl(_));

    let hook_plan = if p.initial_command.is_some_and(|c| !c.trim().is_empty())
        || p.agent.command.trim().is_empty()
    {
        SessionHookPlan {
            extra_args: Vec::new(),
            working_wired: false,
            done_wired: false,
        }
    } else {
        write_session_hook_plan(
            &run_dir,
            p.session_id,
            p.run_id,
            p.agent,
            p.hook_endpoint,
            is_wsl,
        )
    };

    // Route Direct, SyncSystem, and Custom all through the per-session local router when bound,
    // enabling true zero-restart hot-switching between Direct <-> Custom <-> SyncSystem!
    let router_wired =
        !matches!(p.proxy_mode, ProxyMode::InheritShell) && p.local_proxy_port.is_some();

    let mut cmd = match &kind {
        ShellKind::Zsh => build_zsh_command(p, &run_dir, &hook_plan.extra_args, router_wired)?,
        ShellKind::Fish => build_fish_command(p, &hook_plan.extra_args, router_wired),
        ShellKind::PowerShell => {
            build_powershell_command(p, &run_dir, &hook_plan.extra_args, router_wired)?
        }
        ShellKind::Cmd => build_cmd_command(p, &run_dir, &hook_plan.extra_args, router_wired)?,
        ShellKind::Wsl(distro) => {
            build_wsl_command(p, distro.as_deref(), &hook_plan.extra_args, router_wired)
        }
        ShellKind::PosixOther => build_posix_command(p, &hook_plan.extra_args, router_wired),
    };

    // Base terminal environment & parent IDE/agent env scrubbing
    if !is_wsl {
        cmd.cwd(p.cwd);
    }
    if cfg!(unix) {
        cmd.env("PWD", p.cwd);
        cmd.env_remove("OLDPWD");
    }
    for leaked_key in [
        "ANTIGRAVITY_AGENT",
        "ANTIGRAVITY_TRAJECTORY_ID",
        "ANTIGRAVITY_CONVERSATION_ID",
        "ANTIGRAVITY_PROJECT_ID",
        "ANTIGRAVITY_SOURCE_METADATA",
        "ANTIGRAVITY_AGENTAPI_EXE",
        "ANTIGRAVITY_APP_DATA_DIR",
        "ANTIGRAVITY_CSRF_TOKEN",
        "ANTIGRAVITY_LS_ADDRESS",
        "ANTIGRAVITY_LS_VERSION",
        "CLAUDECODE",
        "CLAUDE_CODE_ENTRYPOINT",
        "CODEX_THREAD_ID",
        "OPENCODE_SESSION_ID",
        "GEMINI_SESSION_ID",
    ] {
        cmd.env_remove(leaked_key);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("TERM_PROGRAM", "Breso");
    cmd.env("BRESO_SESSION_ID", p.session_id);
    if let Ok(exe) = std::env::current_exe() {
        cmd.env("BRESO_BIN", exe);
    }
    if cfg!(unix) {
        if std::env::var("LANG").is_err() {
            cmd.env("LANG", "en_US.UTF-8");
        }
        cmd.env("LC_CTYPE", "UTF-8");
    }
    if let Some((_, tok)) = p.hook_endpoint {
        cmd.env(HOOK_TOKEN_ENV, tok);
    }

    Ok(PreparedShellLaunch {
        cmd,
        runtime_dir: Some(run_dir),
        hooks_wired_working: hook_plan.working_wired,
        hooks_wired_done: hook_plan.done_wired,
        router_wired,
    })
}

fn build_zsh_command(
    p: &ShellLaunchParams<'_>,
    dir: &Path,
    hook_extra_args: &[String],
    router_wired: bool,
) -> Result<CommandBuilder, String> {
    let zshenv = r#"
_breso_home="${BRESO_ORIG_ZDOTDIR:-$HOME}"
[ -f "$_breso_home/.zshenv" ] && source "$_breso_home/.zshenv"
"#;
    let zprofile = r#"
_breso_home="${BRESO_ORIG_ZDOTDIR:-$HOME}"
[ -f "$_breso_home/.zprofile" ] && source "$_breso_home/.zprofile"
"#;

    let mut zshrc = String::from(
        r#"
_breso_home="${BRESO_ORIG_ZDOTDIR:-$HOME}"
if [ -n "${BRESO_ORIG_ZDOTDIR:-}" ]; then
  export ZDOTDIR="$BRESO_ORIG_ZDOTDIR"
else
  unset ZDOTDIR
fi
[ -f "$_breso_home/.zshrc" ] && source "$_breso_home/.zshrc"
"#,
    );

    if router_wired {
        if let Some(port) = p.local_proxy_port {
            let local_url = format!("http://127.0.0.1:{port}");
            let no_proxy = p.no_proxy_rules.join(",");
            zshrc.push_str(&format!(
                "export HTTP_PROXY={u} HTTPS_PROXY={u} ALL_PROXY={u} http_proxy={u} https_proxy={u} all_proxy={u}\n",
                u = shell_quote(&local_url)
            ));
            zshrc.push_str(&format!(
                "export NO_PROXY={np} no_proxy={np}\n",
                np = shell_quote(&no_proxy)
            ));
        }
    } else if matches!(p.proxy_mode, ProxyMode::Direct) {
        zshrc.push_str("unset HTTP_PROXY HTTPS_PROXY ALL_PROXY http_proxy https_proxy all_proxy\n");
    }

    if let Some(ca) = p.ca_cert_path {
        let trimmed = ca.trim();
        if !trimmed.is_empty() {
            let q = shell_quote(trimmed);
            zshrc.push_str(&format!(
                "export NODE_EXTRA_CA_CERTS={q} SSL_CERT_FILE={q} REQUESTS_CA_BUNDLE={q}\n"
            ));
        }
    }

    for (k, v) in &p.agent.custom_env {
        if is_valid_env_key(k) {
            zshrc.push_str(&format!("export {k}={}\n", shell_quote(v)));
        }
    }

    zshrc.push_str(
        r#"
_breso_report_cwd() {
  printf '\e]7;file://%s%s\a' "${HOST:-localhost}" "$PWD"
}
autoload -Uz add-zsh-hook 2>/dev/null
add-zsh-hook chpwd _breso_report_cwd 2>/dev/null
add-zsh-hook precmd _breso_report_cwd 2>/dev/null
"#,
    );

    if !p.cwd.trim().is_empty() {
        zshrc.push_str(&format!(
            "builtin cd -- {} 2>/dev/null || true\n",
            shell_quote(p.cwd)
        ));
    }

    if let Some(raw_cmd) = p.initial_command.filter(|c| !c.trim().is_empty()) {
        zshrc.push_str(&format!("{}\n", raw_cmd.trim()));
    } else if !p.agent.command.trim().is_empty() {
        let cmd_raw = p.agent.command.trim();
        let is_simple_cmd = cmd_raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
        let base_invocation = if matches!(p.proxy_mode, ProxyMode::InheritShell) && is_simple_cmd {
            cmd_raw.to_string()
        } else if is_simple_cmd {
            format!("command {}", shell_quote(cmd_raw))
        } else {
            shell_quote(cmd_raw)
        };

        let build_cmd = |extra_args: &[String]| {
            let mut s = base_invocation.clone();
            for arg in hook_extra_args {
                s.push(' ');
                s.push_str(&shell_quote(arg));
            }
            for arg in extra_args {
                s.push(' ');
                s.push_str(&shell_quote(arg));
            }
            s
        };

        if let Some(resume_args) = p.override_args.filter(|a| !a.is_empty()) {
            let mut merged_resume = p.agent.args.clone();
            merged_resume.extend_from_slice(resume_args);
            let resume_cmd = build_cmd(&merged_resume);
            let fresh_cmd = build_cmd(&p.agent.args);
            zshrc.push_str(&format!(
                "_breso_t0=$SECONDS\n{resume_cmd}\n_breso_rc=$?\nif [ $_breso_rc -ne 0 ] && [ $_breso_rc -ne 130 ] && [ $_breso_rc -ne 143 ] && [ $((SECONDS - _breso_t0)) -lt 25 ]; then\n  {fresh_cmd}\nfi\n"
            ));
        } else {
            let fresh_cmd = build_cmd(&p.agent.args);
            zshrc.push_str(&format!("{fresh_cmd}\n"));
        }
    }

    platform::write_private_file(&dir.join(".zshenv"), zshenv.as_bytes())?;
    platform::write_private_file(&dir.join(".zprofile"), zprofile.as_bytes())?;
    platform::write_private_file(&dir.join(".zshrc"), zshrc.as_bytes())?;

    let mut cmd = CommandBuilder::new(p.shell);
    let orig_zdotdir = std::env::var("ZDOTDIR")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| {
            dirs::home_dir()
                .map(|h| h.to_string_lossy().to_string())
                .unwrap_or_default()
        });
    cmd.env("BRESO_ORIG_ZDOTDIR", orig_zdotdir);
    cmd.env("ZDOTDIR", dir.to_string_lossy().to_string());
    cmd.arg("-i");
    cmd.arg("-l");
    Ok(cmd)
}

fn build_fish_command(
    p: &ShellLaunchParams<'_>,
    hook_extra_args: &[String],
    router_wired: bool,
) -> CommandBuilder {
    let mut cmd = CommandBuilder::new(p.shell);
    apply_env_directly(
        &mut cmd,
        p.proxy_mode,
        p.local_proxy_port,
        p.no_proxy_rules,
        p.ca_cert_path,
        p.agent,
        router_wired,
    );
    let mut script = String::new();
    if !p.cwd.trim().is_empty() {
        script.push_str(&format!("cd -- {}; ", shell_quote(p.cwd)));
    }
    if let Some(raw_cmd) = p.initial_command.filter(|c| !c.trim().is_empty()) {
        script.push_str(&format!("{}; ", raw_cmd.trim()));
    } else if !p.agent.command.trim().is_empty() {
        let build_cmd = |extra: &[String]| {
            let mut s = shell_quote(p.agent.command.trim());
            for a in hook_extra_args {
                s.push(' ');
                s.push_str(&shell_quote(a));
            }
            for a in extra {
                s.push(' ');
                s.push_str(&shell_quote(a));
            }
            s
        };
        if let Some(resume_args) = p.override_args.filter(|a| !a.is_empty()) {
            let mut merged = p.agent.args.clone();
            merged.extend_from_slice(resume_args);
            let resume = build_cmd(&merged);
            let fresh = build_cmd(&p.agent.args);
            script.push_str(&format!(
                "set _t0 (date +%s); {resume}; set _rc $status; if test $_rc -ne 0 -a $_rc -ne 130 -a $_rc -ne 143 -a (math (date +%s) - $_t0) -lt 25; {fresh}; end; "
            ));
        } else {
            script.push_str(&format!("{}; ", build_cmd(&p.agent.args)));
        }
    }
    if !script.is_empty() {
        cmd.arg("-l");
        cmd.arg("-C");
        cmd.arg(script);
    } else {
        cmd.arg("-i");
        cmd.arg("-l");
    }
    cmd
}

fn build_posix_command(
    p: &ShellLaunchParams<'_>,
    hook_extra_args: &[String],
    router_wired: bool,
) -> CommandBuilder {
    let mut cmd = CommandBuilder::new(p.shell);
    apply_env_directly(
        &mut cmd,
        p.proxy_mode,
        p.local_proxy_port,
        p.no_proxy_rules,
        p.ca_cert_path,
        p.agent,
        router_wired,
    );
    if let Some(snippet) = build_non_zsh_launch_snippet(
        p.shell,
        p.agent,
        hook_extra_args,
        p.override_args,
        p.initial_command,
    ) {
        cmd.arg("-l");
        cmd.arg("-c");
        cmd.arg(snippet);
    } else {
        cmd.arg("-i");
        cmd.arg("-l");
    }
    cmd
}

/// Generates a UTF-8 BOM PowerShell bootstrap script compatible with both PowerShell 7 (`pwsh.exe`)
/// and Windows PowerShell 5.1 (`powershell.exe`).
pub fn build_powershell_bootstrap_script(
    p: &ShellLaunchParams<'_>,
    hook_extra_args: &[String],
    router_wired: bool,
) -> String {
    let mut ps = String::from(
        "$OutputEncoding = [System.Text.UTF8Encoding]::new($false)\r\n\
         try { [Console]::InputEncoding = [System.Text.UTF8Encoding]::new($false); [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false) } catch {}\r\n\
         $env:BRESO_ORIG_PROMPT = if (Test-Path Function:\\prompt) { (Get-Item Function:\\prompt).Definition } else { '' }\r\n\
         function global:prompt {\r\n\
           $p = ($PWD.ProviderPath -replace '\\\\', '/')\r\n\
           [Console]::Write(\"$([char]27)]7;file:///$p$([char]7)\")\r\n\
           \"PS $($executionContext.SessionState.Path.CurrentLocation)$('>' * ($nestedPromptLevel + 1)) \"\r\n\
         }\r\n",
    );

    if router_wired {
        if let Some(port) = p.local_proxy_port {
            let local_url = format!("http://127.0.0.1:{port}");
            let no_proxy = p.no_proxy_rules.join(",");
            let u = ps_quote(&local_url);
            let np = ps_quote(&no_proxy);
            for key in [
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "http_proxy",
                "https_proxy",
                "all_proxy",
            ] {
                ps.push_str(&format!("$env:{key} = {u}\r\n"));
            }
            ps.push_str(&format!("$env:NO_PROXY = {np}\r\n$env:no_proxy = {np}\r\n"));
        }
    } else if matches!(p.proxy_mode, ProxyMode::Direct) {
        for key in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            ps.push_str(&format!(
                "Remove-Item Env:{key} -ErrorAction SilentlyContinue\r\n"
            ));
        }
    }

    if let Some(ca) = p.ca_cert_path {
        let trimmed = ca.trim();
        if !trimmed.is_empty() {
            let q = ps_quote(trimmed);
            ps.push_str(&format!(
                "$env:NODE_EXTRA_CA_CERTS = {q}\r\n$env:SSL_CERT_FILE = {q}\r\n$env:REQUESTS_CA_BUNDLE = {q}\r\n"
            ));
        }
    }

    for (k, v) in &p.agent.custom_env {
        if is_valid_env_key(k) {
            ps.push_str(&format!("$env:{k} = {}\r\n", ps_quote(v)));
        }
    }

    if !p.cwd.trim().is_empty() {
        ps.push_str(&format!(
            "Set-Location -LiteralPath {} -ErrorAction SilentlyContinue\r\n",
            ps_quote(p.cwd)
        ));
    }

    if let Some(raw_cmd) = p.initial_command.filter(|c| !c.trim().is_empty()) {
        ps.push_str(&format!("{}\r\n", raw_cmd.trim()));
    } else if !p.agent.command.trim().is_empty() {
        let cmd_q = ps_quote(p.agent.command.trim());
        let build_call = |extra: &[String]| {
            let mut s = format!("& {cmd_q}");
            for a in hook_extra_args {
                s.push(' ');
                s.push_str(&ps_quote(a));
            }
            for a in extra {
                s.push(' ');
                s.push_str(&ps_quote(a));
            }
            s
        };

        if let Some(resume_args) = p.override_args.filter(|a| !a.is_empty()) {
            let mut merged = p.agent.args.clone();
            merged.extend_from_slice(resume_args);
            let resume_call = build_call(&merged);
            let fresh_call = build_call(&p.agent.args);
            ps.push_str(&format!(
                "$_bresoT0 = Get-Date\r\n{resume_call}\r\n$_bresoRc = $LASTEXITCODE\r\nif ($_bresoRc -ne 0 -and ((Get-Date) - $_bresoT0).TotalSeconds -lt 25) {{\r\n  {fresh_call}\r\n}}\r\n"
            ));
        } else {
            ps.push_str(&format!("{}\r\n", build_call(&p.agent.args)));
        }
    }

    ps
}

fn build_powershell_command(
    p: &ShellLaunchParams<'_>,
    dir: &Path,
    hook_extra_args: &[String],
    router_wired: bool,
) -> Result<CommandBuilder, String> {
    let script = build_powershell_bootstrap_script(p, hook_extra_args, router_wired);
    // Prefix UTF-8 BOM (EF BB BF) so Windows PowerShell 5.1 never misinterprets CJK paths as ANSI
    let mut bytes = Vec::with_capacity(3 + script.len());
    bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    bytes.extend_from_slice(script.as_bytes());
    let script_path = dir.join("bootstrap.ps1");
    platform::write_private_file(&script_path, &bytes)?;

    let mut cmd = CommandBuilder::new(p.shell);
    cmd.arg("-NoLogo");
    cmd.arg("-NoExit");
    cmd.arg("-ExecutionPolicy");
    cmd.arg("Bypass");
    cmd.arg("-File");
    cmd.arg(platform::strip_verbatim_prefix(
        &script_path.to_string_lossy(),
    ));
    Ok(cmd)
}

/// Escape a value placed inside `set "KEY=VALUE"` in a Windows `cmd.exe` bootstrap script.
/// Strips line breaks / double quotes (which can break out of quotes) and doubles `%` so
/// environment variables are not unexpectedly expanded.
fn cmd_escape_set_value(value: &str) -> String {
    value.replace(['\r', '\n', '"'], "").replace('%', "%%")
}

pub fn build_cmd_bootstrap_script(
    p: &ShellLaunchParams<'_>,
    hook_extra_args: &[String],
    router_wired: bool,
) -> String {
    let mut bat = String::from("@echo off\r\nchcp 65001 >nul\r\n");
    if router_wired {
        if let Some(port) = p.local_proxy_port {
            let local_url = format!("http://127.0.0.1:{port}");
            let no_proxy = cmd_escape_set_value(&p.no_proxy_rules.join(","));
            for key in [
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "http_proxy",
                "https_proxy",
                "all_proxy",
            ] {
                bat.push_str(&format!("set \"{key}={local_url}\"\r\n"));
            }
            bat.push_str(&format!(
                "set \"NO_PROXY={no_proxy}\"\r\nset \"no_proxy={no_proxy}\"\r\n"
            ));
        }
    } else if matches!(p.proxy_mode, ProxyMode::Direct) {
        for key in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            bat.push_str(&format!("set \"{key}=\"\r\n"));
        }
    }
    if let Some(ca) = p.ca_cert_path {
        let trimmed = cmd_escape_set_value(ca.trim());
        if !trimmed.is_empty() {
            bat.push_str(&format!(
                "set \"NODE_EXTRA_CA_CERTS={trimmed}\"\r\nset \"SSL_CERT_FILE={trimmed}\"\r\nset \"REQUESTS_CA_BUNDLE={trimmed}\"\r\n"
            ));
        }
    }
    for (k, v) in &p.agent.custom_env {
        if is_valid_env_key(k) {
            let safe_v = cmd_escape_set_value(v);
            bat.push_str(&format!("set \"{k}={safe_v}\"\r\n"));
        }
    }
    if !p.cwd.trim().is_empty() {
        bat.push_str(&format!("cd /d \"{}\"\r\n", p.cwd.replace('"', "\"\"")));
    }
    if let Some(raw_cmd) = p.initial_command.filter(|c| !c.trim().is_empty()) {
        bat.push_str(&format!("{}\r\n", raw_cmd.trim()));
    } else if !p.agent.command.trim().is_empty() {
        let mut line = cmd_quote(p.agent.command.trim());
        for a in hook_extra_args {
            line.push(' ');
            line.push_str(&cmd_quote(a));
        }
        let args = if let Some(resume) = p.override_args.filter(|a| !a.is_empty()) {
            let mut merged = p.agent.args.clone();
            merged.extend_from_slice(resume);
            merged
        } else {
            p.agent.args.clone()
        };
        for a in &args {
            line.push(' ');
            line.push_str(&cmd_quote(a));
        }
        bat.push_str(&format!("{line}\r\n"));
    }
    bat
}

fn build_cmd_command(
    p: &ShellLaunchParams<'_>,
    dir: &Path,
    hook_extra_args: &[String],
    router_wired: bool,
) -> Result<CommandBuilder, String> {
    let script = build_cmd_bootstrap_script(p, hook_extra_args, router_wired);
    let script_path = dir.join("bootstrap.cmd");
    platform::write_private_file(&script_path, script.as_bytes())?;

    let mut cmd = CommandBuilder::new(p.shell);
    cmd.arg("/K");
    cmd.arg(platform::strip_verbatim_prefix(
        &script_path.to_string_lossy(),
    ));
    Ok(cmd)
}

/// Build a WSL2 launch command (`wsl.exe [-d <distro>] --cd <wsl_path> -e sh -lc <script>`).
pub fn build_wsl_launch_args(
    p: &ShellLaunchParams<'_>,
    distro: Option<&str>,
    hook_extra_args: &[String],
    router_wired: bool,
) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(d) = distro.filter(|s| !s.trim().is_empty()) {
        args.push("-d".to_string());
        args.push(d.trim().to_string());
    }
    if !p.cwd.trim().is_empty() {
        args.push("--cd".to_string());
        args.push(platform::windows_path_to_wsl(p.cwd));
    }

    let mut env_prefix = String::new();
    if router_wired {
        if let Some(port) = p.local_proxy_port {
            let local_url = format!("http://127.0.0.1:{port}");
            let no_proxy = p.no_proxy_rules.join(",");
            env_prefix.push_str(&format!(
                "export HTTP_PROXY={u} HTTPS_PROXY={u} ALL_PROXY={u} http_proxy={u} https_proxy={u} all_proxy={u} NO_PROXY={np} no_proxy={np}; ",
                u = shell_quote(&local_url),
                np = shell_quote(&no_proxy)
            ));
        }
    } else if matches!(p.proxy_mode, ProxyMode::Direct) {
        env_prefix
            .push_str("unset HTTP_PROXY HTTPS_PROXY ALL_PROXY http_proxy https_proxy all_proxy; ");
    }
    for (k, v) in &p.agent.custom_env {
        if is_valid_env_key(k) {
            env_prefix.push_str(&format!("export {k}={}; ", shell_quote(v)));
        }
    }

    if let Some(snippet) = build_non_zsh_launch_snippet(
        "${SHELL:-/bin/bash}",
        p.agent,
        hook_extra_args,
        p.override_args,
        p.initial_command,
    ) {
        args.push("-e".to_string());
        args.push("sh".to_string());
        args.push("-lc".to_string());
        args.push(format!("{env_prefix}{snippet}"));
    } else if !env_prefix.is_empty() {
        args.push("-e".to_string());
        args.push("sh".to_string());
        args.push("-lc".to_string());
        args.push(format!("{env_prefix}exec ${{SHELL:-/bin/bash}} -il"));
    }

    args
}

fn build_wsl_command(
    p: &ShellLaunchParams<'_>,
    distro: Option<&str>,
    hook_extra_args: &[String],
    router_wired: bool,
) -> CommandBuilder {
    let mut cmd = CommandBuilder::new("wsl.exe");
    for arg in build_wsl_launch_args(p, distro, hook_extra_args, router_wired) {
        cmd.arg(arg);
    }
    cmd
}

pub fn build_non_zsh_launch_snippet(
    shell: &str,
    agent: &AgentPreset,
    hook_extra_args: &[String],
    override_args: Option<&[String]>,
    initial_command: Option<&str>,
) -> Option<String> {
    let shell_expr = if shell.starts_with("${") {
        shell.to_string()
    } else {
        shell_quote(shell)
    };
    if let Some(raw_cmd) = initial_command.filter(|c| !c.trim().is_empty()) {
        return Some(format!("{}; exec {shell_expr} -l", raw_cmd.trim()));
    }
    let cmd_raw = agent.command.trim();
    if cmd_raw.is_empty() {
        return None;
    }
    let build_cmd = |extra: &[String]| {
        let mut s = shell_quote(cmd_raw);
        for a in hook_extra_args {
            s.push(' ');
            s.push_str(&shell_quote(a));
        }
        for a in extra {
            s.push(' ');
            s.push_str(&shell_quote(a));
        }
        s
    };
    let fresh = build_cmd(&agent.args);
    if let Some(resume_args) = override_args.filter(|a| !a.is_empty()) {
        let mut merged_resume = agent.args.clone();
        merged_resume.extend_from_slice(resume_args);
        let resume = build_cmd(&merged_resume);
        Some(format!(
            "_breso_t0=$(date +%s); {resume}; _breso_rc=$?; if [ $_breso_rc -ne 0 ] && [ $_breso_rc -ne 130 ] && [ $_breso_rc -ne 143 ] && [ $(($(date +%s) - _breso_t0)) -lt 25 ]; then {fresh}; fi; exec {shell_expr} -l"
        ))
    } else {
        Some(format!("{fresh}; exec {shell_expr} -l"))
    }
}

pub fn apply_env_directly(
    cmd: &mut CommandBuilder,
    proxy_mode: &ProxyMode,
    local_proxy_port: Option<u16>,
    no_proxy_rules: &[String],
    ca_cert_path: Option<&str>,
    agent: &AgentPreset,
    router_wired: bool,
) {
    if router_wired {
        if let Some(port) = local_proxy_port {
            let u = format!("http://127.0.0.1:{port}");
            let np = no_proxy_rules.join(",");
            for k in [
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "http_proxy",
                "https_proxy",
                "all_proxy",
            ] {
                cmd.env(k, &u);
            }
            cmd.env("NO_PROXY", &np);
            cmd.env("no_proxy", &np);
        }
    } else if matches!(proxy_mode, ProxyMode::Direct) {
        for k in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            cmd.env_remove(k);
        }
    }
    if let Some(ca) = ca_cert_path {
        if !ca.trim().is_empty() {
            cmd.env("NODE_EXTRA_CA_CERTS", ca.trim());
            cmd.env("SSL_CERT_FILE", ca.trim());
            cmd.env("REQUESTS_CA_BUNDLE", ca.trim());
        }
    }
    for (k, v) in &agent.custom_env {
        if is_valid_env_key(k) {
            cmd.env(k, v);
        }
    }
}

/// Build a zero-server SSH PTY command using the system OpenSSH binary:
/// - Reuses `~/.ssh/config`, `ssh-agent`, `ProxyJump`, and Unix `ControlMaster` multiplexing.
/// - Forwards Breso's local ProxyRouter (`-R`) when `forward_proxy` is enabled so topbar proxy
///   hot-switching works live inside remote agents without reconnecting SSH.
/// - Forwards Breso's local HookServer (`-R`) for remote Claude Code / Codex status hooks
///   (gracefully degrades if the bastion forbids `AllowTcpForwarding`, via `ExitOnForwardFailure=no`).
/// - Optionally wraps the remote agent inside a per-task `tmux` session (`breso_<id>`) when
///   `tmux` is installed on the host so lid-close / Wi-Fi drops never kill the remote agent.
fn build_ssh_launch(p: &ShellLaunchParams<'_>) -> Result<PreparedShellLaunch, String> {
    let WorkspaceTarget::Ssh {
        host,
        remote_path,
        use_tmux,
        forward_proxy,
        ..
    } = p.target
    else {
        return Err("build_ssh_launch called for non-SSH target".to_string());
    };

    let mut cmd = CommandBuilder::new("ssh");
    cmd.arg("-tt");
    cmd.arg("-o");
    cmd.arg("ExitOnForwardFailure=no");
    for arg in remote_ssh::build_ssh_base_args(p.target, false, true) {
        cmd.arg(arg);
    }
    remote_ssh::apply_ssh_askpass_env_pty(&mut cmd, p.target);

    let router_wired = *forward_proxy
        && !matches!(p.proxy_mode, ProxyMode::InheritShell)
        && p.local_proxy_port.is_some();

    let remote_proxy_port = if router_wired {
        let lp = p.local_proxy_port.unwrap();
        let rp = remote_ssh::derive_remote_forward_port(p.session_id, 0x5052_4f58);
        cmd.arg("-R");
        cmd.arg(format!("127.0.0.1:{rp}:127.0.0.1:{lp}"));
        Some(rp)
    } else {
        None
    };

    let hook_kind = effective_hook_kind(p.agent);
    let wants_remote_hook = p.initial_command.is_none()
        && !p.agent.command.trim().is_empty()
        && matches!(
            hook_kind,
            AgentHookKind::ClaudeSettings | AgentHookKind::CodexNotify
        );
    let remote_hook = if wants_remote_hook {
        p.hook_endpoint.map(|(local_hook_port, token)| {
            let rp = remote_ssh::derive_remote_forward_port(p.session_id, 0x484f_4f4b);
            cmd.arg("-R");
            cmd.arg(format!("127.0.0.1:{rp}:127.0.0.1:{local_hook_port}"));
            (rp, token)
        })
    } else {
        None
    };

    let remote_script =
        build_ssh_remote_script(p, remote_path, *use_tmux, remote_proxy_port, remote_hook);
    cmd.arg(host);
    cmd.arg(remote_script);

    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("TERM_PROGRAM", "Breso");
    cmd.env("BRESO_SESSION_ID", p.session_id);
    if let Ok(exe) = std::env::current_exe() {
        cmd.env("BRESO_BIN", exe);
    }

    // Keep hook flags conservative on SSH: if `-R` succeeds, remote curl hooks still drive
    // deterministic `Running`/`Attention` transitions via `handle_hook_status`; if a bastion
    // disables TCP forwarding, Layer-3 activity tracking still cleanly decays Running -> Attention/Idle.
    Ok(PreparedShellLaunch {
        cmd,
        runtime_dir: None,
        hooks_wired_working: false,
        hooks_wired_done: false,
        router_wired,
    })
}

pub(crate) fn build_ssh_remote_script(
    p: &ShellLaunchParams<'_>,
    remote_path: &str,
    use_tmux: bool,
    remote_proxy_port: Option<u16>,
    remote_hook: Option<(u16, &str)>,
) -> String {
    let mut env_exports = String::new();
    if let Some(rp) = remote_proxy_port {
        let url = format!("http://127.0.0.1:{rp}");
        let q = remote_ssh::posix_single_quote(&url);
        let no_proxy = remote_ssh::posix_single_quote(&p.no_proxy_rules.join(","));
        env_exports.push_str(&format!(
            "export HTTP_PROXY={q} HTTPS_PROXY={q} ALL_PROXY={q} \
             http_proxy={q} https_proxy={q} all_proxy={q} \
             NO_PROXY={no_proxy} no_proxy={no_proxy}; "
        ));
    } else if matches!(p.proxy_mode, ProxyMode::Direct) {
        env_exports
            .push_str("unset HTTP_PROXY HTTPS_PROXY ALL_PROXY http_proxy https_proxy all_proxy; ");
    }

    for (k, v) in &p.agent.custom_env {
        if is_valid_env_key(k) {
            env_exports.push_str(&format!(
                "export {k}={}; ",
                remote_ssh::posix_single_quote(v)
            ));
        }
    }

    let mut hook_setup = String::new();
    let mut hook_extra_cli = String::new();
    if let Some((rport, token)) = remote_hook {
        let qtok = remote_ssh::posix_single_quote(token);
        env_exports.push_str(&format!("export {HOOK_TOKEN_ENV}={qtok}; "));
        match effective_hook_kind(p.agent) {
            AgentHookKind::ClaudeSettings => {
                let make_curl = |state: &str| {
                    format!(
                        "curl -sf -m 1 -X POST -H \"X-Breso-Token: ${HOOK_TOKEN_ENV}\" \
                         \"http://127.0.0.1:{rport}/hook?sid={}&run={}&state={state}\" >/dev/null 2>&1 || true",
                        p.session_id, p.run_id
                    )
                };
                let settings_json = serde_json::json!({
                    "hooks": {
                        "UserPromptSubmit": [{ "hooks": [{ "type": "command", "command": make_curl("working") }] }],
                        "PreToolUse": [{ "matcher": ".*", "hooks": [{ "type": "command", "command": make_curl("working") }] }],
                        "Notification": [{ "matcher": ".*", "hooks": [{ "type": "command", "command": make_curl("attention") }] }],
                        "Stop": [{ "hooks": [{ "type": "command", "command": make_curl("done") }] }]
                    }
                });
                let json_q = remote_ssh::posix_single_quote(&settings_json.to_string());
                hook_setup.push_str(&format!(
                    "_bh=\"$(mktemp /tmp/breso-h-XXXXXX.json 2>/dev/null)\"; \
                     if [ -n \"$_bh\" ]; then chmod 600 \"$_bh\" 2>/dev/null; \
                     trap '[ -n \"${{_bh:-}}\" ] && rm -f \"$_bh\" 2>/dev/null' EXIT HUP INT TERM; \
                     printf '%s' {json_q} > \"$_bh\"; fi; "
                ));
                hook_extra_cli = " \"${_bh:+--settings}\" \"${_bh}\"".to_string();
            }
            AgentHookKind::CodexNotify => {
                let url = format!(
                    "http://127.0.0.1:{rport}/hook?sid={}&run={}&state=done",
                    p.session_id, p.run_id
                );
                let notify_expr = format!(
                    "notify=[\"sh\",\"-c\",\"curl -sf -m 1 -X POST -H \\\"X-Breso-Token: ${HOOK_TOKEN_ENV}\\\" \\\"{url}\\\" >/dev/null 2>&1 || true\"]"
                );
                hook_extra_cli = format!(" -c {}", remote_ssh::posix_single_quote(&notify_expr));
            }
            _ => {}
        }
    }

    let cd_expr = format!(
        "cd {} 2>/dev/null || cd \"$HOME\"",
        remote_ssh::posix_cd_arg(remote_path)
    );
    let osc7 = r#"printf '\033]7;file://%s%s\007' "$(hostname 2>/dev/null || echo remote)" "$PWD""#;

    let inner_cmd = if let Some(init) = p.initial_command.filter(|s| !s.trim().is_empty()) {
        format!("{init}; exec \"${{SHELL:-/bin/sh}}\" -l")
    } else if !p.agent.command.trim().is_empty() {
        let mut parts = vec![remote_ssh::posix_single_quote(p.agent.command.trim())];
        let args = if let Some(resume) = p.override_args.filter(|a| !a.is_empty()) {
            let mut merged = p.agent.args.clone();
            merged.extend_from_slice(resume);
            merged
        } else {
            p.agent.args.clone()
        };
        for a in &args {
            parts.push(remote_ssh::posix_single_quote(a));
        }
        let mut cmd_str = parts.join(" ");
        if !hook_extra_cli.is_empty() {
            cmd_str.push_str(&hook_extra_cli);
        }
        let cleanup = if !hook_setup.is_empty() {
            "[ -n \"${_bh:-}\" ] && rm -f \"$_bh\" 2>/dev/null; "
        } else {
            ""
        };
        format!("{cmd_str}; {cleanup}exec \"${{SHELL:-/bin/sh}}\" -l")
    } else {
        "exec \"${SHELL:-/bin/sh}\" -l".to_string()
    };

    let full_body = format!("{cd_expr}; {osc7}; {env_exports}{hook_setup}{inner_cmd}");

    if use_tmux {
        let short_id: String = p
            .session_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(10)
            .collect();
        let tmux_name = format!(
            "breso_{}",
            if short_id.is_empty() {
                "task"
            } else {
                &short_id
            }
        );
        let body_q = remote_ssh::posix_single_quote(&full_body);
        if p.recreate_tmux {
            return format!(
                "if command -v tmux >/dev/null 2>&1; then \
                   tmux kill-session -t {tmux_name} 2>/dev/null || true; \
                   exec tmux new-session -s {tmux_name} -- sh -lc {body_q}; \
                 else \
                   exec sh -lc {body_q}; \
                 fi"
            );
        }
        let tmux_proxy_sync = if let Some(rp) = remote_proxy_port {
            let url = format!("http://127.0.0.1:{rp}");
            let q = remote_ssh::posix_single_quote(&url);
            let no_proxy = remote_ssh::posix_single_quote(&p.no_proxy_rules.join(","));
            format!(
                "tmux set-environment -t {tmux_name} HTTP_PROXY {q} 2>/dev/null; \
                 tmux set-environment -t {tmux_name} HTTPS_PROXY {q} 2>/dev/null; \
                 tmux set-environment -t {tmux_name} ALL_PROXY {q} 2>/dev/null; \
                 tmux set-environment -t {tmux_name} http_proxy {q} 2>/dev/null; \
                 tmux set-environment -t {tmux_name} https_proxy {q} 2>/dev/null; \
                 tmux set-environment -t {tmux_name} all_proxy {q} 2>/dev/null; \
                 tmux set-environment -t {tmux_name} NO_PROXY {no_proxy} 2>/dev/null; \
                 tmux set-environment -t {tmux_name} no_proxy {no_proxy} 2>/dev/null; "
            )
        } else {
            String::new()
        };
        format!(
            "if command -v tmux >/dev/null 2>&1; then \
               if tmux has-session -t {tmux_name} 2>/dev/null; then \
                 {tmux_proxy_sync}exec tmux attach-session -t {tmux_name}; \
               else \
                 exec tmux new-session -s {tmux_name} -- sh -lc {body_q}; \
               fi; \
             else \
               exec sh -lc {body_q}; \
             fi"
        )
    } else {
        let body_q = remote_ssh::posix_single_quote(&full_body);
        format!("exec sh -lc {body_q}")
    }
}

/// Remove stale runtime wrapper dirs left behind by crashed/killed prior Breso instances.
pub fn cleanup_stale_runtime_dirs() {
    let my_pid = std::process::id();
    for root in [platform::runtime_dir(), std::env::temp_dir()] {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            let rest = name_str
                .strip_prefix("breso-run-")
                .or_else(|| name_str.strip_prefix("breso-zdot-"));
            let Some(rest) = rest else {
                continue;
            };
            let Some(pid_str) = rest.split('-').next() else {
                continue;
            };
            let Ok(owner_pid) = pid_str.parse::<u32>() else {
                continue;
            };
            if owner_pid != my_pid && !platform::is_process_alive(owner_pid) {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

pub fn cmd_quote(s: &str) -> String {
    if s.is_empty() || s.contains([' ', '\t', '"', '&', '|', '<', '>', '^', '%', '(', ')']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn is_valid_env_key(k: &str) -> bool {
    !k.is_empty()
        && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !k.chars().next().unwrap().is_ascii_digit()
}

pub fn match_foreground_agent(
    ps_line: &str,
    known_agents: &[AgentPreset],
) -> Option<(String, String)> {
    let tokens: Vec<&str> = ps_line.split_whitespace().collect();
    if tokens.is_empty() {
        return None;
    }
    for tok in tokens.iter().take(4) {
        let raw_base = tok
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(tok)
            .trim_start_matches('-')
            .to_ascii_lowercase();
        let base = raw_base
            .strip_suffix(".exe")
            .or_else(|| raw_base.strip_suffix(".cmd"))
            .or_else(|| raw_base.strip_suffix(".bat"))
            .unwrap_or(&raw_base);
        for agent in known_agents {
            let cmd = agent.command.trim();
            if cmd.is_empty() {
                continue;
            }
            let cmd_raw = cmd
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(cmd)
                .to_ascii_lowercase();
            let cmd_base = cmd_raw
                .strip_suffix(".exe")
                .or_else(|| cmd_raw.strip_suffix(".cmd"))
                .unwrap_or(&cmd_raw);
            if base == cmd_base {
                return Some((agent.id.clone(), agent.name.clone()));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::default_agent_presets;
    use portable_pty::{native_pty_system, PtySize};
    use std::io::Read;

    #[test]
    fn spawns_real_zsh_pty_with_wrapper_and_emits_osc7() {
        if !Path::new("/bin/zsh").exists() {
            return;
        }
        let presets = default_agent_presets();
        let shell_agent = presets.into_iter().find(|a| a.id == "shell").unwrap();
        let prepared = prepare_shell_launch(&ShellLaunchParams {
            shell: "/bin/zsh",
            session_id: "test-real-pty",
            run_id: 1,
            cwd: "/tmp",
            target: &WorkspaceTarget::Local,
            proxy_mode: &ProxyMode::Direct,
            local_proxy_port: Some(19876),
            no_proxy_rules: &["localhost".to_string()],
            ca_cert_path: None,
            agent: &shell_agent,
            override_args: None,
            initial_command: Some("echo BRESO_REAL_PTY_OK; exit"),
            hook_endpoint: None,
            recreate_tmux: false,
        })
        .expect("prepare_shell_launch succeeded");

        assert!(prepared.router_wired);

        let pty = native_pty_system();
        let pair = pty
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("openpty succeeded");

        let mut child = pair
            .slave
            .spawn_command(prepared.cmd)
            .expect("spawn zsh succeeded");
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader().unwrap();
        drop(pair.master);

        let mut output = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            output.extend_from_slice(&buf[..n]);
            if output.len() > 64 * 1024 {
                break;
            }
        }
        let _ = child.wait();
        if let Some(dir) = prepared.runtime_dir {
            let _ = fs::remove_dir_all(&dir);
        }

        let text = String::from_utf8_lossy(&output);
        assert!(
            text.contains("BRESO_REAL_PTY_OK"),
            "Expected real zsh PTY to execute initial command; got: {text:?}"
        );
    }

    #[test]
    fn generates_cross_platform_self_invoked_claude_and_codex_hooks() {
        let dir = std::env::temp_dir().join(format!("breso-hook-test-{}", uuid::Uuid::new_v4()));
        platform::ensure_private_dir(&dir).unwrap();
        let presets = default_agent_presets();

        let claude = presets.iter().find(|a| a.id == "claude").unwrap();
        let claude_plan =
            write_session_hook_plan(&dir, "sess-1", 3, claude, Some((54321, "tok-abc")), false);
        assert!(claude_plan.working_wired);
        assert!(claude_plan.done_wired);
        assert_eq!(claude_plan.extra_args.len(), 2);
        assert_eq!(claude_plan.extra_args[0], "--settings");
        let settings_text = fs::read_to_string(&claude_plan.extra_args[1]).unwrap();
        assert!(
            settings_text.contains("--emit-hook --port 54321 --sid sess-1 --run 3 --state working")
        );
        assert!(settings_text.contains("--state attention"));
        assert!(settings_text.contains("--state done"));
        // Token must NOT leak into settings command / argv!
        assert!(!settings_text.contains("tok-abc"));
        assert!(!settings_text.contains("/usr/bin/curl"));

        let codex = presets.iter().find(|a| a.id == "codex").unwrap();
        let codex_plan =
            write_session_hook_plan(&dir, "sess-2", 5, codex, Some((54321, "tok-xyz")), false);
        assert!(!codex_plan.working_wired);
        assert!(codex_plan.done_wired);
        assert_eq!(codex_plan.extra_args[0], "-c");
        assert!(codex_plan.extra_args[1].contains("\"--emit-hook\""));
        assert!(codex_plan.extra_args[1].contains("\"sess-2\""));
        assert!(codex_plan.extra_args[1].contains("\"--token-file\""));
        assert!(!codex_plan.extra_args[1].contains("tok-xyz"));
        assert_eq!(
            fs::read_to_string(dir.join("hook.token")).unwrap(),
            "tok-xyz"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn generates_windows_powershell_cmd_and_wsl_launchers_cleanly() {
        let presets = default_agent_presets();
        let claude = presets.iter().find(|a| a.id == "claude").unwrap();

        let p = ShellLaunchParams {
            shell: "pwsh.exe",
            session_id: "win-1",
            run_id: 2,
            cwd: r"C:\Users\Alice\My Repo",
            target: &WorkspaceTarget::Local,
            proxy_mode: &ProxyMode::Direct,
            local_proxy_port: Some(41234),
            no_proxy_rules: &["localhost".to_string(), "<local>".to_string()],
            ca_cert_path: None,
            agent: claude,
            override_args: Some(&["--continue".to_string()]),
            initial_command: None,
            hook_endpoint: None,
            recreate_tmux: false,
        };
        assert_eq!(ShellKind::from_spec(p.shell), ShellKind::PowerShell);
        let ps = build_powershell_bootstrap_script(&p, &[], true);
        assert!(ps.contains("$env:HTTP_PROXY = 'http://127.0.0.1:41234'"));
        assert!(ps.contains("Set-Location -LiteralPath 'C:\\Users\\Alice\\My Repo'"));
        assert!(ps.contains("& 'claude' '--continue'"));
        assert!(ps.contains("function global:prompt"));

        let bat = build_cmd_bootstrap_script(&p, &[], true);
        assert!(bat.contains("chcp 65001"));
        assert!(bat.contains("set \"HTTP_PROXY=http://127.0.0.1:41234\""));
        assert!(bat.contains("cd /d \"C:\\Users\\Alice\\My Repo\""));

        assert_eq!(
            ShellKind::from_spec("wsl:Ubuntu-24.04"),
            ShellKind::Wsl(Some("Ubuntu-24.04".to_string()))
        );
        let wsl_args = build_wsl_launch_args(&p, Some("Ubuntu-24.04"), &[], true);
        assert_eq!(wsl_args[0], "-d");
        assert_eq!(wsl_args[1], "Ubuntu-24.04");
        assert_eq!(wsl_args[2], "--cd");
        assert_eq!(wsl_args[3], "/mnt/c/Users/Alice/My Repo");
    }

    #[test]
    fn enforces_project_cwd_after_zshrc_and_routes_direct_through_local_proxy() {
        let presets = default_agent_presets();
        let agy = presets.iter().find(|a| a.id == "agy").unwrap();
        let prepared = prepare_shell_launch(&ShellLaunchParams {
            shell: "/bin/zsh",
            session_id: "test-cwd",
            run_id: 2,
            cwd: "/tmp/my project",
            target: &WorkspaceTarget::Local,
            proxy_mode: &ProxyMode::Direct,
            local_proxy_port: Some(18999),
            no_proxy_rules: &["localhost".to_string()],
            ca_cert_path: None,
            agent: agy,
            override_args: Some(&["--continue".to_string()]),
            initial_command: None,
            hook_endpoint: None,
            recreate_tmux: false,
        })
        .expect("prepare_shell_launch succeeded");

        let dir = prepared.runtime_dir.unwrap();
        let zshrc = fs::read_to_string(dir.join(".zshrc")).unwrap();
        let source_pos = zshrc.find("source \"$_breso_home/.zshrc\"").unwrap();
        let cd_pos = zshrc.find("builtin cd -- '/tmp/my project'").unwrap();
        let agy_pos = zshrc.find("command 'agy' '--continue'").unwrap();
        assert!(source_pos < cd_pos);
        assert!(cd_pos < agy_pos);
        assert!(zshrc.contains("export HTTP_PROXY='http://127.0.0.1:18999'"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn matches_foreground_agent_processes_on_unix_and_windows() {
        let presets = default_agent_presets();
        assert_eq!(
            match_foreground_agent("/usr/local/bin/claude --continue", &presets).map(|(id, _)| id),
            Some("claude".to_string())
        );
        assert_eq!(
            match_foreground_agent(r"C:\Users\me\AppData\Roaming\npm\codex.cmd", &presets)
                .map(|(id, _)| id),
            Some("codex".to_string())
        );
        assert_eq!(
            match_foreground_agent("claude.exe", &presets).map(|(id, _)| id),
            Some("claude".to_string())
        );
        assert!(match_foreground_agent("-zsh -zsh", &presets).is_none());
    }

    #[test]
    fn resolves_agy_conversation_strictly_by_workspace_uri_and_rejects_poisoned_cache() {
        let last_json = r#"{
            "/Users/alice": "conv-home",
            "/Users/alice/Code/acme": "conv-acme",
            "/Users/alice/Code/acme/child-a": "conv-home",
            "/Users/alice/Code/acme/child-b": "conv-acme",
            "/Users/alice/Code/acme/child-c": "conv-acme",
            "/Users/alice/Code/acme/site": "conv-site",
            "/Users/alice/Code/acme/recover": "conv-acme",
            "/Users/alice/Code/other/devforge": "conv-brand-new",
            "/Users/alice/Code/other/dup-a": "conv-shared-new",
            "/Users/alice/Code/other/dup-b": "conv-shared-new",
            "/Users/alice/My Docs": "conv-notes",
            "/Users/alice/Code/other/empty": ""
        }"#;
        let meta_json = r#"{
            "conversations": {
                "conv-home": {
                    "is_internal": false,
                    "summary": {
                        "UpdatedAt": "2026-12-14T03:29:37Z",
                        "WorkspaceURIs": ["file:///Users/alice"]
                    }
                },
                "conv-acme": {
                    "is_internal": false,
                    "summary": {
                        "UpdatedAt": "2026-12-15T09:03:12Z",
                        "WorkspaceURIs": ["file:///Users/alice/Code/acme"]
                    }
                },
                "conv-site": {
                    "is_internal": false,
                    "summary": {
                        "UpdatedAt": "2026-12-15T06:24:38Z",
                        "WorkspaceURIs": ["file:///Users/alice/Code/acme/site"]
                    }
                },
                "conv-recover-old": {
                    "is_internal": false,
                    "summary": {
                        "UpdatedAt": "2026-12-10T01:00:00Z",
                        "WorkspaceURIs": ["file:///Users/alice/Code/acme/recover"]
                    }
                },
                "conv-recover-new": {
                    "is_internal": false,
                    "summary": {
                        "UpdatedAt": "2026-12-16T05:00:00Z",
                        "WorkspaceURIs": ["file:///Users/alice/Code/acme/recover"]
                    }
                },
                "conv-notes": {
                    "is_internal": false,
                    "summary": {
                        "UpdatedAt": "2026-12-14T07:36:52Z",
                        "WorkspaceURIs": ["file:///Users/alice/My%20Docs"]
                    }
                }
            }
        }"#;

        let resolve = |cwd: &str| {
            resolve_agy_conversation_from_json(Some(last_json), Some(meta_json), cwd, |_| true)
        };

        // Legitimate exact folder matches -> exact conversation ID
        assert_eq!(
            resolve("/Users/alice/Code/acme/site").as_deref(),
            Some("conv-site")
        );
        assert_eq!(
            resolve("/Users/alice/Code/acme/site/").as_deref(),
            Some("conv-site")
        );
        assert_eq!(
            resolve("/Users/alice/My Docs").as_deref(),
            Some("conv-notes")
        );

        // Poisoned entries (parent folder's ID cached under child folder) -> MUST be rejected (None -> Fresh)!
        assert_eq!(resolve("/Users/alice/Code/acme/child-a"), None);
        assert_eq!(resolve("/Users/alice/Code/acme/child-b"), None);
        assert_eq!(resolve("/Users/alice/Code/acme/child-c"), None);
        assert_eq!(resolve("/Users/alice/Code/other/empty"), None);

        // Poisoned last_conversations.json for a folder that DOES own its own metadata entries -> auto-recovers latest owned ID
        assert_eq!(
            resolve("/Users/alice/Code/acme/recover").as_deref(),
            Some("conv-recover-new")
        );

        // Brand-new conversation not yet flushed to metadata: accepted ONLY when unique across folders
        assert_eq!(
            resolve("/Users/alice/Code/other/devforge").as_deref(),
            Some("conv-brand-new")
        );
        assert_eq!(resolve("/Users/alice/Code/other/dup-a"), None);
        assert_eq!(resolve("/Users/alice/Code/other/dup-b"), None);
    }

    #[test]
    fn resolves_codex_and_opencode_sessions_strictly_by_exact_folder() {
        let root = std::env::temp_dir().join(format!("breso-codex-hist-{}", uuid::Uuid::new_v4()));
        let day_old = root.join("2026").join("12").join("15");
        let day_new = root.join("2026").join("12").join("16");
        fs::create_dir_all(&day_old).unwrap();
        fs::create_dir_all(&day_new).unwrap();

        fs::write(
            day_old.join("rollout-2026-12-15T10-00-00-old.jsonl"),
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"sid-old\",\"cwd\":\"/Users/alice/app\"}}\n",
        )
        .unwrap();
        fs::write(
            day_new.join("rollout-2026-12-16T11-00-00-new.jsonl"),
            format!(
                "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"sid-new\",\"cwd\":\"/Users/alice/app\",\"source\":\"cli\",\"base_instructions\":\"{}\"}}}}\n",
                "x".repeat(32_000)
            ),
        )
        .unwrap();
        // Newer internal subagent and headless exec rollouts must be skipped.
        fs::write(
            day_new.join("rollout-2026-12-16T11-30-00-sub.jsonl"),
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"sid-sub\",\"cwd\":\"/Users/alice/app\",\"source\":{\"subagent\":{\"other\":\"guardian\"}}}}\n",
        )
        .unwrap();
        fs::write(
            day_new.join("rollout-2026-12-16T11-45-00-exec.jsonl"),
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"sid-exec\",\"cwd\":\"/Users/alice/app\",\"source\":\"exec\"}}\n",
        )
        .unwrap();
        // Corrupted/truncated newer file must be skipped cleanly instead of hiding sid-new.
        fs::write(
            day_new.join("rollout-2026-12-16T11-50-00-corrupt.jsonl"),
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"sid-broken\"",
        )
        .unwrap();
        // Real vscode sessions are accepted alongside cli sessions.
        let day_vs = root.join("2026").join("12").join("17");
        fs::create_dir_all(&day_vs).unwrap();
        fs::write(
            day_vs.join("rollout-2026-12-17T09-00-00-vs.jsonl"),
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"sid-vs\",\"cwd\":\"/Users/alice/vscode-proj\",\"source\":\"vscode\"}}\n",
        )
        .unwrap();
        fs::write(
            day_new.join("rollout-2026-12-16T12-00-00-other.jsonl"),
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"sid-other\",\"cwd\":\"/Users/alice\"}}\n",
        )
        .unwrap();

        assert_eq!(
            resolve_codex_exact_session_in(&root, "/Users/alice/app").as_deref(),
            Some("sid-new")
        );
        assert_eq!(
            resolve_codex_exact_session_in(&root, "/Users/alice").as_deref(),
            Some("sid-other")
        );
        assert_eq!(
            resolve_codex_exact_session_in(&root, "/Users/alice/app/sub"),
            None
        );
        assert_eq!(
            resolve_codex_exact_session_in(&root, "/Users/alice/vscode-proj").as_deref(),
            Some("sid-vs")
        );

        let oc_rows = "ses_1\t/\nses_2\t/Users/alice/app\nses_3\t/Users/alice\n";
        let keys_app = agy_strict_cwd_keys("/Users/alice/app");
        let keys_new = agy_strict_cwd_keys("/Users/alice/brand-new");
        assert_eq!(
            parse_opencode_session_rows(oc_rows, &keys_app).as_deref(),
            Some("ses_2")
        );
        assert_eq!(parse_opencode_session_rows(oc_rows, &keys_new), None);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn builds_ssh_remote_script_with_tmux_reverse_proxy_and_header_token_hooks() {
        let presets = default_agent_presets();
        let claude = presets.iter().find(|a| a.id == "claude").unwrap();
        let target = WorkspaceTarget::Ssh {
            host: "gpu-box".into(),
            port: Some(2222),
            remote_path: "~/code/api".into(),
            identity_file: None,
            use_keychain_password: false,
            use_tmux: true,
            forward_proxy: true,
        };
        let p = ShellLaunchParams {
            shell: "/bin/zsh",
            session_id: "abcd1234-ef56",
            run_id: 7,
            cwd: "~/code/api",
            target: &target,
            proxy_mode: &ProxyMode::SyncSystem,
            local_proxy_port: Some(19000),
            no_proxy_rules: &["localhost".into()],
            ca_cert_path: None,
            agent: claude,
            override_args: Some(&["--continue".into()]),
            initial_command: None,
            hook_endpoint: Some((18080, "secret-tok")),
            recreate_tmux: false,
        };

        let script = build_ssh_remote_script(
            &p,
            "~/code/api",
            true,
            Some(45123),
            Some((46123, "secret-tok")),
        );
        assert!(script.contains("tmux has-session -t breso_abcd1234ef"));
        assert!(script.contains("HTTP_PROXY="));
        assert!(script.contains("127.0.0.1:45123"));
        assert!(script.contains("X-Breso-Token"));
        assert!(script.contains("http://127.0.0.1:46123/hook?sid=abcd1234-ef56&run=7&state=done"));
        assert!(!script.contains("token=secret-tok"));

        let p_recreate = ShellLaunchParams {
            recreate_tmux: true,
            ..p
        };
        let recreate_script = build_ssh_remote_script(&p_recreate, "~/code/api", true, None, None);
        assert!(recreate_script.contains("tmux kill-session -t breso_abcd1234ef"));
        assert!(recreate_script.contains("tmux new-session -s breso_abcd1234ef"));

        let prepared = prepare_shell_launch(&p_recreate).expect("ssh launch prepared");
        assert!(prepared.router_wired);
        assert!(prepared.runtime_dir.is_none());
    }

    #[test]
    fn detects_claude_code_folder_conversation_history_accurately() {
        let root = std::env::temp_dir().join(format!("breso-claude-hist-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();

        assert_eq!(
            claude_project_dir_slug("/Users/alice/my_app/.sub/"),
            "-Users-alice-my-app--sub"
        );
        assert!(!has_claude_cached_conversation_in(
            &root,
            "/Users/alice/brand_new_repo"
        ));

        // Directory exists with only an empty file or memory dir -> still false
        let slug_dir = root.join(claude_project_dir_slug("/Users/alice/brand_new_repo"));
        fs::create_dir_all(slug_dir.join("memory")).unwrap();
        fs::write(slug_dir.join("empty.jsonl"), "").unwrap();
        assert!(!has_claude_cached_conversation_in(
            &root,
            "/Users/alice/brand_new_repo"
        ));

        // Non-empty .jsonl session file -> true
        fs::write(slug_dir.join("abc-123.jsonl"), "{\"type\":\"user\"}\n").unwrap();
        assert!(has_claude_cached_conversation_in(
            &root,
            "/Users/alice/brand_new_repo"
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_gemini_cli_folder_conversation_history_accurately() {
        let root = std::env::temp_dir().join(format!("breso-gemini-hist-{}", uuid::Uuid::new_v4()));
        let proj = root.join("demo-proj");
        fs::create_dir_all(proj.join("chats")).unwrap();
        fs::write(proj.join(".project_root"), "/Users/alice/demo-proj\n").unwrap();

        // Project dir + empty chats dir -> false
        assert!(!has_gemini_cached_conversation_in(
            &root,
            "/Users/alice/demo-proj"
        ));
        assert!(!has_gemini_cached_conversation_in(
            &root,
            "/Users/alice/other-proj"
        ));

        // Non-empty chat file -> true only for matching folder
        fs::write(
            proj.join("chats").join("session-1.json"),
            "{\"messages\":[]}\n",
        )
        .unwrap();
        assert!(has_gemini_cached_conversation_in(
            &root,
            "/Users/alice/demo-proj"
        ));
        assert!(!has_gemini_cached_conversation_in(
            &root,
            "/Users/alice/other-proj"
        ));

        // Custom/unrecognized agents return Unknown (handled via configured resume_args + fallback)
        assert_eq!(
            probe_agent_folder_history("custom-cli", "/Users/alice/demo-proj"),
            FolderHistoryState::Unknown
        );

        let _ = fs::remove_dir_all(&root);
    }
    #[test]
    fn resolves_pi_exact_folder_session_from_session_header() {
        let root = std::env::temp_dir().join(format!("breso-pi-hist-{}", uuid::Uuid::new_v4()));
        let dir_a = root.join("--Users-alice-demo-proj--");
        let dir_b = root.join("--Users-alice-other-proj--");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        fs::write(
            dir_a.join("2026-12-18T02-23-22-670Z_sess-a.jsonl"),
            "{\"type\":\"session\",\"version\":3,\"id\":\"sess-a\",\"timestamp\":\"2026-12-18T02:23:22.670Z\",\"cwd\":\"/Users/alice/demo-proj\"}\n",
        )
        .unwrap();
        fs::write(
            dir_b.join("2026-12-18T02-23-22-670Z_sess-b.jsonl"),
            "{\"type\":\"session\",\"version\":3,\"id\":\"sess-b\",\"timestamp\":\"2026-12-18T02:23:22.670Z\",\"cwd\":\"/Users/alice/other-proj\"}\n",
        )
        .unwrap();
        // Malformed / non-session file is ignored.
        fs::write(dir_a.join("junk.jsonl"), "{\"type\":\"model_change\"}\n").unwrap();

        assert_eq!(
            resolve_pi_exact_session_in(&root, "/Users/alice/demo-proj"),
            Some("sess-a".to_string())
        );
        assert_eq!(
            resolve_pi_exact_session_in(&root, "/Users/alice/other-proj"),
            Some("sess-b".to_string())
        );
        assert_eq!(
            resolve_pi_exact_session_in(&root, "/Users/alice/no-such-proj"),
            None
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolves_qwen_exact_folder_session_from_jsonl_header() {
        let root = std::env::temp_dir().join(format!("breso-qwen-hist-{}", uuid::Uuid::new_v4()));
        let chats_a = root.join("projects").join("proj-a").join("chats");
        let chats_b = root.join("projects").join("proj-b").join("chats");
        fs::create_dir_all(&chats_a).unwrap();
        fs::create_dir_all(&chats_b).unwrap();
        fs::write(
            chats_a.join("11111111-1111-1111-1111-111111111111.jsonl"),
            "{\"sessionId\":\"11111111-1111-1111-1111-111111111111\",\"cwd\":\"/Users/alice/demo-proj\",\"type\":\"user\"}\n",
        )
        .unwrap();
        fs::write(
            chats_b.join("22222222-2222-2222-2222-222222222222.jsonl"),
            "{\"sessionId\":\"22222222-2222-2222-2222-222222222222\",\"cwd\":\"/Users/alice/other-proj\",\"type\":\"user\"}\n",
        )
        .unwrap();
        // Invalid stem and mismatched header are ignored.
        fs::write(chats_a.join("junk.jsonl"), "{}\n").unwrap();
        fs::write(
            chats_a.join("33333333-3333-3333-3333-333333333333.jsonl"),
            "{\"sessionId\":\"wrong\",\"cwd\":\"/Users/alice/demo-proj-extra\"}\n",
        )
        .unwrap();

        assert_eq!(
            resolve_qwen_exact_session_in(&root, "/Users/alice/demo-proj"),
            SessionLookup::Found("11111111-1111-1111-1111-111111111111".to_string())
        );
        assert_eq!(
            resolve_qwen_exact_session_in(&root, "/Users/alice/other-proj"),
            SessionLookup::Found("22222222-2222-2222-2222-222222222222".to_string())
        );
        assert_eq!(
            resolve_qwen_exact_session_in(&root, "/Users/alice/no-such-proj"),
            SessionLookup::NotFound
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_cline_session_rows_with_strict_folder_matching() {
        let keys = agy_strict_cwd_keys("/Users/alice/demo-proj");
        let rows = "sess-other\t/Users/alice/other-proj\t/Users/alice/other-proj\n\
                    sess-prefix\t/Users/alice/demo-proj-extra\t/Users/alice/demo-proj-extra\n\
                    sess-wrong-cwd\t/elsewhere\t/Users/alice/demo-proj\n\
                    sess-cwd\t/Users/alice/demo-proj\t/Users/alice/demo-proj\n";
        assert_eq!(
            parse_cline_session_rows(rows, &keys),
            Some("sess-cwd".to_string())
        );
        // workspace_root is only consulted when cwd is empty, never to cross-match another cwd.
        assert_eq!(
            parse_cline_session_rows("sess-empty-cwd\t\t/Users/alice/demo-proj\n", &keys),
            Some("sess-empty-cwd".to_string())
        );
        assert_eq!(
            parse_cline_session_rows("sess-only\t/elsewhere\t/other\n", &keys),
            None
        );
        // Empty/malformed columns are skipped safely.
        assert_eq!(parse_cline_session_rows("bad-row\n\t\t\n", &keys), None);
    }

    #[test]
    fn resolves_copilot_exact_session_from_workspace_yaml_and_transcript() {
        let root =
            std::env::temp_dir().join(format!("breso-copilot-hist-{}", uuid::Uuid::new_v4()));
        let state = root.join("session-state");
        let a = state.join("sess-a");
        let b = state.join("sess-b");
        let scaffold = state.join("scaffold");
        let prefix = state.join("sess-prefix");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::create_dir_all(&scaffold).unwrap();
        fs::create_dir_all(&prefix).unwrap();
        fs::write(a.join("events.jsonl"), "{\"type\":\"session\"}\n").unwrap();
        fs::write(
            a.join("workspace.yaml"),
            "cwd: /Users/alice/demo-proj\nbranch: main\n",
        )
        .unwrap();
        fs::write(b.join("events.jsonl"), "{\"type\":\"session\"}\n").unwrap();
        fs::write(
            b.join("workspace.yaml"),
            "cwd: \"/Users/alice/other-proj\"\n",
        )
        .unwrap();
        // Scaffold-only folder (no events.jsonl) and prefix-mismatched cwd are ignored.
        fs::write(
            scaffold.join("workspace.yaml"),
            "cwd: /Users/alice/demo-proj\n",
        )
        .unwrap();
        fs::write(prefix.join("events.jsonl"), "{\"type\":\"session\"}\n").unwrap();
        fs::write(
            prefix.join("workspace.yaml"),
            "cwd: /Users/alice/demo-proj-extra\n",
        )
        .unwrap();

        assert_eq!(
            resolve_copilot_exact_session_in(&state, "/Users/alice/demo-proj"),
            SessionLookup::Found("sess-a".to_string())
        );
        assert_eq!(
            resolve_copilot_exact_session_in(&state, "/Users/alice/other-proj"),
            SessionLookup::Found("sess-b".to_string())
        );
        assert_eq!(
            resolve_copilot_exact_session_in(&state, "/Users/alice/no-such-proj"),
            SessionLookup::NotFound
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolves_cursor_exact_chat_from_local_store_and_hash() {
        if !cfg!(windows) {
            assert_eq!(
                cursor_cwd_hash("/Users/alice/demo-proj").as_deref(),
                Some("fda52eab38e4d413a55f503042ea4ddf")
            );
        }
        let root = std::env::temp_dir().join(format!("breso-cursor-hist-{}", uuid::Uuid::new_v4()));
        let chats_dir = root.join("chats");
        let old_dir = chats_dir.join("chat-old");
        let new_dir = chats_dir.join("chat-new");
        let empty_dir = chats_dir.join("chat-empty");
        fs::create_dir_all(&old_dir).unwrap();
        fs::create_dir_all(&new_dir).unwrap();
        fs::create_dir_all(&empty_dir).unwrap();

        fs::write(old_dir.join("store.db"), "old").unwrap();
        let old_file = fs::OpenOptions::new()
            .write(true)
            .open(old_dir.join("store.db"))
            .unwrap();
        old_file
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(120))
            .unwrap();
        drop(old_file);
        fs::write(new_dir.join("store.db"), "new").unwrap();
        fs::write(empty_dir.join("store.db"), "").unwrap();

        assert_eq!(
            resolve_cursor_exact_session_in(&chats_dir),
            SessionLookup::Found("chat-new".to_string())
        );
        assert_eq!(
            resolve_cursor_exact_session_in(&chats_dir.join("missing")),
            SessionLookup::NotFound
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolves_kilo_exact_session_from_sqlite_db() {
        let root = std::env::temp_dir().join(format!("breso-kilo-hist-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let db = root.join("kilo.db");
        let sql = "CREATE TABLE session (id TEXT PRIMARY KEY, parent_id TEXT, directory TEXT NOT NULL, time_updated INTEGER NOT NULL, time_archived INTEGER);\
                   INSERT INTO session VALUES ('sess-other', NULL, '/Users/alice/other-proj', 500, NULL);\
                   INSERT INTO session VALUES ('sess-old', NULL, '/Users/alice/demo-proj', 100, NULL);\
                   INSERT INTO session VALUES ('sess-new', NULL, '/Users/alice/demo-proj', 300, NULL);\
                   INSERT INTO session VALUES ('sess-archived', NULL, '/Users/alice/demo-proj', 900, 123);\
                   INSERT INTO session VALUES ('sess-child', 'sess-new', '/Users/alice/demo-proj', 1000, NULL);";
        let init = platform::background_command("sqlite3")
            .arg(&db)
            .arg(sql)
            .output();
        let Ok(out) = init else {
            let _ = fs::remove_dir_all(&root);
            return;
        };
        if !out.status.success() || !db.is_file() {
            let _ = fs::remove_dir_all(&root);
            return;
        }
        let keys = agy_strict_cwd_keys("/Users/alice/demo-proj");
        assert_eq!(
            query_kilo_sessions_db(&db, &keys),
            SessionLookup::Found("sess-new".to_string())
        );
        let empty_keys = agy_strict_cwd_keys("/Users/alice/no-such-proj");
        assert_eq!(
            query_kilo_sessions_db(&db, &empty_keys),
            SessionLookup::NotFound
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn escapes_cmd_set_values_safely() {
        assert_eq!(
            cmd_escape_set_value("foo\" & echo pwn\r\n%PATH%"),
            "foo & echo pwn%%PATH%%"
        );
    }
}
