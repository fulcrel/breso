use crate::models::{
    AgentPreset, DetectedAgent, DetectedEnvironment, ProxyMode, ShellProxyInfo, SystemProxyInfo,
};
use crate::platform;
use std::collections::HashMap;

#[cfg(unix)]
const AGENT_PROBE_SENTINEL: &str = "__BRESO_AGENT_PROBE_BEGIN__";

/// Probes the user's shell environment, OS system proxy, installed external terminals,
/// and available agent binaries.
/// Strict privacy boundary: NEVER reads external CLI auth files and NEVER pulls
/// unrelated user secrets (e.g. `ANTHROPIC_API_KEY`, `AWS_SECRET_ACCESS_KEY`) into Breso memory.
pub fn probe_environment(agents: &[AgentPreset]) -> DetectedEnvironment {
    let shell = platform::default_shell();
    let available_shells = platform::detect_available_shells();
    let (shell_env, shell_resolved) = probe_shell_env_and_agents(&shell, agents);

    let shell_path_env = shell_env
        .get("PATH")
        .cloned()
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                String::new()
            } else {
                "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin".to_string()
            }
        });

    let shell_proxies = ShellProxyInfo {
        http_proxy: first_non_empty(&shell_env, &["HTTP_PROXY", "http_proxy"]),
        https_proxy: first_non_empty(&shell_env, &["HTTPS_PROXY", "https_proxy"]),
        all_proxy: first_non_empty(&shell_env, &["ALL_PROXY", "all_proxy"]),
        no_proxy: first_non_empty(&shell_env, &["NO_PROXY", "no_proxy"]),
    };

    let system_proxy = platform::probe_system_proxy();

    let recommended_mode = if shell_proxies.has_any() {
        ProxyMode::InheritShell
    } else if system_proxy.primary_upstream().is_some() {
        ProxyMode::SyncSystem
    } else {
        ProxyMode::InheritShell
    };

    let installed_terminals = platform::detect_installed_terminals();
    let detected_agents = resolve_detected_agents(agents, &shell, &shell_path_env, &shell_resolved);

    DetectedEnvironment {
        shell,
        available_shells,
        shell_path_env,
        shell_proxies,
        system_proxy,
        recommended_mode,
        installed_terminals,
        detected_agents,
    }
}

#[cfg(unix)]
fn probe_shell_env_and_agents(
    shell: &str,
    agents: &[AgentPreset],
) -> (HashMap<String, String>, HashMap<String, String>) {
    // Emit ONLY PATH + the 8 proxy vars (never `env -0`) so API keys and secrets
    // never enter Breso's process memory.
    let mut script = String::from(
        "for _k in PATH HTTP_PROXY HTTPS_PROXY ALL_PROXY NO_PROXY http_proxy https_proxy all_proxy no_proxy; do \
         eval \"_v=\\${$_k:-}\"; [ -n \"$_v\" ] && printf '%s=%s\\0' \"$_k\" \"$_v\"; done; \
         printf '\\0",
    );
    script.push_str(AGENT_PROBE_SENTINEL);
    script.push_str("\\n'; ");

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

    let Ok(out) = platform::background_command(shell)
        .args(["-lic", &script])
        .output()
    else {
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

#[cfg(windows)]
fn probe_shell_env_and_agents(
    _shell: &str,
    _agents: &[AgentPreset],
) -> (HashMap<String, String>, HashMap<String, String>) {
    // On Windows, GUI apps inherit the user's system/user PATH & proxy env directly without spawning a login shell.
    let mut env_map = HashMap::new();
    for key in [
        "PATH",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "no_proxy",
    ] {
        if let Ok(val) = std::env::var(key) {
            if !val.trim().is_empty() {
                env_map.insert(key.to_string(), val);
            }
        }
    }
    (env_map, HashMap::new())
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

pub fn probe_system_proxy() -> SystemProxyInfo {
    platform::probe_system_proxy()
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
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
            let resolved = platform::resolve_binary_in_path(&agent.command, path_env)
                .or_else(|| shell_resolved.get(&agent.id).cloned());
            DetectedAgent {
                id: agent.id.clone(),
                available: resolved.is_some(),
                resolved_path: resolved,
            }
        })
        .collect()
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
