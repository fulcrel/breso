use crate::models::{AgentPreset, ExternalTerminalKind, ProxyMode, WorkspaceTarget};
use crate::platform;
use crate::pty_shell::{ps_quote, shell_quote};
use crate::remote_ssh;
use std::path::PathBuf;
use std::process::Command;

pub struct ExternalLaunchParams<'a> {
    pub terminal: &'a ExternalTerminalKind,
    pub custom_template: Option<&'a str>,
    pub cwd: &'a str,
    pub target: &'a WorkspaceTarget,
    pub agent: &'a AgentPreset,
    pub proxy_mode: &'a ProxyMode,
    /// Real upstream proxy URL (e.g. `http://127.0.0.1:7897` or `socks5://...`), independent of Breso's lifecycle
    pub upstream_proxy_url: Option<&'a str>,
    pub no_proxy_rules: &'a [String],
    pub ca_cert_path: Option<&'a str>,
}

/// Launches the given project + agent + proxy configuration in the user's chosen local terminal.
pub fn open_in_external_terminal(params: &ExternalLaunchParams<'_>) -> Result<(), String> {
    let shell_cmd = if params.target.is_ssh() {
        build_ssh_external_command(params.target, params.agent)
    } else {
        build_launch_command(
            params.cwd,
            params.agent,
            params.proxy_mode,
            params.upstream_proxy_url,
            params.no_proxy_rules,
            params.ca_cert_path,
        )
    };

    match params.terminal {
        ExternalTerminalKind::Iterm2 => launch_iterm2(&shell_cmd),
        ExternalTerminalKind::TerminalApp => launch_terminal_app(&shell_cmd),
        ExternalTerminalKind::Ghostty => launch_ghostty(
            if params.target.is_ssh() {
                "."
            } else {
                params.cwd
            },
            &shell_cmd,
        ),
        ExternalTerminalKind::WindowsTerminal => launch_windows_terminal(params),
        ExternalTerminalKind::PowerShell => launch_powershell_window(params),
        ExternalTerminalKind::Wsl => launch_wsl_window(params, &shell_cmd),
        ExternalTerminalKind::Custom => launch_custom(params, &shell_cmd),
    }
}

fn build_ssh_external_command(target: &WorkspaceTarget, agent: &AgentPreset) -> String {
    let WorkspaceTarget::Ssh {
        host,
        port,
        remote_path,
        identity_file,
        ..
    } = target
    else {
        return String::new();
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
        parts.push(remote_ssh::posix_single_quote(id_path));
        parts.push("-o".to_string());
        parts.push("IdentitiesOnly=yes".to_string());
    }
    parts.push(host.clone());

    let mut remote = format!("cd {}", remote_ssh::posix_cd_arg(remote_path));
    if !agent.command.trim().is_empty() {
        let mut cmd_parts = vec![agent.command.trim().to_string()];
        for arg in &agent.args {
            cmd_parts.push(remote_ssh::posix_single_quote(arg));
        }
        remote.push_str(&format!(
            " && {}; exec \"${{SHELL:-/bin/sh}}\" -l",
            cmd_parts.join(" ")
        ));
    } else {
        remote.push_str(" && exec \"${SHELL:-/bin/sh}\" -l");
    }
    parts.push(remote_ssh::posix_single_quote(&remote));
    parts.join(" ")
}

fn launch_custom(params: &ExternalLaunchParams<'_>, shell_cmd: &str) -> Result<(), String> {
    let tpl = params
        .custom_template
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| "Custom terminal command template is not configured".to_string())?;

    if cfg!(windows) {
        let rendered = tpl
            .replace("{cwd}", &ps_quote(params.cwd))
            .replace("{command}", &ps_quote(shell_cmd));
        let shell = platform::default_shell();
        Command::new(shell)
            .args(["-NoLogo", "-Command", &rendered])
            .spawn()
            .map_err(|e| format!("Failed launching custom terminal: {e}"))?;
    } else {
        let rendered = tpl
            .replace("{cwd}", &shell_quote(params.cwd))
            .replace("{command}", &shell_quote(shell_cmd));
        Command::new("/bin/zsh")
            .args(["-lc", &rendered])
            .spawn()
            .map_err(|e| format!("Failed launching custom terminal: {e}"))?;
    }
    Ok(())
}

