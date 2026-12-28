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
    let discovered_models = discover_local_models();

    DetectedEnvironment {
        shell,
        available_shells,
        shell_path_env,
        shell_proxies,
        system_proxy,
        recommended_mode,
        installed_terminals,
        detected_agents,
        discovered_models,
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

/// Discovers real, non-secret model IDs from each CLI's local non-credential cache/config
/// plus documented permanent CLI aliases (`sonnet`/`opus`/`haiku`, `auto`/`pro`/`flash`, etc.).
/// Strictly NEVER reads credential/auth files or API keys.
pub fn discover_local_models() -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    let home = dirs::home_dir();

    // 1. Codex: `$CODEX_HOME` or `~/.codex/` -> `config.toml` (model/review_model) + `models_cache.json`
    let codex_home = std::env::var("CODEX_HOME")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".codex")));
    if let Some(ref ch) = codex_home {
        let mut codex_models = Vec::new();
        if let Ok(raw) = std::fs::read_to_string(ch.join("config.toml")) {
            for m in parse_codex_config_models(&raw) {
                push_unique_model(&mut codex_models, &m);
            }
        }
        if let Ok(raw) = std::fs::read_to_string(ch.join("models_cache.json")) {
            for m in parse_codex_models_cache(&raw) {
                push_unique_model(&mut codex_models, &m);
            }
        }
        if !codex_models.is_empty() {
            out.insert("codex".to_string(), codex_models);
        }
    }

    // 2. Claude Code: `~/.claude/settings.json` (`model` key only) + permanent official CLI aliases
    let mut claude_models = Vec::new();
    if let Some(ref h) = home {
        if let Ok(raw) = std::fs::read_to_string(h.join(".claude").join("settings.json")) {
            for m in parse_json_model_fields(&raw, &["model"]) {
                push_unique_model(&mut claude_models, &m);
            }
        }
    }
    for alias in ["sonnet", "opus", "haiku"] {
        push_unique_model(&mut claude_models, alias);
    }
    out.insert("claude".to_string(), claude_models);

    // 3. Antigravity (`agy`): `~/.gemini/antigravity-cli/settings.json` (`model`) + stable aliases
    let mut agy_models = Vec::new();
    if let Some(ref h) = home {
        for rel in [
            h.join(".gemini")
                .join("antigravity-cli")
                .join("settings.json"),
            h.join(".gemini").join("antigravity").join("settings.json"),
        ] {
            if let Ok(raw) = std::fs::read_to_string(rel) {
                for m in parse_json_model_fields(&raw, &["model", "defaultModel"]) {
                    push_unique_model(&mut agy_models, &m);
                }
            }
        }
    }
    for alias in ["pro", "flash", "flash_lite"] {
        push_unique_model(&mut agy_models, alias);
    }
    out.insert("agy".to_string(), agy_models);

    // 4. Gemini CLI: `~/.gemini/settings.json` (`model` / `model.name`) + official CLI aliases
    let mut gemini_models = Vec::new();
    if let Some(ref h) = home {
        if let Ok(raw) = std::fs::read_to_string(h.join(".gemini").join("settings.json")) {
            for m in parse_json_model_fields(&raw, &["model"]) {
                push_unique_model(&mut gemini_models, &m);
            }
        }
    }
    for alias in ["auto", "pro", "flash", "flash-lite"] {
        push_unique_model(&mut gemini_models, alias);
    }
    out.insert("gemini".to_string(), gemini_models);

    // 5. OpenCode: `~/.config/opencode/opencode.json` (`model`, `small_model`)
    if let Some(ref h) = home {
        let mut oc_models = Vec::new();
        for name in ["opencode.json", "opencode.jsonc"] {
            if let Ok(raw) = std::fs::read_to_string(h.join(".config").join("opencode").join(name))
            {
                for m in parse_json_model_fields(&raw, &["model", "small_model"]) {
                    push_unique_model(&mut oc_models, &m);
                }
            }
        }
        if !oc_models.is_empty() {
            out.insert("opencode".to_string(), oc_models);
        }
    }

    out
}

fn push_unique_model(list: &mut Vec<String>, raw: &str) {
    let m = raw.trim();
    if m.is_empty()
        || m.len() > 96
        || m.starts_with('-')
        || m.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return;
    }
    if !list.iter().any(|existing| existing == m) {
        list.push(m.to_string());
    }
}

fn parse_codex_config_models(toml_raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_table = false;
    for line in toml_raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            in_table = true;
            continue;
        }
        if in_table {
            continue;
        }
        if let Some((key, val)) = trimmed.split_once('=') {
            let k = key.trim();
            if k == "model" || k == "review_model" {
                let v = val
                    .split('#')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'');
                push_unique_model(&mut out, v);
            }
        }
    }
    out
}

fn parse_codex_models_cache(json_raw: &str) -> Vec<String> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json_raw) else {
        return Vec::new();
    };
    let Some(arr) = val.get("models").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut entries: Vec<(i64, String)> = Vec::new();
    for item in arr {
        let visibility = item
            .get("visibility")
            .and_then(|v| v.as_str())
            .unwrap_or("list");
        let supported = item
            .get("supported_in_api")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        if visibility == "hidden" || !supported {
            continue;
        }
        if let Some(slug) = item.get("slug").and_then(|v| v.as_str()) {
            let prio = item
                .get("priority")
                .and_then(|v| v.as_i64())
                .unwrap_or(1000);
            entries.push((prio, slug.trim().to_string()));
        }
    }
    entries.sort_by_key(|(prio, _)| *prio);
    let mut out = Vec::new();
    for (_, slug) in entries {
        push_unique_model(&mut out, &slug);
    }
    out
}

fn parse_json_model_fields(json_raw: &str, keys: &[&str]) -> Vec<String> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json_raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for key in keys {
        match val.get(*key) {
            Some(serde_json::Value::String(s)) => push_unique_model(&mut out, s),
            Some(serde_json::Value::Object(obj)) => {
                if let Some(name) = obj.get("name").and_then(|v| v.as_str()) {
                    push_unique_model(&mut out, name);
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codex_models_cache_and_config_safely() {
        let toml = r#"
# user comment
model = "gpt-5.4"
review_model = "gpt-5.4-mini"

[model_providers.custom]
model = "ignored-in-subtable"
"#;
        assert_eq!(
            parse_codex_config_models(toml),
            vec!["gpt-5.4", "gpt-5.4-mini"]
        );

        let cache = r#"{
            "models": [
                {"slug": "gpt-5.3-codex", "visibility": "list", "supported_in_api": true, "priority": 2},
                {"slug": "hidden-internal", "visibility": "hidden", "supported_in_api": true, "priority": 0},
                {"slug": "gpt-5.4", "visibility": "list", "supported_in_api": true, "priority": 1},
                {"slug": "unsupported-x", "visibility": "list", "supported_in_api": false, "priority": 0}
            ]
        }"#;
        assert_eq!(
            parse_codex_models_cache(cache),
            vec!["gpt-5.4", "gpt-5.3-codex"]
        );

        let gemini_settings = r#"{"model": {"name": "gemini-2.5-pro"}}"#;
        assert_eq!(
            parse_json_model_fields(gemini_settings, &["model"]),
            vec!["gemini-2.5-pro"]
        );
    }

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
