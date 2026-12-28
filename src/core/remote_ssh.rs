use crate::artifacts::{
    ChangeKind, DiffLine, DiffLineKind, DirEntryInfo, FileDiffPreview, FilePreview, GitFileChange,
    WorkspaceFileActivity,
};
use crate::models::{AgentPreset, DetectedAgent, WorkspaceTarget};
use crate::platform;
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

pub const SSH_ASKPASS_ACCOUNT_ENV: &str = "BRESO_SSH_ASKPASS_ACCOUNT";
const MAX_REMOTE_PREVIEW_BYTES: usize = 64 * 1024;
const MAX_DIFF_LINES: usize = 1200;

/// Fast-path OpenSSH `SSH_ASKPASS` responder invoked by `main()` before GPUI initializes.
///
/// OpenSSH calls `$SSH_ASKPASS "<prompt>"` when `SSH_ASKPASS_REQUIRE=force`.
/// Returns `Some(exit_code)` when invoked as an askpass responder, or `None` for normal GUI launch.
pub fn maybe_handle_ssh_askpass(cli_args: &[String]) -> Option<i32> {
    let account = std::env::var(SSH_ASKPASS_ACCOUNT_ENV).ok()?;
    let account = account.trim();
    if account.is_empty() {
        return None;
    }
    let prompt = cli_args.get(1).map(String::as_str).unwrap_or("");
    if !should_answer_askpass_prompt(prompt) {
        return Some(1);
    }
    match platform::load_secret(account) {
        Ok(Some(secret)) => {
            let mut out = std::io::stdout().lock();
            if writeln!(out, "{secret}").is_ok() && out.flush().is_ok() {
                Some(0)
            } else {
                Some(1)
            }
        }
        _ => Some(1),
    }
}

/// Only answer password / passphrase / PIN prompts — never blindly type a password into a
/// host-key fingerprint `(yes/no)` confirmation prompt.
pub fn should_answer_askpass_prompt(prompt: &str) -> bool {
    let lower = prompt.to_ascii_lowercase();
    !(lower.contains("(yes/no")
        || lower.contains("fingerprint")
        || lower.contains("continue connecting"))
}

fn breso_exe_for_askpass() -> String {
    std::env::current_exe()
        .ok()
        .map(|p| platform::strip_verbatim_prefix(&p.to_string_lossy()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Breso".to_string())
}

/// Configure `SSH_ASKPASS` environment variables using an explicit Keychain account identifier.
pub fn apply_ssh_askpass_account_cmd(cmd: &mut std::process::Command, account: &str) {
    cmd.env("SSH_ASKPASS", breso_exe_for_askpass());
    cmd.env("SSH_ASKPASS_REQUIRE", "force");
    cmd.env("DISPLAY", "breso:0");
    cmd.env(SSH_ASKPASS_ACCOUNT_ENV, account);
}

/// Configure `SSH_ASKPASS` environment variables on a standard `Command` when keychain auth is enabled.
pub fn apply_ssh_askpass_env_cmd(cmd: &mut std::process::Command, target: &WorkspaceTarget) {
    if let WorkspaceTarget::Ssh {
        use_keychain_password: true,
        ..
    } = target
    {
        if let Some(account) = target.keychain_account() {
            apply_ssh_askpass_account_cmd(cmd, &account);
        }
    }
}

/// Configure `SSH_ASKPASS` environment variables on a `portable_pty::CommandBuilder`.
pub fn apply_ssh_askpass_env_pty(cmd: &mut portable_pty::CommandBuilder, target: &WorkspaceTarget) {
    if let WorkspaceTarget::Ssh {
        use_keychain_password: true,
        ..
    } = target
    {
        if let Some(account) = target.keychain_account() {
            cmd.env("SSH_ASKPASS", breso_exe_for_askpass());
            cmd.env("SSH_ASKPASS_REQUIRE", "force");
            cmd.env("DISPLAY", "breso:0");
            cmd.env(SSH_ASKPASS_ACCOUNT_ENV, account);
        }
    }
}

/// Entry discovered read-only from the user's `~/.ssh/config`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshConfigHost {
    pub alias: String,
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
}

impl SshConfigHost {
    pub fn subtitle(&self) -> String {
        let mut parts = Vec::new();
        if let Some(ref u) = self.user {
            if let Some(ref h) = self.hostname {
                parts.push(format!("{u}@{h}"));
            } else {
                parts.push(u.clone());
            }
        } else if let Some(ref h) = self.hostname {
            parts.push(h.clone());
        }
        if let Some(p) = self.port {
            if p != 22 {
                parts.push(format!(":{p}"));
            }
        }
        parts.join("")
    }
}

/// Parsed SSH destination from flexible user input (`devbox`, `user@host`, `user@host:2222`,
/// or `ssh://user@host:2222/srv/app`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSshInput {
    pub host: String,
    pub port: Option<u16>,
    pub remote_path: String,
}