pub fn build_launch_command(
    cwd: &str,
    agent: &AgentPreset,
    proxy_mode: &ProxyMode,
    upstream_proxy_url: Option<&str>,
    no_proxy_rules: &[String],
    ca_cert_path: Option<&str>,
) -> String {
    let mut parts: Vec<String> = vec![format!("cd {}", shell_quote(cwd))];

    match proxy_mode {
        ProxyMode::InheritShell => {}
        ProxyMode::Direct => {
            parts.push(
                "unset HTTP_PROXY HTTPS_PROXY ALL_PROXY http_proxy https_proxy all_proxy"
                    .to_string(),
            );
        }
        ProxyMode::SyncSystem | ProxyMode::Custom { .. } => {
            if let Some(raw_url) = upstream_proxy_url
                .map(str::trim)
                .filter(|u| !u.is_empty() && !u.eq_ignore_ascii_case("direct"))
            {
                let u = shell_quote(raw_url);
                let np = shell_quote(&no_proxy_rules.join(","));
                parts.push(format!(
                    "export HTTP_PROXY={u} HTTPS_PROXY={u} ALL_PROXY={u} http_proxy={u} https_proxy={u} all_proxy={u} NO_PROXY={np} no_proxy={np}"
                ));
            } else {
                parts.push(
                    "unset HTTP_PROXY HTTPS_PROXY ALL_PROXY http_proxy https_proxy all_proxy"
                        .to_string(),
                );
            }
        }
    }

    if let Some(ca) = ca_cert_path {
        if !ca.trim().is_empty() {
            let q = shell_quote(ca.trim());
            parts.push(format!(
                "export NODE_EXTRA_CA_CERTS={q} SSL_CERT_FILE={q} REQUESTS_CA_BUNDLE={q}"
            ));
        }
    }

    for (k, v) in &agent.custom_env {
        if is_valid_env_key(k) {
            parts.push(format!("export {k}={}", shell_quote(v)));
        }
    }

    let cmd_raw = agent.command.trim();
    if !cmd_raw.is_empty() {
        let is_simple_cmd = cmd_raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
        let mut cmd = if matches!(proxy_mode, ProxyMode::InheritShell) && is_simple_cmd {
            cmd_raw.to_string()
        } else if is_simple_cmd {
            format!("command {}", shell_quote(cmd_raw))
        } else {
            shell_quote(cmd_raw)
        };
        for arg in &agent.args {
            cmd.push(' ');
            cmd.push_str(&shell_quote(arg));
        }
        parts.push(cmd);
    }

    parts.join(" && ")
}

/// Builds a private UTF-8 BOM PowerShell launcher script so Windows Terminal (`wt.exe`) and
/// standalone PowerShell windows avoid `;` separator collisions, quote escaping bugs, and proxy
/// credentials leaking into process command lines.
pub fn build_windows_external_ps1(params: &ExternalLaunchParams<'_>) -> String {
    if params.target.is_ssh() {
        let ssh_cmd = build_ssh_external_command(params.target, params.agent);
        return format!("{ssh_cmd}\r\n");
    }
    let mut ps = format!(
        "Set-Location -LiteralPath {} -ErrorAction SilentlyContinue\r\n",
        ps_quote(params.cwd)
    );
    match params.proxy_mode {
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
                ps.push_str(&format!(
                    "Remove-Item Env:{k} -ErrorAction SilentlyContinue\r\n"
                ));
            }
        }
        ProxyMode::SyncSystem | ProxyMode::Custom { .. } => {
            if let Some(raw_url) = params
                .upstream_proxy_url
                .map(str::trim)
                .filter(|u| !u.is_empty() && !u.eq_ignore_ascii_case("direct"))
            {
                let u = ps_quote(raw_url);
                let np = ps_quote(&params.no_proxy_rules.join(","));
                for k in [
                    "HTTP_PROXY",
                    "HTTPS_PROXY",
                    "ALL_PROXY",
                    "http_proxy",
                    "https_proxy",
                    "all_proxy",
                ] {
                    ps.push_str(&format!("$env:{k} = {u}\r\n"));
                }
                ps.push_str(&format!("$env:NO_PROXY = {np}\r\n$env:no_proxy = {np}\r\n"));
            }
        }
    }
    if let Some(ca) = params.ca_cert_path {
        let trimmed = ca.trim();
        if !trimmed.is_empty() {
            let q = ps_quote(trimmed);
            ps.push_str(&format!(
                "$env:NODE_EXTRA_CA_CERTS = {q}\r\n$env:SSL_CERT_FILE = {q}\r\n$env:REQUESTS_CA_BUNDLE = {q}\r\n"
            ));
        }
    }
    for (k, v) in &params.agent.custom_env {
        if is_valid_env_key(k) {
            ps.push_str(&format!("$env:{k} = {}\r\n", ps_quote(v)));
        }
    }
    let cmd_raw = params.agent.command.trim();
    if !cmd_raw.is_empty() {
        let mut line = format!("& {}", ps_quote(cmd_raw));
        for a in &params.agent.args {
            line.push(' ');
            line.push_str(&ps_quote(a));
        }
        ps.push_str(&format!("{line}\r\n"));
    }
    ps
}

