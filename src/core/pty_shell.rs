use crate::hook_server::HOOK_TOKEN_ENV;
use crate::models::{AgentHookKind, AgentPreset, ProxyMode, WorkspaceTarget};
use crate::platform;
use crate::remote_ssh;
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
    /// Verified this exact folder has a resumable conversation for this agent.
    HasHistory,
    /// Verified this exact folder has NO resumable conversation -> launch fresh directly.
    NoHistory,
    /// Agent handles empty folders natively (e.g. Codex / OpenCode) or is a custom/remote CLI.
    Unknown,
}

/// Unified folder-history probe across built-in agents so opening a folder without prior history
/// never fails with "No conversation found to continue" or "No previous sessions found".
/// Never reads any auth/oauth/token/settings file or transcript body.
pub fn probe_agent_folder_history(agent_id: &str, cwd: &str) -> FolderHistoryState {
    match agent_id {
        "claude" => {
            if has_claude_cached_conversation(cwd) {
                FolderHistoryState::HasHistory
            } else {
                FolderHistoryState::NoHistory
            }
        }
        "agy" => {
            if has_agy_cached_conversation(cwd) {
                FolderHistoryState::HasHistory
            } else {
                FolderHistoryState::NoHistory
            }
        }
        "gemini" => {
            if has_gemini_cached_conversation(cwd) {
                FolderHistoryState::HasHistory
            } else {
                FolderHistoryState::NoHistory
            }
        }
        _ => FolderHistoryState::Unknown,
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

/// Checks `agy`'s non-auth per-directory last-conversation cache (`~/.gemini/antigravity-cli/cache/last_conversations.json`)
/// so Breso can implement a unified "resume this folder if it has history, otherwise start fresh" policy
/// without triggering `agy --continue`'s global fallback to another folder's idle conversation.
/// Never reads any auth/oauth/token/settings file. Capped at 2 MiB for safety.
pub fn has_agy_cached_conversation(cwd: &str) -> bool {
    let Some(home) = dirs::home_dir() else {
        return false;
    };
    let cache_path = home
        .join(".gemini")
        .join("antigravity-cli")
        .join("cache")
        .join("last_conversations.json");
    let Ok(file) = File::open(&cache_path) else {
        return false;
    };
    let mut raw = String::new();
    if file.take(2 * 1024 * 1024).read_to_string(&mut raw).is_err() {
        return false;
    }
    agy_cache_json_contains_cwd(&raw, cwd)
}

pub fn agy_cache_json_contains_cwd(raw_json: &str, cwd: &str) -> bool {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw_json) else {
        return false;
    };
    let targets = normalized_cwd_candidates(cwd);
    if targets.is_empty() {
        return false;
    }
    json_value_matches_cwd(&val, &targets)
}

fn normalized_cwd_candidates(cwd: &str) -> Vec<String> {
    let case_insensitive = cfg!(windows);
    let mut out = Vec::new();
    let mut push_path = |p: &str| {
        let key = platform::normalize_path_key(p, case_insensitive);
        if key.is_empty() {
            return;
        }
        if !out.contains(&key) {
            out.push(key.clone());
        }
        let dash_slug: String = key
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        if !out.contains(&dash_slug) {
            out.push(dash_slug);
        }
        let under_slug: String = key
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        if !out.contains(&under_slug) {
            out.push(under_slug.clone());
        }
        let file_under = format!("file_{}", under_slug.trim_start_matches('_'));
        if !out.contains(&file_under) {
            out.push(file_under);
        }
    };
    push_path(cwd);
    if let Ok(canon) = platform::canonicalize_clean(Path::new(cwd)) {
        push_path(&canon.to_string_lossy());
    }
    out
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

fn is_non_empty_json_entry(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Null => false,
        serde_json::Value::String(s) => !s.trim().is_empty(),
        serde_json::Value::Array(a) => !a.is_empty(),
        serde_json::Value::Object(m) => !m.is_empty(),
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::Number(_) => true,
    }
}

fn json_value_matches_cwd(val: &serde_json::Value, targets: &[String]) -> bool {
    match val {
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                if matches_any_target(k, targets) && is_non_empty_json_entry(v) {
                    return true;
                }
                if json_value_matches_cwd(v, targets) {
                    return true;
                }
            }
            false
        }
        serde_json::Value::Array(items) => items
            .iter()
            .any(|item| json_value_matches_cwd(item, targets)),
        serde_json::Value::String(s) => matches_any_target(s, targets),
        _ => false,
    }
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

