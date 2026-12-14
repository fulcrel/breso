use crate::config_store::{restrict_dir_permissions, restrict_file_permissions};
use crate::models::{AgentPreset, ProxyMode};
use portable_pty::CommandBuilder;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct ZshWrapperParams<'a> {
    pub session_id: &'a str,
    pub run_id: u64,
    pub cwd: &'a str,
    pub proxy_mode: &'a ProxyMode,
    pub local_proxy_port: Option<u16>,
    pub no_proxy_rules: &'a [String],
    pub ca_cert_path: Option<&'a str>,
    pub agent: &'a AgentPreset,
    pub override_args: Option<&'a [String]>,
    pub initial_command: Option<&'a str>,
    pub hook_endpoint: Option<(u16, &'a str)>,
}

/// Writes ephemeral per-session hook configs inside the temp ZDOTDIR and returns extra CLI args.
/// Uses only macOS built-in `/bin/sh` + `/usr/bin/curl --noproxy '*'` — zero external dependencies
/// and zero modifications to `~/.claude/` or `~/.codex/`.
pub fn write_session_hook_args(
    zdotdir: &Path,
    session_id: &str,
    run_id: u64,
    agent: &AgentPreset,
    hook_endpoint: Option<(u16, &str)>,
) -> Vec<String> {
    let Some((port, token)) = hook_endpoint else {
        return Vec::new();
    };
    let make_curl = |state: &str| {
        format!(
            "/usr/bin/curl --noproxy '*' -fsS -m 1 -X POST 'http://127.0.0.1:{port}/hook?sid={session_id}&run={run_id}&token={token}&state={state}' >/dev/null 2>&1 || true"
        )
    };

    match agent.id.as_str() {
        "claude" => {
            let settings_json = serde_json::json!({
                "hooks": {
                    "UserPromptSubmit": [{
                        "hooks": [{ "type": "command", "command": make_curl("working") }]
                    }],
                    "PreToolUse": [{
                        "matcher": "*",
                        "hooks": [{ "type": "command", "command": make_curl("working") }]
                    }],
                    "Notification": [{
                        "hooks": [{ "type": "command", "command": make_curl("attention") }]
                    }],
                    "Stop": [{
                        "hooks": [{ "type": "command", "command": make_curl("done") }]
                    }]
                }
            });
            let path = zdotdir.join("claude-hooks.json");
            if let Ok(text) = serde_json::to_string(&settings_json) {
                if fs::write(&path, text).is_ok() {
                    restrict_file_permissions(&path);
                    return vec!["--settings".to_string(), path.to_string_lossy().to_string()];
                }
            }
            Vec::new()
        }
        "codex" => {
            let script = format!("#!/bin/sh\n{}\n", make_curl("done"));
            let path = zdotdir.join("codex-notify.sh");
            if fs::write(&path, script).is_ok() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o700));
                }
                let escaped_path = path
                    .to_string_lossy()
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"");
                return vec!["-c".to_string(), format!("notify=[\"{escaped_path}\"]")];
            }
            Vec::new()
        }
        _ => Vec::new(),
    }
}

/// Creates a non-invasive temporary ZDOTDIR that loads the user's real zsh startup files
/// first, restores ZDOTDIR, and THEN applies Breso's proxy mode and optional agent launch.
/// This guarantees `~/.zshrc` never clobbers explicit Direct or Custom proxy switches.
/// Checks `agy`'s non-auth per-directory last-conversation cache (`~/.gemini/antigravity-cli/cache/last_conversations.json`)
/// so Breso can implement a unified "resume this folder if it has history, otherwise start fresh" policy
/// without triggering `agy --continue`'s global fallback to another folder's idle conversation.
/// Never reads any auth/oauth/token/settings file.
pub fn has_agy_cached_conversation(cwd: &str) -> bool {
    let Some(home) = dirs::home_dir() else {
        return false;
    };
    let cache_path = home
        .join(".gemini")
        .join("antigravity-cli")
        .join("cache")
        .join("last_conversations.json");
    let Ok(raw) = fs::read_to_string(&cache_path) else {
        return false;
    };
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
    let mut out = Vec::new();
    let mut push_path = |p: &str| {
        let trimmed = p.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            return;
        }
        let plain = trimmed.to_string();
        if !out.contains(&plain) {
            out.push(plain.clone());
        }
        let file_uri = format!("file://{trimmed}");
        if !out.contains(&file_uri) {
            out.push(file_uri);
        }
        let dash_slug: String = trimmed
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        if !out.contains(&dash_slug) {
            out.push(dash_slug);
        }
        let under_slug: String = trimmed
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
    if let Ok(canon) = fs::canonicalize(cwd) {
        push_path(&canon.to_string_lossy());
    }
    out
}