/// Parse user-provided SSH host + optional path fields cleanly.
pub fn parse_ssh_target_input(raw_host: &str, raw_path: &str) -> Result<ParsedSshInput, String> {
    let mut host_part = raw_host.trim().to_string();
    if host_part.is_empty() {
        return Err("SSH host is required (e.g. my-devbox or user@host)".to_string());
    }
    if host_part.contains('\n') || host_part.contains('\r') || host_part.contains('\0') {
        return Err("SSH host contains invalid control characters".to_string());
    }
    if host_part.starts_with('-') {
        return Err("SSH host cannot start with '-'".to_string());
    }

    let mut path_override: Option<String> = None;
    let mut port: Option<u16> = None;

    // Strip optional `ssh://` scheme and extract inline path if given
    if let Some(rest) = host_part
        .strip_prefix("ssh://")
        .or_else(|| host_part.strip_prefix("SSH://"))
        .map(str::to_string)
    {
        if let Some((authority, path_tail)) = rest.split_once('/') {
            let decoded_path = if path_tail.starts_with('~') {
                path_tail.to_string()
            } else {
                format!("/{path_tail}")
            };
            host_part = authority.trim().to_string();
            path_override = Some(decoded_path);
        } else {
            host_part = rest.trim().to_string();
        }
        if host_part.is_empty() {
            return Err("SSH host is required (e.g. my-devbox or user@host)".to_string());
        }
        if host_part.starts_with('-') {
            return Err("SSH host cannot start with '-'".to_string());
        }
    }

    // Support `user@host:2222` or `host:2222` (avoiding IPv6 brackets)
    if !host_part.starts_with('[') {
        if let Some((h, p_str)) = host_part.rsplit_once(':') {
            if !p_str.is_empty() && p_str.chars().all(|c| c.is_ascii_digit()) {
                if let Ok(parsed_port) = p_str.parse::<u16>() {
                    if parsed_port > 0 {
                        host_part = h.trim().to_string();
                        port = Some(parsed_port);
                    }
                }
            }
        }
    }

    if host_part.is_empty() || host_part.chars().any(char::is_whitespace) {
        return Err("SSH host must not contain spaces".to_string());
    }

    let cleaned_path = raw_path.trim();
    let final_path = if !cleaned_path.is_empty() {
        cleaned_path.to_string()
    } else if let Some(p) = path_override {
        p
    } else {
        "~".to_string()
    };

    if final_path.contains('\n') || final_path.contains('\r') || final_path.contains('\0') {
        return Err("Remote path contains invalid control characters".to_string());
    }

    Ok(ParsedSshInput {
        host: host_part,
        port,
        remote_path: final_path,
    })
}

/// Read-only parser for the user's `~/.ssh/config` (and 1-level `Include` directives).
/// Strictly inspects Host aliases, HostName, User, and Port — never reads private keys or credentials.
pub fn parse_ssh_config_hosts() -> Vec<SshConfigHost> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let ssh_dir = home.join(".ssh");
    let config_path = ssh_dir.join("config");
    let Ok(content) = fs::read_to_string(&config_path) else {
        return Vec::new();
    };
    let mut hosts = Vec::new();
    let mut seen = HashSet::new();
    parse_ssh_config_text(&content, Some(&ssh_dir), 0, &mut seen, &mut hosts);
    hosts
}

