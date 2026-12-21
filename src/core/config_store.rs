use crate::models::{
    default_agent_presets, default_no_proxy_rules, default_sidebar_density, AgentHookKind,
    AgentPreset, AppConfig, CURRENT_CONFIG_SCHEMA_VERSION,
};
use crate::platform;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static LAST_RECOVERY_NOTICE: Mutex<Option<String>> = Mutex::new(None);

pub fn take_last_recovery_notice() -> Option<String> {
    LAST_RECOVERY_NOTICE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

pub fn config_file_path() -> Result<PathBuf, String> {
    Ok(platform::config_root_dir().join("config.json"))
}

pub fn load_config() -> AppConfig {
    let path = match config_file_path() {
        Ok(p) => p,
        Err(_) => return AppConfig::default(),
    };

    let Ok(raw) = fs::read_to_string(&path) else {
        return AppConfig::default();
    };

    let mut cfg: AppConfig = match serde_json::from_str(&raw) {
        Ok(parsed) => parsed,
        Err(err) => {
            backup_corrupt_file(&path, &err.to_string());
            AppConfig::default()
        }
    };
    migrate_config(&mut cfg);
    cfg
}

fn migrate_config(cfg: &mut AppConfig) {
    if cfg.schema_version < 3 {
        // Schema v3: Git worktree isolation is now the recommended default for new tasks.
        cfg.default_git_worktree = true;
    }
    ensure_defaults(cfg);
}

pub fn backup_corrupt_file(path: &Path, reason: &str) {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let backup = path.with_extension(format!("json.corrupt.{ts}"));
    let _ = fs::copy(path, &backup);
    let notice = format!(
        "Recovered {} (backup saved to {})",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("config.json"),
        backup
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("backup")
    );
    *LAST_RECOVERY_NOTICE
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(notice);
    eprintln!(
        "[Breso] Failed to parse {}: {reason}. Backed up to {}",
        path.display(),
        backup.display()
    );
}

pub fn save_config(cfg: &AppConfig) -> Result<(), String> {
    let path = config_file_path()?;
    if let Some(parent) = path.parent() {
        platform::ensure_private_dir(parent)?;
    }

    let tmp_path = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4()));
    let serialized = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("Failed to serialize config: {e}"))?;
    platform::write_private_file(&tmp_path, serialized.as_bytes())?;
    platform::atomic_rename_with_retry(&tmp_path, &path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp_path);
    })?;
    Ok(())
}

pub fn ensure_defaults(cfg: &mut AppConfig) {
    cfg.schema_version = CURRENT_CONFIG_SCHEMA_VERSION;

    if cfg.agents.is_empty() {
        cfg.agents = default_agent_presets();
    } else {
        // Backfill missing metadata on builtin agents WITHOUT overwriting explicit user customizations
        // (name, command, args, hidden, custom_env, default_proxy_mode, popularity_rank).
        for preset in default_agent_presets() {
            if let Some(existing) = cfg.agents.iter_mut().find(|a| a.id == preset.id) {
                if existing.builtin {
                    if existing.badge.is_none() {
                        existing.badge = preset.badge;
                    }
                    if existing.accent_color.is_none() {
                        existing.accent_color = preset.accent_color;
                    }
                    if existing.hook_kind == AgentHookKind::None
                        && preset.hook_kind != AgentHookKind::None
                    {
                        existing.hook_kind = preset.hook_kind;
                    }
                    if existing.resume_args.is_empty() && !preset.resume_args.is_empty() {
                        existing.resume_args = preset.resume_args;
                    }
                    if existing.pick_args.is_empty() && !preset.pick_args.is_empty() {
                        existing.pick_args = preset.pick_args;
                    }
                    if existing.install_command.is_none() {
                        existing.install_command = preset.install_command;
                    }
                    if existing.docs_url.is_none() {
                        existing.docs_url = preset.docs_url;
                    }
                    existing.popularity_rank = preset.popularity_rank;
                }
            } else {
                cfg.agents.push(preset);
            }
        }
        // Retire the legacy built-in Aider preset unless the user customized it.
        cfg.agents.retain(|a| !is_untouched_legacy_aider(a));
        cfg.agents.sort_by_key(|a| a.popularity_rank);
    }

    for required in default_no_proxy_rules() {
        if !cfg
            .no_proxy_rules
            .iter()
            .any(|r| r.eq_ignore_ascii_case(&required))
        {
            cfg.no_proxy_rules.push(required);
        }
    }

    if cfg.sidebar_density != "compact" && cfg.sidebar_density != "comfortable" {
        cfg.sidebar_density = default_sidebar_density();
    }

    let valid_groups: HashSet<String> = cfg.project_groups.iter().map(|g| g.id.clone()).collect();
    for proj in &mut cfg.projects {
        if let Some(gid) = &proj.group_id {
            if !valid_groups.contains(gid) {
                proj.group_id = None;
            }
        }
    }
}