fn normalize_candidate_entry(raw: &str) -> String {
    let decoded = percent_encoding::percent_decode_str(raw.trim()).decode_utf8_lossy();
    let s = decoded.trim();
    if let Some(rest) = s.strip_prefix("file://localhost") {
        rest.trim_end_matches('/').to_string()
    } else if let Some(rest) = s.strip_prefix("file://") {
        rest.trim_end_matches('/').to_string()
    } else {
        s.trim_end_matches('/').to_string()
    }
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

pub fn create_zsh_wrapper(p: &ZshWrapperParams<'_>) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!(
        "breso-zdot-{}-{}-{}",
        std::process::id(),
        p.session_id,
        p.run_id
    ));
    fs::create_dir_all(&dir).map_err(|e| format!("Failed creating ZDOTDIR wrapper: {e}"))?;
    restrict_dir_permissions(&dir);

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

    match p.proxy_mode {
        ProxyMode::InheritShell => {}
        ProxyMode::Direct => {
            zshrc.push_str(
                "unset HTTP_PROXY HTTPS_PROXY ALL_PROXY http_proxy https_proxy all_proxy\n",
            );
        }
        ProxyMode::SyncSystem | ProxyMode::Custom { .. } => {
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
        }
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

    // Guarantee exact project directory AFTER sourcing ~/.zshrc (in case user's .zshrc changes PWD)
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

        let hook_extra_args =
            write_session_hook_args(&dir, p.session_id, p.run_id, p.agent, p.hook_endpoint);

        let build_cmd = |extra_args: &[String]| {
            let mut s = base_invocation.clone();
            for arg in &hook_extra_args {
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
                "_breso_t0=$SECONDS\n{resume_cmd}\n_breso_rc=$?\nif [ $_breso_rc -ne 0 ] && [ $((SECONDS - _breso_t0)) -lt 5 ]; then\n  {fresh_cmd}\nfi\n"
            ));
        } else {
            let fresh_cmd = build_cmd(&p.agent.args);
            zshrc.push_str(&format!("{fresh_cmd}\n"));
        }
    }

    let zshenv_path = dir.join(".zshenv");
    let zprofile_path = dir.join(".zprofile");
    let zshrc_path = dir.join(".zshrc");
    fs::write(&zshenv_path, zshenv).map_err(|e| format!("Failed writing .zshenv wrapper: {e}"))?;
    restrict_file_permissions(&zshenv_path);
    fs::write(&zprofile_path, zprofile)
        .map_err(|e| format!("Failed writing .zprofile wrapper: {e}"))?;
    restrict_file_permissions(&zprofile_path);
    fs::write(&zshrc_path, zshrc).map_err(|e| format!("Failed writing .zshrc wrapper: {e}"))?;
    restrict_file_permissions(&zshrc_path);

    Ok(dir)
}

pub fn build_non_zsh_launch_snippet(
    shell: &str,
    agent: &AgentPreset,
    hook_extra_args: &[String],
    override_args: Option<&[String]>,
    initial_command: Option<&str>,
) -> Option<String> {
    let shell_q = shell_quote(shell);
    if let Some(raw_cmd) = initial_command.filter(|c| !c.trim().is_empty()) {
        return Some(format!("{}; exec {shell_q} -l", raw_cmd.trim()));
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
            "_breso_t0=$(date +%s); {resume}; _breso_rc=$?; if [ $_breso_rc -ne 0 ] && [ $(($(date +%s) - _breso_t0)) -lt 5 ]; then {fresh}; fi; exec {shell_q} -l"
        ))
    } else {
        Some(format!("{fresh}; exec {shell_q} -l"))
    }
}