fn write_external_ps1(params: &ExternalLaunchParams<'_>) -> Result<PathBuf, String> {
    let dir = platform::runtime_dir().join("external");
    platform::ensure_private_dir(&dir)?;
    let path = dir.join(format!("launch-{}.ps1", uuid::Uuid::new_v4()));
    let script = build_windows_external_ps1(params);
    let mut bytes = Vec::with_capacity(3 + script.len());
    bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    bytes.extend_from_slice(script.as_bytes());
    platform::write_private_file(&path, &bytes)?;
    Ok(path)
}

fn preferred_windows_ps_exe() -> String {
    let path_env = std::env::var("PATH").unwrap_or_default();
    platform::resolve_binary_in_path("pwsh", &path_env)
        .or_else(|| platform::resolve_binary_in_path("powershell", &path_env))
        .unwrap_or_else(|| "powershell.exe".to_string())
}

fn launch_windows_terminal(params: &ExternalLaunchParams<'_>) -> Result<(), String> {
    let script = write_external_ps1(params)?;
    let ps_exe = preferred_windows_ps_exe();
    Command::new("wt.exe")
        .args([
            "new-tab",
            "-d",
            params.cwd,
            &ps_exe,
            "-NoLogo",
            "-NoExit",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            &platform::strip_verbatim_prefix(&script.to_string_lossy()),
        ])
        .spawn()
        .map_err(|e| format!("Failed launching Windows Terminal (wt.exe): {e}"))?;
    Ok(())
}

fn launch_powershell_window(params: &ExternalLaunchParams<'_>) -> Result<(), String> {
    let script = write_external_ps1(params)?;
    let ps_exe = preferred_windows_ps_exe();
    Command::new(ps_exe)
        .args([
            "-NoLogo",
            "-NoExit",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            &platform::strip_verbatim_prefix(&script.to_string_lossy()),
        ])
        .spawn()
        .map_err(|e| format!("Failed launching PowerShell: {e}"))?;
    Ok(())
}

fn launch_wsl_window(params: &ExternalLaunchParams<'_>, _shell_cmd: &str) -> Result<(), String> {
    let wsl_cwd = platform::windows_path_to_wsl(params.cwd);
    let wsl_cmd = build_launch_command(
        &wsl_cwd,
        params.agent,
        params.proxy_mode,
        params.upstream_proxy_url,
        params.no_proxy_rules,
        params.ca_cert_path,
    );
    let full = format!("{wsl_cmd}; exec ${{SHELL:-/bin/bash}} -il");
    let path_env = std::env::var("PATH").unwrap_or_default();
    if platform::resolve_binary_in_path("wt", &path_env).is_some() {
        Command::new("wt.exe")
            .args([
                "new-tab", "wsl.exe", "--cd", &wsl_cwd, "-e", "sh", "-lc", &full,
            ])
            .spawn()
            .map_err(|e| format!("Failed launching WSL in Windows Terminal: {e}"))?;
    } else {
        Command::new("wsl.exe")
            .args(["--cd", &wsl_cwd, "-e", "sh", "-lc", &full])
            .spawn()
            .map_err(|e| format!("Failed launching WSL: {e}"))?;
    }
    Ok(())
}

fn is_valid_env_key(k: &str) -> bool {
    !k.is_empty()
        && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !k.chars().next().unwrap().is_ascii_digit()
}

fn applescript_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\r', '\n'], " ")
}

