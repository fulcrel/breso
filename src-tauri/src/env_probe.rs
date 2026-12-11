use crate::models::{
    AgentPreset, DetectedAgent, DetectedEnvironment, ExternalTerminalKind, ProxyMode,
    ShellProxyInfo, SystemProxyInfo,
};
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

const AGENT_PROBE_SENTINEL: &str = "__BRESO_AGENT_PROBE_BEGIN__";

/// Probes the user's real interactive login shell environment, macOS System Proxy,
/// installed local terminal apps, and available agent binaries in a single login-shell call.
/// Strict privacy boundary: never reads external CLI auth files (e.g. ~/.claude.json).
pub fn probe_environment(agents: &[AgentPreset]) -> DetectedEnvironment {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
    let (shell_env, shell_resolved) = probe_login_shell_once(&shell, agents);

    let shell_path_env = shell_env
        .get("PATH")
        .cloned()
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_else(|| {
            "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin".to_string()
        });

    let shell_proxies = ShellProxyInfo {
        http_proxy: first_non_empty(&shell_env, &["HTTP_PROXY", "http_proxy"]),
        https_proxy: first_non_empty(&shell_env, &["HTTPS_PROXY", "https_proxy"]),
        all_proxy: first_non_empty(&shell_env, &["ALL_PROXY", "all_proxy"]),
        no_proxy: first_non_empty(&shell_env, &["NO_PROXY", "no_proxy"]),
    };

    let system_proxy = probe_macos_system_proxy();

    let recommended_mode = if shell_proxies.has_any() {
        ProxyMode::InheritShell
    } else if system_proxy.primary_upstream().is_some() {
        ProxyMode::SyncSystem
    } else {
        ProxyMode::InheritShell
    };

    let installed_terminals = detect_installed_terminals();
    let detected_agents = resolve_detected_agents(agents, &shell, &shell_path_env, &shell_resolved);

    DetectedEnvironment {
        shell,
        shell_path_env,
        shell_proxies,
        system_proxy,
        recommended_mode,
        installed_terminals,
        detected_agents,
    }
}

/// Runs ONE interactive login shell invocation to gather both `env -0` and `whence -p`/`type -P`
/// binary paths, cutting cold-start login-shell overhead in half for heavy `.zshrc` setups.
fn probe_login_shell_once(
    shell: &str,
    agents: &[AgentPreset],
) -> (HashMap<String, String>, HashMap<String, String>) {
    let mut script = format!("env -0; printf '\\0{AGENT_PROBE_SENTINEL}\\n'; ");
    for agent in agents {
        let cmd = agent.command.trim();
        if cmd.is_empty()
            || !cmd
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
        {
            continue;
        }
        script.push_str(&format!(
            "r=$(whence -p {cmd} 2>/dev/null || type -P {cmd} 2>/dev/null) && printf '%s\\t%s\\n' '{}' \"$r\"; ",
            agent.id
        ));
    }

    let Ok(out) = Command::new(shell).args(["-lic", &script]).output() else {
        return (HashMap::new(), HashMap::new());
    };
    if !out.status.success() && out.stdout.is_empty() {
        return (HashMap::new(), HashMap::new());
    }

    let sentinel = format!("\0{AGENT_PROBE_SENTINEL}\n");
    let (env_bytes, agent_bytes) = match out
        .stdout
        .windows(sentinel.len())
        .position(|w| w == sentinel.as_bytes())
    {
        Some(pos) => (&out.stdout[..pos], &out.stdout[pos + sentinel.len()..]),
        None => (out.stdout.as_slice(), &[][..]),
    };

    let mut env_map = HashMap::new();
    for entry in env_bytes.split(|b| *b == 0) {
        if entry.is_empty() {
            continue;
        }
        let Ok(s) = std::str::from_utf8(entry) else {
            continue;
        };
        if let Some((k, v)) = s.split_once('=') {
            env_map.insert(k.to_string(), v.to_string());
        }
    }

    let mut agent_map = HashMap::new();
    for line in String::from_utf8_lossy(agent_bytes).lines() {
        if let Some((id, path)) = line.split_once('\t') {
            let trimmed = path.trim();
            if !trimmed.is_empty() {
                agent_map.insert(id.to_string(), trimmed.to_string());
            }
        }
    }

    (env_map, agent_map)
}