fn is_untouched_legacy_aider(a: &AgentPreset) -> bool {
    a.builtin
        && a.id == "aider"
        && a.command == "aider"
        && a.args.is_empty()
        && a.resume_args.is_empty()
        && a.pick_args.is_empty()
        && a.badge.as_deref() == Some("aider")
        && a.hook_kind == AgentHookKind::None
        && !a.hidden
        && a.custom_env.is_empty()
        && a.default_proxy_mode.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{AgentPreset, ExternalTerminalKind};

    #[test]
    fn deserializes_legacy_config_and_upgrades_schema_without_clobbering_user_agents() {
        let legacy = r#"{
            "projects": [{
                "id": "p1",
                "name": "demo",
                "path": "/tmp/demo",
                "default_agent_id": "claude",
                "proxy_override": null,
                "created_at": 1700000000
            }],
            "agents": [{
                "id": "claude",
                "name": "My Claude",
                "command": "claude",
                "args": ["--model", "opus"],
                "hidden": true,
                "popularity_rank": 5,
                "builtin": true
            }, {
                "id": "goose",
                "name": "Goose CLI",
                "command": "goose",
                "badge": "goose",
                "builtin": false
            }],
            "terminal_config": {
                "default_external": "some_future_terminal"
            }
        }"#;
        let mut cfg: AppConfig = serde_json::from_str(legacy).expect("legacy json parses");
        ensure_defaults(&mut cfg);
        assert_eq!(cfg.schema_version, CURRENT_CONFIG_SCHEMA_VERSION);
        assert_eq!(cfg.sidebar_density, "compact");
        assert_eq!(
            cfg.terminal_config.default_external,
            ExternalTerminalKind::Custom
        );

        let claude = cfg.agents.iter().find(|a| a.id == "claude").unwrap();
        assert_eq!(claude.name, "My Claude");
        assert!(claude.hidden);
        assert_eq!(claude.args, vec!["--model", "opus"]);
        assert_eq!(claude.hook_kind, AgentHookKind::ClaudeSettings);

        let goose: &AgentPreset = cfg.agents.iter().find(|a| a.id == "goose").unwrap();
        assert_eq!(goose.display_badge(), "goose");
        assert!(!goose.builtin);
    }
    #[test]
    fn schema_v2_migrates_worktree_default_on_but_v3_choice_is_preserved() {
        let mut old = AppConfig {
            schema_version: 2,
            default_git_worktree: false,
            ..Default::default()
        };
        migrate_config(&mut old);
        assert_eq!(old.schema_version, CURRENT_CONFIG_SCHEMA_VERSION);
        assert!(old.default_git_worktree);

        let mut current = AppConfig {
            schema_version: 3,
            default_git_worktree: false,
            ..Default::default()
        };
        migrate_config(&mut current);
        assert!(!current.default_git_worktree);
    }

    #[test]
    fn retires_untouched_builtin_aider_and_adds_pi() {
        let mut cfg = AppConfig {
            agents: crate::models::default_agent_presets(),
            ..Default::default()
        };
        cfg.agents.push(AgentPreset {
            id: "aider".to_string(),
            name: "Aider".to_string(),
            command: "aider".to_string(),
            args: Vec::new(),
            resume_args: Vec::new(),
            pick_args: Vec::new(),
            badge: Some("aider".to_string()),
            accent_color: Some("#f472b6".to_string()),
            hook_kind: AgentHookKind::None,
            hidden: false,
            popularity_rank: 6,
            install_command: None,
            docs_url: None,
            default_proxy_mode: None,
            custom_env: Default::default(),
            builtin: true,
        });
        ensure_defaults(&mut cfg);
        assert!(!cfg.agents.iter().any(|a| a.id == "aider"));
        assert!(cfg.agents.iter().any(|a| a.id == "pi" && a.builtin));
        // A customized Aider preset is preserved.
        cfg.agents.push(AgentPreset {
            id: "aider".to_string(),
            name: "My Aider".to_string(),
            command: "aider".to_string(),
            args: vec!["--model".to_string(), "x".to_string()],
            resume_args: Vec::new(),
            pick_args: Vec::new(),
            badge: Some("aider".to_string()),
            accent_color: None,
            hook_kind: AgentHookKind::None,
            hidden: false,
            popularity_rank: 6,
            install_command: None,
            docs_url: None,
            default_proxy_mode: None,
            custom_env: Default::default(),
            builtin: false,
        });
        ensure_defaults(&mut cfg);
        assert!(cfg
            .agents
            .iter()
            .any(|a| a.id == "aider" && a.name == "My Aider"));
    }

    #[test]
    fn adds_new_builtin_harness_presets_and_keeps_shell_last() {
        let mut cfg = AppConfig::default();
        cfg.agents.retain(|a| {
            !matches!(
                a.id.as_str(),
                "copilot" | "cursor" | "qwen" | "amp" | "cline" | "kilo"
            )
        });
        ensure_defaults(&mut cfg);
        for (id, command) in [
            ("copilot", "copilot"),
            ("cursor", "cursor-agent"),
            ("qwen", "qwen"),
            ("amp", "amp"),
            ("cline", "cline"),
            ("kilo", "kilo"),
        ] {
            let preset = cfg
                .agents
                .iter()
                .find(|a| a.id == id)
                .unwrap_or_else(|| panic!("missing builtin preset {id}"));
            assert!(preset.builtin);
            assert_eq!(preset.command, command);
        }
        let copilot = cfg.agents.iter().find(|a| a.id == "copilot").unwrap();
        assert!(copilot.resume_args.is_empty());
        assert_eq!(copilot.pick_args, vec!["--resume".to_string()]);
        let cline = cfg.agents.iter().find(|a| a.id == "cline").unwrap();
        assert!(cline.resume_args.is_empty());
        let amp = cfg.agents.iter().find(|a| a.id == "amp").unwrap();
        assert!(amp.resume_args.is_empty());
        assert_eq!(
            amp.pick_args,
            vec!["threads".to_string(), "continue".to_string()]
        );
        assert_eq!(cfg.agents.last().map(|a| a.id.as_str()), Some("shell"));
    }
}