fn launch_iterm2(shell_cmd: &str) -> Result<(), String> {
    let escaped = applescript_escape(&format!(" {shell_cmd}"));
    let script = format!(
        r#"
tell application "iTerm"
    if (count of windows) = 0 then
        create window with default profile
        tell current session of current window
            write text "{escaped}"
        end tell
    else
        tell current window
            create tab with default profile
            tell current session
                write text "{escaped}"
            end tell
        end tell
    end if
    activate
end tell
"#
    );

    let out = Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .output()
        .map_err(|e| format!("Failed invoking osascript for iTerm2: {e}"))?;

    if !out.status.success() {
        return Err(format!(
            "iTerm2 AppleScript failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

fn launch_terminal_app(shell_cmd: &str) -> Result<(), String> {
    let escaped = applescript_escape(&format!(" {shell_cmd}"));
    let script = format!(
        r#"
tell application "Terminal"
    activate
    do script "{escaped}"
end tell
"#
    );

    let out = Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .output()
        .map_err(|e| format!("Failed invoking osascript for Terminal.app: {e}"))?;

    if !out.status.success() {
        return Err(format!(
            "Terminal.app AppleScript failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

fn launch_ghostty(cwd: &str, shell_cmd: &str) -> Result<(), String> {
    let exec_cmd = format!("{shell_cmd}; exec /bin/zsh -il");
    #[cfg(target_os = "macos")]
    {
        Command::new("/usr/bin/open")
            .args([
                "-na",
                "Ghostty",
                "--args",
                &format!("--working-directory={cwd}"),
                "-e",
                "/bin/zsh",
                "-ilc",
                &exec_cmd,
            ])
            .spawn()
            .map_err(|e| format!("Failed launching Ghostty: {e}"))?;
    }
    #[cfg(not(target_os = "macos"))]
    {
        Command::new("ghostty")
            .args([
                &format!("--working-directory={cwd}"),
                "-e",
                "sh",
                "-lc",
                &exec_cmd,
            ])
            .spawn()
            .map_err(|e| format!("Failed launching Ghostty: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::AgentHookKind;
    use std::collections::HashMap;

    fn sample_agent() -> AgentPreset {
        AgentPreset {
            id: "agy".into(),
            name: "agy".into(),
            command: "agy".into(),
            args: vec![],
            resume_args: vec!["--continue".into()],
            pick_args: vec![],
            badge: Some("agy".into()),
            accent_color: None,
            hook_kind: AgentHookKind::OscOnly,
            hidden: false,
            popularity_rank: 4,
            install_command: None,
            docs_url: None,
            default_proxy_mode: None,
            custom_env: HashMap::new(),
            builtin: true,
        }
    }

    #[test]
    fn builds_direct_launch_command_with_unset() {
        let agent = sample_agent();
        let cmd = build_launch_command(
            "/Users/alice/workspace/demo",
            &agent,
            &ProxyMode::Direct,
            None,
            &["localhost".into()],
            None,
        );
        assert!(cmd.contains("cd '/Users/alice/workspace/demo'"));
        assert!(cmd.contains("unset HTTP_PROXY"));
        assert!(cmd.ends_with("command 'agy'"));
    }

    #[test]
    fn builds_windows_external_powershell_launcher_cleanly() {
        let agent = sample_agent();
        let params = ExternalLaunchParams {
            terminal: &ExternalTerminalKind::WindowsTerminal,
            custom_template: None,
            cwd: r"C:\Users\Alice\repo;demo",
            target: &WorkspaceTarget::Local,
            agent: &agent,
            proxy_mode: &ProxyMode::Custom {
                profile_id: "p1".into(),
            },
            upstream_proxy_url: Some("http://127.0.0.1:7897"),
            no_proxy_rules: &["localhost".into()],
            ca_cert_path: None,
        };
        let ps1 = build_windows_external_ps1(&params);
        assert!(ps1.contains("Set-Location -LiteralPath 'C:\\Users\\Alice\\repo;demo'"));
        assert!(ps1.contains("$env:HTTP_PROXY = 'http://127.0.0.1:7897'"));
        assert!(ps1.contains("& 'agy'"));
    }

    #[test]
    fn escapes_applescript_newlines_and_quotes() {
        let escaped = applescript_escape("echo \"hi\"\nrm -rf /");
        assert!(!escaped.contains('\n'));
        assert!(escaped.contains("\\\"hi\\\""));
    }
}