pub fn build_cmd_bootstrap_script(
    p: &ShellLaunchParams<'_>,
    hook_extra_args: &[String],
    router_wired: bool,
) -> String {
    let mut bat = String::from("@echo off\r\nchcp 65001 >nul\r\n");
    if router_wired {
        if let Some(port) = p.local_proxy_port {
            let local_url = format!("http://127.0.0.1:{port}");
            let no_proxy = p.no_proxy_rules.join(",");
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
        let trimmed = ca.trim();
        if !trimmed.is_empty() {
            bat.push_str(&format!(
                "set \"NODE_EXTRA_CA_CERTS={trimmed}\"\r\nset \"SSL_CERT_FILE={trimmed}\"\r\nset \"REQUESTS_CA_BUNDLE={trimmed}\"\r\n"
            ));
        }
    }
    for (k, v) in &p.agent.custom_env {
        if is_valid_env_key(k) {
            bat.push_str(&format!("set \"{k}={v}\"\r\n"));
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
                     if [ -n \"$_bh\" ]; then chmod 600 \"$_bh\" 2>/dev/null; printf '%s' {json_q} > \"$_bh\"; fi; "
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
        let args = p.override_args.unwrap_or(&p.agent.args);
        for a in args {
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
        let tmux_proxy_sync = if let Some(rp) = remote_proxy_port {
            let url = format!("http://127.0.0.1:{rp}");
            let q = remote_ssh::posix_single_quote(&url);
            format!(
                "tmux set-environment -t {tmux_name} HTTP_PROXY {q} 2>/dev/null; \
                 tmux set-environment -t {tmux_name} HTTPS_PROXY {q} 2>/dev/null; \
                 tmux set-environment -t {tmux_name} ALL_PROXY {q} 2>/dev/null; "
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
    fn matches_agy_cached_conversation_strictly_by_exact_folder() {
        let sample = r#"{
            "/Users/heyu/Code/fulcrel/site": "conv-site-123",
            "file:///Users/heyu/Code/fulcrel/maten/": { "conversationId": "conv-maten-456" },
            "file:///C:/Users/Alice/Code/app": { "conversationId": "conv-win-789" },
            "file_Users_heyu_Code_fulcrel_tenon": "conv-tenon-789",
            "/Users/heyu/Code/heyudev/empty": ""
        }"#;

        assert!(agy_cache_json_contains_cwd(
            sample,
            "/Users/heyu/Code/fulcrel/site"
        ));
        assert!(agy_cache_json_contains_cwd(
            sample,
            "/Users/heyu/Code/fulcrel/site/"
        ));
        assert!(agy_cache_json_contains_cwd(
            sample,
            "/Users/heyu/Code/fulcrel/maten"
        ));
        assert!(agy_cache_json_contains_cwd(
            sample,
            "/Users/heyu/Code/fulcrel/tenon"
        ));
        assert!(agy_cache_json_contains_cwd(
            sample,
            r"C:\Users\Alice\Code\app"
        ));
        assert!(!agy_cache_json_contains_cwd(
            sample,
            "/Users/heyu/Code/heyudev/healthy"
        ));
        assert!(!agy_cache_json_contains_cwd(
            sample,
            "/Users/heyu/Code/fulcrel"
        ));
        assert!(!agy_cache_json_contains_cwd(
            sample,
            "/Users/heyu/Code/heyudev/empty"
        ));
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

        let prepared = prepare_shell_launch(&p).expect("ssh launch prepared");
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

        // Codex / unknown agents return Unknown (handled natively or via shell fallback)
        assert_eq!(
            probe_agent_folder_history("codex", "/Users/alice/demo-proj"),
            FolderHistoryState::Unknown
        );

        let _ = fs::remove_dir_all(&root);
    }
}