pub fn apply_env_directly(
    cmd: &mut CommandBuilder,
    proxy_mode: &ProxyMode,
    local_proxy_port: Option<u16>,
    no_proxy_rules: &[String],
    ca_cert_path: Option<&str>,
    agent: &AgentPreset,
) {
    match proxy_mode {
        ProxyMode::InheritShell => {}
        ProxyMode::Direct => {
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
        ProxyMode::SyncSystem | ProxyMode::Custom { .. } => {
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

#[cfg(unix)]
pub fn is_process_alive(pid: u32) -> bool {
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    unsafe {
        if libc::kill(pid as libc::pid_t, 0) == 0 {
            true
        } else {
            std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        }
    }
}

#[cfg(not(unix))]
pub fn is_process_alive(_pid: u32) -> bool {
    false
}

pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn is_valid_env_key(k: &str) -> bool {
    !k.is_empty()
        && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !k.chars().next().unwrap().is_ascii_digit()
}

pub fn inspect_foreground_agent(
    pid: i32,
    known_agents: &[AgentPreset],
) -> Option<(String, String)> {
    let out = Command::new("/bin/ps")
        .args(["-o", "comm=,args=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout);
    match_foreground_agent(&line, known_agents)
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
        let base = tok
            .rsplit('/')
            .next()
            .unwrap_or(tok)
            .trim_start_matches('-')
            .to_ascii_lowercase();
        for agent in known_agents {
            let cmd = agent.command.trim();
            if cmd.is_empty() {
                continue;
            }
            let cmd_base = cmd.rsplit('/').next().unwrap_or(cmd).to_ascii_lowercase();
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
    use crate::pty_protocol::extract_osc7_cwd;
    use portable_pty::{native_pty_system, PtySize};
    use std::io::Read;
    use std::time::{Duration, Instant};

    #[test]
    fn matches_foreground_agent_processes_cleanly() {
        let presets = crate::models::default_agent_presets();
        assert_eq!(
            match_foreground_agent("/Users/alice/.local/bin/agy agy --continue", &presets),
            Some(("agy".to_string(), "Antigravity (agy)".to_string()))
        );
        assert_eq!(
            match_foreground_agent(
                "node node /opt/homebrew/bin/gemini --resume latest",
                &presets
            ),
            Some(("gemini".to_string(), "Gemini CLI".to_string()))
        );
        assert_eq!(
            match_foreground_agent("/Users/alice/.local/bin/claude claude", &presets),
            Some(("claude".to_string(), "Claude Code".to_string()))
        );
        assert!(match_foreground_agent("git git status", &presets).is_none());
    }

    #[test]
    fn spawns_real_zsh_pty_with_wrapper_and_emits_osc7() {
        if !Path::new("/bin/zsh").exists() {
            return;
        }
        let sid = format!("test-pty-{}", uuid::Uuid::new_v4());
        let shell_preset = crate::models::default_agent_presets()
            .into_iter()
            .find(|a| a.id == "shell")
            .unwrap();
        let zdot = create_zsh_wrapper(&ZshWrapperParams {
            session_id: &sid,
            run_id: 1,
            cwd: "/tmp",
            proxy_mode: &ProxyMode::Direct,
            local_proxy_port: None,
            no_proxy_rules: &["localhost".into()],
            ca_cert_path: None,
            agent: &shell_preset,
            override_args: None,
            initial_command: Some("cd /tmp && _breso_report_cwd && echo BRESO_OK && exit"),
            hook_endpoint: None,
        })
        .unwrap();

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut cmd = CommandBuilder::new("/bin/zsh");
        cmd.arg("-il");
        cmd.cwd("/tmp");
        cmd.env("ZDOTDIR", zdot.to_string_lossy().to_string());
        let mut child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader().unwrap();
        let mut collected = Vec::new();
        let mut buf = [0u8; 4096];
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    collected.extend_from_slice(&buf[..n]);
                    if collected.windows(8).any(|w| w == b"BRESO_OK") {
                        break;
                    }
                }
            }
        }
        let _ = child.kill();
        let _ = child.try_wait();
        let _ = fs::remove_dir_all(&zdot);

        let mut osc7_carry = Vec::new();
        let detected_cwd = extract_osc7_cwd(&mut osc7_carry, &collected);
        assert!(
            collected.windows(8).any(|w| w == b"BRESO_OK"),
            "Expected real zsh PTY to execute initial command"
        );
        assert!(
            detected_cwd
                .as_deref()
                .map(|p| p == "/tmp" || p == "/private/tmp")
                .unwrap_or(false),
            "Expected OSC 7 cwd /tmp or /private/tmp, got {detected_cwd:?}"
        );
    }

    #[test]
    fn generates_session_scoped_claude_and_codex_hooks_in_temp_zdotdir() {
        let dir = std::env::temp_dir().join(format!("breso-hook-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let presets = crate::models::default_agent_presets();

        let claude = presets.iter().find(|a| a.id == "claude").unwrap();
        let claude_args = write_session_hook_args(&dir, "s1", 9, claude, Some((45678, "tok-abc")));
        assert_eq!(claude_args.len(), 2);
        assert_eq!(claude_args[0], "--settings");
        let parsed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&claude_args[1]).unwrap()).unwrap();
        assert!(parsed["hooks"]["UserPromptSubmit"].is_array());
        assert!(parsed["hooks"]["Stop"].is_array());

        let codex = presets.iter().find(|a| a.id == "codex").unwrap();
        let codex_args = write_session_hook_args(&dir, "s2", 10, codex, Some((45678, "tok-abc")));
        assert_eq!(codex_args.len(), 2);
        assert_eq!(codex_args[0], "-c");
        assert!(codex_args[1].starts_with("notify=[\""));
        assert!(dir.join("codex-notify.sh").exists());
        let script = fs::read_to_string(dir.join("codex-notify.sh")).unwrap();
        assert!(script.contains("&run=10&"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn enforces_project_cwd_after_zshrc_and_preserves_agy_continue() {
        let presets = crate::models::default_agent_presets();
        let agy = presets.iter().find(|a| a.id == "agy").unwrap();
        assert_eq!(agy.resume_args, vec!["--continue"]);
        let zdot = create_zsh_wrapper(&ZshWrapperParams {
            session_id: "cwd-check",
            run_id: 1,
            cwd: "/tmp/my project",
            proxy_mode: &ProxyMode::InheritShell,
            local_proxy_port: None,
            no_proxy_rules: &[],
            ca_cert_path: None,
            agent: agy,
            override_args: Some(&agy.resume_args),
            initial_command: None,
            hook_endpoint: None,
        })
        .unwrap();
        let zshrc = fs::read_to_string(zdot.join(".zshrc")).unwrap();
        let source_pos = zshrc.find("source \"$_breso_home/.zshrc\"").unwrap();
        let cd_pos = zshrc.find("builtin cd -- '/tmp/my project'").unwrap();
        let agy_pos = zshrc.find("agy '--continue'").unwrap();
        assert!(source_pos < cd_pos && cd_pos < agy_pos);
        let _ = fs::remove_dir_all(&zdot);
    }

    #[test]
    fn matches_agy_cached_conversation_strictly_by_exact_folder() {
        let flat_map = r#"{
            "/Users/dev/code/site": "3c200c49-9d8b-41ba-9505-285f15fbda63",
            "file:///Users/dev/code/my%20app": "11111111-2222-3333-4444-555555555555"
        }"#;
        assert!(agy_cache_json_contains_cwd(
            flat_map,
            "/Users/dev/code/site"
        ));
        assert!(agy_cache_json_contains_cwd(
            flat_map,
            "/Users/dev/code/site/"
        ));
        assert!(agy_cache_json_contains_cwd(
            flat_map,
            "/Users/dev/code/my app"
        ));
        // Parent or sibling folder must NEVER falsely match a child folder's conversation
        assert!(!agy_cache_json_contains_cwd(flat_map, "/Users/dev/code"));
        assert!(!agy_cache_json_contains_cwd(
            flat_map,
            "/Users/dev/code/healthy"
        ));
        assert!(!agy_cache_json_contains_cwd(
            flat_map,
            "/Users/dev/code/site-v2"
        ));

        let nested = r#"{
            "workspaces": [
                {"workspaceDir": "/Users/dev/code/alpha", "conversationId": "aaa"}
            ]
        }"#;
        assert!(agy_cache_json_contains_cwd(nested, "/Users/dev/code/alpha"));
        assert!(!agy_cache_json_contains_cwd(nested, "/Users/dev/code/beta"));
    }
}