fn parse_ssh_config_text(
    content: &str,
    ssh_dir: Option<&Path>,
    depth: usize,
    seen: &mut HashSet<String>,
    out: &mut Vec<SshConfigHost>,
) {
    let mut current_indices: Vec<usize> = Vec::new();

    for raw_line in content.lines() {
        let line = strip_ssh_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, val)) = split_ssh_kv(line) else {
            continue;
        };
        let key_lower = key.to_ascii_lowercase();
        let val = val.trim().trim_matches('"');

        match key_lower.as_str() {
            "include" if depth < 1 => {
                if let Some(dir) = ssh_dir {
                    for pattern in val.split_whitespace() {
                        for path in resolve_ssh_include_paths(dir, pattern) {
                            if let Ok(inc_text) = fs::read_to_string(&path) {
                                parse_ssh_config_text(&inc_text, ssh_dir, depth + 1, seen, out);
                            }
                        }
                    }
                }
            }
            "match" => {
                current_indices.clear();
            }
            "host" => {
                current_indices.clear();
                for token in val.split_whitespace() {
                    if token.is_empty()
                        || token.contains('*')
                        || token.contains('?')
                        || token.starts_with('!')
                    {
                        continue;
                    }
                    if seen.insert(token.to_string()) {
                        let idx = out.len();
                        out.push(SshConfigHost {
                            alias: token.to_string(),
                            hostname: None,
                            user: None,
                            port: None,
                        });
                        current_indices.push(idx);
                    }
                }
            }
            "hostname" => {
                for &idx in &current_indices {
                    if out[idx].hostname.is_none() && !val.is_empty() {
                        out[idx].hostname = Some(val.to_string());
                    }
                }
            }
            "user" => {
                for &idx in &current_indices {
                    if out[idx].user.is_none() && !val.is_empty() {
                        out[idx].user = Some(val.to_string());
                    }
                }
            }
            "port" => {
                if let Ok(p) = val.parse::<u16>() {
                    for &idx in &current_indices {
                        if out[idx].port.is_none() {
                            out[idx].port = Some(p);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn strip_ssh_comment(line: &str) -> &str {
    match line.find('#') {
        Some(idx) => &line[..idx],
        None => line,
    }
}

fn split_ssh_kv(line: &str) -> Option<(&str, &str)> {
    let mut split_at = None;
    for (idx, ch) in line.char_indices() {
        if ch.is_whitespace() || ch == '=' {
            split_at = Some(idx);
            break;
        }
    }
    let idx = split_at?;
    let key = &line[..idx];
    let rest = line[idx..].trim_start_matches(|c: char| c.is_whitespace() || c == '=');
    Some((key, rest))
}

fn resolve_ssh_include_paths(ssh_dir: &Path, pattern: &str) -> Vec<PathBuf> {
    let expanded = if let Some(rest) = pattern.strip_prefix("~/") {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(rest)
    } else if Path::new(pattern).is_absolute() {
        PathBuf::from(pattern)
    } else {
        ssh_dir.join(pattern)
    };

    let s = expanded.to_string_lossy();
    if let Some((dir_part, file_glob)) = s.rsplit_once(['/', '\\']) {
        if file_glob.contains('*') {
            let mut matches = Vec::new();
            let prefix = file_glob.split('*').next().unwrap_or("");
            let suffix = file_glob.rsplit('*').next().unwrap_or("");
            if let Ok(entries) = fs::read_dir(dir_part) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_file() {
                        let name = entry.file_name().to_string_lossy().to_string();
                        if name.starts_with(prefix) && name.ends_with(suffix) {
                            matches.push(p);
                        }
                    }
                }
            }
            matches.sort();
            return matches;
        }
    }

    if expanded.is_file() {
        vec![expanded]
    } else {
        Vec::new()
    }
}

/// Short, user-private Unix ControlPath socket path (stays well under macOS's 104-byte AF_UNIX limit).
#[cfg(unix)]
pub fn ssh_control_socket_path(host: &str, port: Option<u16>) -> Option<PathBuf> {
    let dir = platform::runtime_dir().join("ssh");
    if platform::ensure_private_dir(&dir).is_err() {
        return None;
    }
    let key = format!("{}:{}", host, port.unwrap_or(22));
    // Compact FNV-1a 64-bit hash so path length is always short & deterministic
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in key.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    Some(dir.join(format!("c-{hash:016x}.sock")))
}

#[cfg(not(unix))]
pub fn ssh_control_socket_path(_host: &str, _port: Option<u16>) -> Option<PathBuf> {
    None
}

/// Shared OpenSSH CLI arguments used across interactive PTY sessions and non-interactive inspection.
pub fn build_ssh_base_args(
    target: &WorkspaceTarget,
    batch_mode: bool,
    enable_control_master: bool,
) -> Vec<String> {
    let WorkspaceTarget::Ssh {
        host,
        port,
        identity_file,
        use_keychain_password,
        ..
    } = target
    else {
        return Vec::new();
    };

    let mut args = Vec::new();
    if let Some(p) = port {
        args.push("-p".to_string());
        args.push(p.to_string());
    }
    if let Some(id_path) = identity_file
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("-i".to_string());
        args.push(id_path.to_string());
        args.push("-o".to_string());
        args.push("IdentitiesOnly=yes".to_string());
    }
    if batch_mode {
        if *use_keychain_password {
            // `BatchMode=yes` disables SSH_ASKPASS in OpenSSH; use `BatchMode=no` +
            // `NumberOfPasswordPrompts=1` + `Stdio::null()` + `SSH_ASKPASS_REQUIRE=force`
            // so keychain auth runs non-interactively once and never hangs.
            args.push("-o".to_string());
            args.push("BatchMode=no".to_string());
            args.push("-o".to_string());
            args.push("NumberOfPasswordPrompts=1".to_string());
            args.push("-o".to_string());
            args.push("ConnectTimeout=5".to_string());
            args.push("-o".to_string());
            args.push("StrictHostKeyChecking=accept-new".to_string());
        } else {
            args.push("-o".to_string());
            args.push("BatchMode=yes".to_string());
            args.push("-o".to_string());
            args.push("ConnectTimeout=4".to_string());
        }
    } else {
        args.push("-o".to_string());
        args.push("ServerAliveInterval=30".to_string());
        args.push("-o".to_string());
        args.push("ServerAliveCountMax=3".to_string());
        args.push("-o".to_string());
        args.push("StrictHostKeyChecking=accept-new".to_string());
    }
    if enable_control_master {
        if let Some(sock) = ssh_control_socket_path(host, *port) {
            args.push("-o".to_string());
            args.push("ControlMaster=auto".to_string());
            args.push("-o".to_string());
            args.push(format!("ControlPath={}", sock.display()));
            args.push("-o".to_string());
            args.push("ControlPersist=1800".to_string());
        }
    }
    args
}

/// Human-readable SSH command for "Copy SSH Command" and external terminal handoff.
pub fn build_ssh_display_command(target: &WorkspaceTarget) -> Option<String> {
    let WorkspaceTarget::Ssh {
        host,
        port,
        remote_path,
        identity_file,
        ..
    } = target
    else {
        return None;
    };
    let mut parts = vec!["ssh".to_string(), "-t".to_string()];
    if let Some(p) = port {
        parts.push("-p".to_string());
        parts.push(p.to_string());
    }
    if let Some(id_path) = identity_file
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push("-i".to_string());
        parts.push(posix_single_quote(id_path));
    }
    parts.push(host.clone());
    let path = remote_path.trim();
    if !path.is_empty() && path != "~" {
        let cd_expr = format!(
            "cd {} && exec \"${{SHELL:-/bin/sh}}\" -l",
            posix_cd_arg(path)
        );
        parts.push(posix_single_quote(&cd_expr));
    }
    Some(parts.join(" "))
}

/// Safely quote an arbitrary POSIX shell argument with single quotes.
pub fn posix_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

/// Quote a remote path for `cd` while preserving leading `~` tilde expansion (`~/code/app`).
pub fn posix_cd_arg(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed == "~" {
        "$HOME".to_string()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        format!("\"$HOME\"/{}", posix_single_quote(rest))
    } else {
        posix_single_quote(trimmed)
    }
}

/// Derive a deterministic per-session high loopback port (42000..57999) for `-R` forwarding.
pub fn derive_remote_forward_port(session_id: &str, salt: u64) -> u16 {
    let mut hash: u64 = 0xcbf29ce484222325 ^ salt;
    for b in session_id.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    42_000 + (hash % 16_000) as u16
}

fn run_ssh_batch(target: &WorkspaceTarget, remote_script: &str) -> Result<String, String> {
    let WorkspaceTarget::Ssh { host, .. } = target else {
        return Err("Not an SSH target".to_string());
    };
    let mut cmd = platform::background_command("ssh");
    cmd.stdin(Stdio::null());
    for arg in build_ssh_base_args(target, true, true) {
        cmd.arg(arg);
    }
    apply_ssh_askpass_env_cmd(&mut cmd, target);
    cmd.arg("-T").arg(host).arg(remote_script);

    let output = cmd
        .output()
        .map_err(|e| format!("Failed invoking ssh: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("ssh exited with status {}", output.status)
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Single round-trip, non-interactive probe of which configured CLI agents are installed
/// on a remote SSH host (`BatchMode=yes`, `ConnectTimeout=4`, reusing Unix `ControlMaster`).
pub fn probe_remote_agents(
    target: &WorkspaceTarget,
    agents: &[AgentPreset],
) -> Result<Vec<DetectedAgent>, String> {
    if !target.is_ssh() {
        return Ok(Vec::new());
    }

    let mut checks = String::from(
        "export PATH=\"$HOME/.local/bin:$HOME/.cargo/bin:$HOME/.npm-global/bin:$HOME/bin:/usr/local/bin:$PATH\"; ",
    );
    for agent in agents {
        let cmd = agent.command.trim();
        if cmd.is_empty() || agent.id == "shell" {
            continue;
        }
        let q_cmd = posix_single_quote(cmd);
        let q_id = posix_single_quote(&agent.id);
        checks.push_str(&format!(
            "if p=\"$(command -v {q_cmd} 2>/dev/null)\"; then printf '__BRESO_AGENT__=%s\\t%s\\n' {q_id} \"$p\"; fi; "
        ));
    }

    // Wrap in remote login shell so nvm/pyenv/cargo/profile PATH additions are discovered
    let script = format!(
        "\"${{SHELL:-/bin/sh}}\" -lc {} 2>/dev/null || sh -lc {}",
        posix_single_quote(&checks),
        posix_single_quote(&checks)
    );
    let stdout = run_ssh_batch(target, &script)?;
    Ok(parse_remote_agent_probe_output(&stdout, agents))
}

fn parse_remote_agent_probe_output(stdout: &str, agents: &[AgentPreset]) -> Vec<DetectedAgent> {
    let mut found: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("__BRESO_AGENT__=") {
            if let Some((id, path)) = rest.split_once('\t') {
                let id = id.trim();
                let path = path.trim();
                if !id.is_empty() && !path.is_empty() {
                    found.insert(id.to_string(), path.to_string());
                }
            }
        }
    }

    agents
        .iter()
        .map(|a| {
            if a.id == "shell" || a.command.trim().is_empty() {
                DetectedAgent {
                    id: a.id.clone(),
                    available: true,
                    resolved_path: None,
                }
            } else if let Some(path) = found.get(&a.id) {
                DetectedAgent {
                    id: a.id.clone(),
                    available: true,
                    resolved_path: Some(path.clone()),
                }
            } else {
                DetectedAgent {
                    id: a.id.clone(),
                    available: false,
                    resolved_path: None,
                }
            }
        })
        .collect()
}

/// On-demand remote Git status inspection returning `(branch, WorkspaceFileActivity)`.
pub fn read_remote_workspace_activity(
    target: &WorkspaceTarget,
) -> Result<(Option<String>, WorkspaceFileActivity), String> {
    let WorkspaceTarget::Ssh { remote_path, .. } = target else {
        return Ok((None, WorkspaceFileActivity::default()));
    };

    let script = format!(
        "cd {} 2>/dev/null || exit 2; \
         if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then \
           printf '__BRESO_GIT__=1\\n'; \
           printf '__BRESO_BRANCH__=%s\\n' \"$(git rev-parse --abbrev-ref HEAD 2>/dev/null)\"; \
           git status --porcelain=v1 -uall 2>/dev/null; \
         else \
           printf '__BRESO_GIT__=0\\n'; \
         fi",
        posix_cd_arg(remote_path)
    );
    let stdout = run_ssh_batch(target, &script)?;
    Ok(parse_remote_activity_output(&stdout, remote_path))
}

fn parse_remote_activity_output(
    stdout: &str,
    remote_root: &str,
) -> (Option<String>, WorkspaceFileActivity) {
    let mut is_git = false;
    let mut branch = None;
    let mut git_changes = Vec::new();
    let root_trim = remote_root.trim_end_matches('/');

    for line in stdout.lines() {
        if let Some(v) = line.strip_prefix("__BRESO_GIT__=") {
            is_git = v.trim() == "1";
            continue;
        }
        if let Some(v) = line.strip_prefix("__BRESO_BRANCH__=") {
            let b = v.trim();
            if !b.is_empty() {
                branch = Some(b.to_string());
            }
            continue;
        }
        if line.len() < 4 {
            continue;
        }
        let code = &line[..2];
        let raw_path = line[3..].trim();
        if raw_path.is_empty() {
            continue;
        }
        let rel = if let Some((_, after)) = raw_path.rsplit_once(" -> ") {
            after.trim_matches('"').to_string()
        } else {
            raw_path.trim_matches('"').to_string()
        };
        let kind = if code == "??" || code.contains('A') {
            ChangeKind::Added
        } else if code.contains('D') {
            ChangeKind::Deleted
        } else if code.contains('R') {
            ChangeKind::Renamed
        } else {
            ChangeKind::Modified
        };
        let (dir_part, filename) = match rel.rsplit_once('/') {
            Some((d, f)) => (d.to_string(), f.to_string()),
            None => (String::new(), rel.clone()),
        };
        let abs_path = if root_trim.is_empty() || root_trim == "~" {
            format!("~/{rel}")
        } else {
            format!("{root_trim}/{rel}")
        };
        git_changes.push(GitFileChange {
            status: code.trim().to_string(),
            kind,
            rel_path: rel,
            filename,
            dir_part,
            abs_path,
            mtime_secs: 0,
        });
    }

    (
        branch,
        WorkspaceFileActivity {
            is_git_repo: is_git,
            // Remote sessions cannot run local fs mtime scans; surface Git changes directly in `This Session`
            // while keeping `git_changes` populated so clicking any item opens remote Red/Green Diff!
            session_fs_files: git_changes.clone(),
            git_changes,
            recent_folder_files: Vec::new(),
        },
    )
}

/// Reject absolute paths, backslashes, NUL/control characters, and `..` traversal segments.
pub fn is_safe_remote_rel_path(rel_path: &str) -> bool {
    if rel_path.is_empty()
        || rel_path.starts_with('/')
        || rel_path.contains('\0')
        || rel_path.contains('\n')
        || rel_path.contains('\r')
        || rel_path.contains('\\')
    {
        return false;
    }
    !rel_path
        .split('/')
        .any(|seg| seg.is_empty() || seg == "." || seg == "..")
}

/// On-demand remote unified Git diff for a single file (reuses built-in FileDiffPreview modal).
pub fn read_remote_git_file_diff(
    target: &WorkspaceTarget,
    rel_path: &str,
    abs_path: &str,
    kind: ChangeKind,
) -> Result<FileDiffPreview, String> {
    let WorkspaceTarget::Ssh { remote_path, .. } = target else {
        return Err("Not an SSH project".to_string());
    };
    if !is_safe_remote_rel_path(rel_path) {
        return Err("Access restricted to workspace files".to_string());
    }

    let quoted_rel = posix_single_quote(rel_path);
    let script = if kind == ChangeKind::Added {
        format!(
            "root=$(cd {root} 2>/dev/null && pwd -P) || exit 3; \
             cd \"$root\" 2>/dev/null || exit 3; \
             git diff --no-color -- {rel} 2>/dev/null; \
             if [ -z \"$(git diff -- {rel} 2>/dev/null)\" ] && [ -f {rel} ] && [ ! -L {rel} ]; then \
               fdir=$(cd \"$(dirname \"$root\"/{rel})\" 2>/dev/null && pwd -P) || exit 3; \
               if [ \"$root\" != \"/\" ]; then \
                 case \"$fdir\" in \"$root\"|\"$root\"/*) ;; *) exit 3 ;; esac; \
               fi; \
               base=$(basename {rel}); \
               cd \"$fdir\" 2>/dev/null || exit 3; \
               if [ -f \"./$base\" ] && [ ! -L \"./$base\" ]; then \
                 printf '__BRESO_UNTRACKED__\\n'; head -c 65536 -- \"./$base\"; \
               fi; \
             fi",
            root = posix_cd_arg(remote_path),
            rel = quoted_rel,
        )
    } else {
        format!(
            "cd {} 2>/dev/null && (git diff --no-color HEAD -- {} 2>/dev/null || git diff --no-color -- {} 2>/dev/null)",
            posix_cd_arg(remote_path),
            quoted_rel,
            quoted_rel
        )
    };

    let stdout = run_ssh_batch(target, &script)?;
    let name = rel_path.rsplit('/').next().unwrap_or(rel_path).to_string();

    if let Some(rest) = stdout.strip_prefix("__BRESO_UNTRACKED__\n") {
        let mut lines = Vec::new();
        let mut additions = 0usize;
        let mut truncated = false;
        lines.push(DiffLine {
            kind: DiffLineKind::Header,
            text: format!("new remote file: {rel_path}"),
        });
        for line in rest.lines() {
            if lines.len() >= MAX_DIFF_LINES {
                truncated = true;
                break;
            }
            additions += 1;
            lines.push(DiffLine {
                kind: DiffLineKind::Added,
                text: format!("+{line}"),
            });
        }
        return Ok(FileDiffPreview {
            rel_path: rel_path.to_string(),
            abs_path: abs_path.to_string(),
            name,
            kind,
            additions,
            deletions: 0,
            lines,
            truncated,
        });
    }

    let mut lines = Vec::new();
    let mut additions = 0usize;
    let mut deletions = 0usize;
    let mut truncated = false;
    for raw in stdout.lines() {
        if lines.len() >= MAX_DIFF_LINES {
            truncated = true;
            break;
        }
        let line_kind = if raw.starts_with("+++")
            || raw.starts_with("---")
            || raw.starts_with("diff ")
            || raw.starts_with("index ")
        {
            DiffLineKind::Header
        } else if raw.starts_with("@@") {
            DiffLineKind::Hunk
        } else if raw.starts_with('+') {
            additions += 1;
            DiffLineKind::Added
        } else if raw.starts_with('-') {
            deletions += 1;
            DiffLineKind::Removed
        } else {
            DiffLineKind::Context
        };
        lines.push(DiffLine {
            kind: line_kind,
            text: raw.to_string(),
        });
    }

    if lines.is_empty() {
        lines.push(DiffLine {
            kind: DiffLineKind::Header,
            text: "No textual diff output (binary or staged/unchanged file).".to_string(),
        });
    }

    Ok(FileDiffPreview {
        rel_path: rel_path.to_string(),
        abs_path: abs_path.to_string(),
        name,
        kind,
        additions,
        deletions,
        lines,
        truncated,
    })
}

/// On-demand remote directory listing (reuses `DirEntryInfo` for the right-hand Files tab).
pub fn list_remote_directory(
    target: &WorkspaceTarget,
    dir_path: &str,
) -> Result<Vec<DirEntryInfo>, String> {
    if !target.is_ssh() {
        return Ok(Vec::new());
    }
    let script = format!("cd {} 2>/dev/null && ls -1Ap", posix_cd_arg(dir_path));
    let stdout = run_ssh_batch(target, &script)?;
    let base = dir_path.trim_end_matches('/');

    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for line in stdout.lines() {
        let raw = line.trim();
        if raw.is_empty() || raw == "." || raw == ".." {
            continue;
        }
        let is_dir = raw.ends_with('/');
        let name = raw.trim_end_matches('/').to_string();
        if matches!(
            name.as_str(),
            ".git" | "node_modules" | "target" | ".next" | "__pycache__" | ".venv"
        ) {
            continue;
        }
        let full = if base.is_empty() {
            name.clone()
        } else {
            format!("{base}/{name}")
        };
        let entry = DirEntryInfo {
            name,
            path: full,
            is_dir,
        };
        if is_dir {
            dirs.push(entry);
        } else {
            files.push(entry);
        }
    }
    dirs.sort_by_key(|a| a.name.to_lowercase());
    files.sort_by_key(|a| a.name.to_lowercase());
    dirs.extend(files);
    Ok(dirs)
}

/// On-demand remote file preview scoped strictly to the project's `remote_path`
/// (resolves symlinks and rejects paths escaping the workspace root).
pub fn read_remote_file_preview_scoped(
    target: &WorkspaceTarget,
    file_path: &str,
) -> Result<FilePreview, String> {
    let WorkspaceTarget::Ssh {
        host, remote_path, ..
    } = target
    else {
        return Err("Not an SSH project".to_string());
    };
    if file_path.is_empty()
        || file_path.contains('\0')
        || file_path.contains('\n')
        || file_path.contains('\r')
    {
        return Err("Access restricted to workspace files".to_string());
    }
    let quoted_root = posix_cd_arg(remote_path);
    let quoted_file = posix_cd_arg(file_path);
    let script = format!(
        "root=$(cd {quoted_root} 2>/dev/null && pwd -P) || exit 3; \
         f={quoted_file}; \
         case \"$f\" in /*) cand=\"$f\" ;; *) cand=\"$root/$f\" ;; esac; \
         if [ ! -f \"$cand\" ]; then exit 2; fi; \
         fdir=$(cd \"$(dirname \"$cand\")\" 2>/dev/null && pwd -P) || exit 3; \
         if [ \"$root\" != \"/\" ]; then \
           case \"$fdir\" in \"$root\"|\"$root\"/*) ;; *) exit 3 ;; esac; \
         fi; \
         base=$(basename \"$cand\"); \
         cd \"$fdir\" 2>/dev/null || exit 3; \
         if [ ! -f \"./$base\" ] || [ -L \"./$base\" ]; then exit 3; fi; \
         sz=$(wc -c < \"./$base\" 2>/dev/null | tr -d ' '); \
         printf '__BRESO_SIZE__=%s\\n' \"$sz\"; \
         head -c {} -- \"./$base\"",
        MAX_REMOTE_PREVIEW_BYTES + 1
    );
    let stdout = run_ssh_batch(target, &script)?;
    let (size_line, body) = stdout
        .split_once('\n')
        .unwrap_or(("__BRESO_SIZE__=0", stdout.as_str()));
    let total_bytes = size_line
        .strip_prefix("__BRESO_SIZE__=")
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(body.len() as u64);
    let truncated = body.len() > MAX_REMOTE_PREVIEW_BYTES;
    let content = if truncated {
        let mut end = MAX_REMOTE_PREVIEW_BYTES;
        while end > 0 && !body.is_char_boundary(end) {
            end -= 1;
        }
        body[..end].to_string()
    } else {
        body.to_string()
    };
    let name = file_path
        .rsplit('/')
        .next()
        .unwrap_or(file_path)
        .to_string();
    Ok(FilePreview {
        name,
        path: format!("{host}:{file_path}"),
        content,
        total_bytes,
        truncated,
    })
}

/// On-demand remote file preview (strictly capped at 64 KiB).
pub fn read_remote_file_preview(
    target: &WorkspaceTarget,
    file_path: &str,
) -> Result<FilePreview, String> {
    let WorkspaceTarget::Ssh { host, .. } = target else {
        return Err("Not an SSH project".to_string());
    };
    let quoted = posix_cd_arg(file_path);
    let script = format!(
        "f={quoted}; if [ ! -f \"$f\" ]; then exit 2; fi; \
         sz=$(wc -c < \"$f\" 2>/dev/null | tr -d ' '); \
         printf '__BRESO_SIZE__=%s\\n' \"$sz\"; \
         head -c {} \"$f\"",
        MAX_REMOTE_PREVIEW_BYTES + 1
    );
    let stdout = run_ssh_batch(target, &script)?;
    let (size_line, body) = stdout
        .split_once('\n')
        .unwrap_or(("__BRESO_SIZE__=0", stdout.as_str()));
    let total_bytes = size_line
        .strip_prefix("__BRESO_SIZE__=")
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(body.len() as u64);
    let truncated = body.len() > MAX_REMOTE_PREVIEW_BYTES;
    let content = if truncated {
        let mut end = MAX_REMOTE_PREVIEW_BYTES;
        while end > 0 && !body.is_char_boundary(end) {
            end -= 1;
        }
        body[..end].to_string()
    } else {
        body.to_string()
    };
    let name = file_path
        .rsplit('/')
        .next()
        .unwrap_or(file_path)
        .to_string();
    Ok(FilePreview {
        path: format!("{host}:{file_path}"),
        name,
        content,
        truncated,
        total_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ssh_config_aliases_and_ignores_wildcards() {
        let sample = r#"
# Global defaults
Host *
    ServerAliveInterval 60

Host gpu-box dev-a100
    HostName 10.20.30.40
    User ubuntu
    Port 2222

Host !blocked prod-bastion
    HostName bastion.internal
    User ops
"#;
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        parse_ssh_config_text(sample, None, 0, &mut seen, &mut out);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].alias, "gpu-box");
        assert_eq!(out[0].hostname.as_deref(), Some("10.20.30.40"));
        assert_eq!(out[0].user.as_deref(), Some("ubuntu"));
        assert_eq!(out[0].port, Some(2222));
        assert_eq!(out[1].alias, "dev-a100");
        assert_eq!(out[2].alias, "prod-bastion");
        assert_eq!(out[2].subtitle(), "ops@bastion.internal");
    }

    #[test]
    fn parses_flexible_ssh_host_and_uri_inputs() {
        let a = parse_ssh_target_input("gpu-box", "~/work/api").unwrap();
        assert_eq!(a.host, "gpu-box");
        assert_eq!(a.port, None);
        assert_eq!(a.remote_path, "~/work/api");

        let b = parse_ssh_target_input("ubuntu@10.0.1.5:2222", "").unwrap();
        assert_eq!(b.host, "ubuntu@10.0.1.5");
        assert_eq!(b.port, Some(2222));
        assert_eq!(b.remote_path, "~");

        let c = parse_ssh_target_input("ssh://dev@box.local:2200/srv/app", "").unwrap();
        assert_eq!(c.host, "dev@box.local");
        assert_eq!(c.port, Some(2200));
        assert_eq!(c.remote_path, "/srv/app");

        assert!(parse_ssh_target_input("-oProxyCommand=evil", "~").is_err());
        assert!(parse_ssh_target_input("host with spaces", "~").is_err());
    }

    #[test]
    fn parses_remote_git_activity_cleanly() {
        let sample = "\
__BRESO_GIT__=1
__BRESO_BRANCH__=feat/ssh-support
 M src/main.rs
?? docs/notes.md
R  old.rs -> src/new.rs
";
        let (branch, act) = parse_remote_activity_output(sample, "/srv/app");
        assert_eq!(branch.as_deref(), Some("feat/ssh-support"));
        assert!(act.is_git_repo);
        assert_eq!(act.git_changes.len(), 3);
        assert_eq!(act.git_changes[0].kind, ChangeKind::Modified);
        assert_eq!(act.git_changes[0].abs_path, "/srv/app/src/main.rs");
        assert_eq!(act.git_changes[1].kind, ChangeKind::Added);
        assert_eq!(act.git_changes[2].rel_path, "src/new.rs");
        assert_eq!(act.git_changes[2].kind, ChangeKind::Renamed);
    }

    #[test]
    fn quotes_tilde_and_special_remote_paths_safely() {
        assert_eq!(posix_cd_arg("~"), "$HOME");
        assert_eq!(posix_cd_arg("~/code/my app"), "\"$HOME\"/'code/my app'");
        assert_eq!(posix_cd_arg("/srv/o'reilly"), "'/srv/o'\"'\"'reilly'");
    }

    #[test]
    fn parses_remote_agent_probe_output_cleanly() {
        let presets = crate::models::default_agent_presets();
        let sample = "\
__BRESO_AGENT__=claude\t/home/ubuntu/.local/bin/claude
__BRESO_AGENT__=codex\t/usr/local/bin/codex
";
        let detected = parse_remote_agent_probe_output(sample, &presets);
        assert!(detected.iter().any(|d| d.id == "claude"
            && d.available
            && d.resolved_path.as_deref() == Some("/home/ubuntu/.local/bin/claude")));
        assert!(detected.iter().any(|d| d.id == "codex" && d.available));
        assert!(detected.iter().any(|d| d.id == "shell" && d.available));
        assert!(detected.iter().any(|d| d.id == "pi" && !d.available));
    }

    #[test]
    fn askpass_guard_accepts_passwords_and_rejects_host_key_prompts() {
        assert!(should_answer_askpass_prompt("ubuntu@10.0.1.5's password: "));
        assert!(should_answer_askpass_prompt(
            "Enter passphrase for key '/Users/me/.ssh/id_ed25519': "
        ));
        assert!(!should_answer_askpass_prompt(
            "Are you sure you want to continue connecting (yes/no/[fingerprint])?"
        ));
        assert!(!should_answer_askpass_prompt(
            "ED25519 key fingerprint is SHA256:abc"
        ));
    }

    #[test]
    fn builds_ssh_args_with_identity_file_and_keychain_askpass_mode() {
        let target = WorkspaceTarget::Ssh {
            host: "ubuntu@10.0.1.5".into(),
            port: Some(2222),
            remote_path: "~/app".into(),
            identity_file: Some("/Users/me/.ssh/ecs.pem".into()),
            use_keychain_password: true,
            use_tmux: true,
            forward_proxy: true,
        };
        let batch_args = build_ssh_base_args(&target, true, false);
        assert!(batch_args.contains(&"-i".to_string()));
        assert!(batch_args.contains(&"/Users/me/.ssh/ecs.pem".to_string()));
        assert!(batch_args.contains(&"IdentitiesOnly=yes".to_string()));
        assert!(batch_args.contains(&"BatchMode=no".to_string()));
        assert!(batch_args.contains(&"NumberOfPasswordPrompts=1".to_string()));
    }

    #[test]
    fn rejects_remote_diff_path_traversal_and_absolute_paths() {
        assert!(is_safe_remote_rel_path("src/main.rs"));
        assert!(is_safe_remote_rel_path("README.md"));
        assert!(!is_safe_remote_rel_path(""));
        assert!(!is_safe_remote_rel_path("/etc/passwd"));
        assert!(!is_safe_remote_rel_path("../secret"));
        assert!(!is_safe_remote_rel_path("src/../../secret"));
        assert!(!is_safe_remote_rel_path("src\\main.rs"));
        assert!(!is_safe_remote_rel_path("a\nb"));
        assert!(!is_safe_remote_rel_path("a\0b"));
    }
}
