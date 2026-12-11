use crate::models::{AgentPreset, ExternalTerminalKind, ProxyMode};
use crate::pty_manager::shell_quote;
use std::process::Command;

pub struct ExternalLaunchParams<'a> {
    pub terminal: &'a ExternalTerminalKind,
    pub custom_template: Option<&'a str>,
    pub cwd: &'a str,
    pub agent: &'a AgentPreset,
    pub proxy_mode: &'a ProxyMode,
    /// Real upstream proxy URL (e.g. `http://127.0.0.1:7897` or `socks5://...`), independent of Breso's lifecycle
    pub upstream_proxy_url: Option<&'a str>,
    pub no_proxy_rules: &'a [String],
    pub ca_cert_path: Option<&'a str>,
}

/// Launches the given project + agent + proxy configuration in the user's chosen local terminal.
pub fn open_in_external_terminal(params: &ExternalLaunchParams<'_>) -> Result<(), String> {
    let shell_cmd = build_launch_command(
        params.cwd,
        params.agent,
        params.proxy_mode,
        params.upstream_proxy_url,
        params.no_proxy_rules,
        params.ca_cert_path,
    );

    match params.terminal {
        ExternalTerminalKind::Iterm2 => launch_iterm2(&shell_cmd),
        ExternalTerminalKind::TerminalApp => launch_terminal_app(&shell_cmd),
        ExternalTerminalKind::Ghostty => launch_ghostty(params.cwd, &shell_cmd),
        ExternalTerminalKind::Custom => {
            let tpl = params
                .custom_template
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| "Custom terminal command template is not configured".to_string())?;
            let rendered = tpl
                .replace("{cwd}", &shell_quote(params.cwd))
                .replace("{command}", &shell_quote(&shell_cmd));
            Command::new("/bin/zsh")
                .args(["-lc", &rendered])
                .spawn()
                .map_err(|e| format!("Failed launching custom terminal: {e}"))?;
            Ok(())
        }
    }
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
    // Prefix with a leading space so zsh HIST_IGNORE_SPACE skips recording env exports in history;
    // activate AFTER checking window count so cold-launching iTerm2 doesn't create a blank Tab 1.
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn builds_direct_launch_command_with_unset() {
        let agent = AgentPreset {
            id: "agy".into(),
            name: "agy".into(),
            command: "agy".into(),
            args: vec![],
            resume_args: vec!["--continue".into()],
            pick_args: vec![],
            popularity_rank: 4,
            install_command: None,
            docs_url: None,
            default_proxy_mode: None,
            custom_env: HashMap::new(),
            builtin: true,
        };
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
    fn escapes_applescript_newlines_and_quotes() {
        let escaped = applescript_escape("echo \"hi\"\nrm -rf /");
        assert!(!escaped.contains('\n'));
        assert!(escaped.contains("\\\"hi\\\""));
    }
}