fn first_non_empty(map: &HashMap<String, String>, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(val) = map.get(*k) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub fn probe_macos_system_proxy() -> SystemProxyInfo {
    let output = Command::new("/usr/sbin/scutil").arg("--proxy").output();
    let Ok(out) = output else {
        return SystemProxyInfo::default();
    };
    if !out.status.success() {
        return SystemProxyInfo::default();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_scutil_proxy(&text)
}

pub fn parse_scutil_proxy(text: &str) -> SystemProxyInfo {
    let mut kv: HashMap<String, String> = HashMap::new();
    let mut exceptions: Vec<String> = Vec::new();
    let mut in_exceptions = false;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.starts_with("ExceptionsList") && line.contains('{') {
            in_exceptions = true;
            continue;
        }
        if in_exceptions {
            if line == "}" {
                in_exceptions = false;
                continue;
            }
            if let Some((_, val)) = line.split_once(':') {
                let v = val.trim().to_string();
                if !v.is_empty() {
                    exceptions.push(v);
                }
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            kv.insert(k.trim().to_string(), v.trim().to_string());
        }
    }

    let is_enabled = |key: &str| kv.get(key).map(|v| v == "1").unwrap_or(false);

    let http_enabled = is_enabled("HTTPEnable");
    let http_url = if http_enabled {
        match (kv.get("HTTPProxy"), kv.get("HTTPPort")) {
            (Some(host), Some(port)) if !host.is_empty() && !port.is_empty() => {
                Some(format!("http://{host}:{port}"))
            }
            _ => None,
        }
    } else {
        None
    };

    let https_enabled = is_enabled("HTTPSEnable");
    let https_url = if https_enabled {
        match (kv.get("HTTPSProxy"), kv.get("HTTPSPort")) {
            (Some(host), Some(port)) if !host.is_empty() && !port.is_empty() => {
                Some(format!("http://{host}:{port}"))
            }
            _ => None,
        }
    } else {
        None
    };

    let socks_enabled = is_enabled("SOCKSEnable");
    let socks_url = if socks_enabled {
        match (kv.get("SOCKSProxy"), kv.get("SOCKSPort")) {
            (Some(host), Some(port)) if !host.is_empty() && !port.is_empty() => {
                Some(format!("socks5://{host}:{port}"))
            }
            _ => None,
        }
    } else {
        None
    };

    let pac_enabled = is_enabled("ProxyAutoConfigEnable");
    let pac_url = if pac_enabled {
        kv.get("ProxyAutoConfigURLString")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    SystemProxyInfo {
        http_enabled,
        http_url,
        https_enabled,
        https_url,
        socks_enabled,
        socks_url,
        pac_enabled,
        pac_url,
        exceptions,
    }
}

fn detect_installed_terminals() -> Vec<ExternalTerminalKind> {
    let mut found = Vec::new();
    let user_apps = dirs::home_dir().map(|h| h.join("Applications"));
    let has_app = |name: &str| {
        Path::new("/Applications").join(name).exists()
            || user_apps
                .as_ref()
                .map(|d| d.join(name).exists())
                .unwrap_or(false)
    };
    if has_app("iTerm.app") {
        found.push(ExternalTerminalKind::Iterm2);
    }
    if Path::new("/System/Applications/Utilities/Terminal.app").exists()
        || Path::new("/Applications/Utilities/Terminal.app").exists()
    {
        found.push(ExternalTerminalKind::TerminalApp);
    }
    if has_app("Ghostty.app") {
        found.push(ExternalTerminalKind::Ghostty);
    }
    found.push(ExternalTerminalKind::Custom);
    found
}

fn resolve_detected_agents(
    agents: &[AgentPreset],
    shell: &str,
    path_env: &str,
    shell_resolved: &HashMap<String, String>,
) -> Vec<DetectedAgent> {
    agents
        .iter()
        .map(|agent| {
            if agent.command.trim().is_empty() {
                return DetectedAgent {
                    id: agent.id.clone(),
                    available: true,
                    resolved_path: Some(shell.to_string()),
                };
            }
            let resolved = resolve_binary(&agent.command, path_env)
                .or_else(|| shell_resolved.get(&agent.id).cloned());
            DetectedAgent {
                id: agent.id.clone(),
                available: resolved.is_some(),
                resolved_path: resolved,
            }
        })
        .collect()
}

fn resolve_binary(bin: &str, path_env: &str) -> Option<String> {
    let p = Path::new(bin);
    if p.is_absolute() && p.is_file() {
        return Some(bin.to_string());
    }
    for dir in path_env.split(':') {
        if dir.is_empty() {
            continue;
        }
        let candidate = Path::new(dir).join(bin);
        if candidate.is_file() {
            return Some(candidate.to_string_lossy().to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scutil_proxy_output() {
        let sample = r#"
<dictionary> {
  ExceptionsList : <array> {
    0 : 127.0.0.1
    1 : localhost
    2 : *.local
  }
  HTTPEnable : 1
  HTTPPort : 7897
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 7897
  HTTPSProxy : 127.0.0.1
  SOCKSEnable : 1
  SOCKSPort : 7897
  SOCKSProxy : 127.0.0.1
}
"#;
        let parsed = parse_scutil_proxy(sample);
        assert!(parsed.http_enabled);
        assert_eq!(parsed.http_url.as_deref(), Some("http://127.0.0.1:7897"));
        assert!(parsed.https_enabled);
        assert_eq!(parsed.https_url.as_deref(), Some("http://127.0.0.1:7897"));
        assert!(parsed.socks_enabled);
        assert_eq!(parsed.socks_url.as_deref(), Some("socks5://127.0.0.1:7897"));
        assert!(!parsed.pac_enabled);
        assert_eq!(parsed.exceptions, vec!["127.0.0.1", "localhost", "*.local"]);
        assert_eq!(
            parsed.primary_upstream().as_deref(),
            Some("http://127.0.0.1:7897")
        );
    }

    #[test]
    fn parses_socks_only_system_proxy() {
        let sample = r#"
<dictionary> {
  HTTPEnable : 0
  HTTPSEnable : 0
  SOCKSEnable : 1
  SOCKSPort : 1080
  SOCKSProxy : 127.0.0.1
}
"#;
        let parsed = parse_scutil_proxy(sample);
        assert!(!parsed.http_enabled);
        assert!(parsed.http_url.is_none());
        assert!(parsed.socks_enabled);
        assert_eq!(
            parsed.primary_upstream().as_deref(),
            Some("socks5://127.0.0.1:1080")
        );
    }

    #[test]
    fn detects_macos_pac_auto_config_proxy() {
        let sample = r#"
<dictionary> {
  HTTPEnable : 0
  HTTPSEnable : 0
  SOCKSEnable : 0
  ProxyAutoConfigEnable : 1
  ProxyAutoConfigURLString : http://proxy.corp.local/proxy.pac
}
"#;
        let parsed = parse_scutil_proxy(sample);
        assert!(parsed.pac_enabled);
        assert_eq!(
            parsed.pac_url.as_deref(),
            Some("http://proxy.corp.local/proxy.pac")
        );
        assert!(parsed.primary_upstream().is_none());
    }
}
