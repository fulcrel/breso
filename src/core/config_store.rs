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
static CONFIG_LOCK: Mutex<()> = Mutex::new(());
/// Guards against clobbering an unreadable config.json (permission/lock error) with defaults.
static CONFIG_LOAD_FAILED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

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
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = match config_file_path() {
        Ok(p) => p,
        Err(_) => return AppConfig::default(),
    };

    let raw = match fs::read_to_string(&path) {
        Ok(raw) => {
            CONFIG_LOAD_FAILED.store(false, std::sync::atomic::Ordering::Release);
            raw
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            CONFIG_LOAD_FAILED.store(false, std::sync::atomic::Ordering::Release);
            return AppConfig::default();
        }
        Err(err) => {
            CONFIG_LOAD_FAILED.store(true, std::sync::atomic::Ordering::Release);
            *LAST_RECOVERY_NOTICE
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(format!(
                "Could not read {} ({err}); saves are paused to prevent overwriting it",
                path.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("config.json")
            ));
            eprintln!("[Breso] Failed reading {}: {err}", path.display());
            return AppConfig::default();
        }
    };

    let mut cfg: AppConfig = match serde_json::from_str(&raw) {
        Ok(parsed) => parsed,
        Err(err) => {
            if !backup_corrupt_file(&path, &err.to_string()) {
                CONFIG_LOAD_FAILED.store(true, std::sync::atomic::Ordering::Release);
            }
            AppConfig::default()
        }
    };
    migrate_config(&mut cfg);
    cfg
}

fn migrate_config(cfg: &mut AppConfig) {
    if cfg.schema_version < 4 {
        // Schema v4: Worktree isolation is opt-in; new local Git tasks run in the project folder by default.
        cfg.default_git_worktree = false;
    }
    ensure_defaults(cfg);
}

/// Copies a corrupt file aside before recovery. Returns `true` only if the backup succeeded;
/// callers MUST refuse to overwrite the original file when this returns `false`.
pub fn backup_corrupt_file(path: &Path, reason: &str) -> bool {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut backup = path.with_extension(format!("json.corrupt.{ts}"));
    if backup.exists() {
        backup = path.with_extension(format!("json.corrupt.{ts}.{}", uuid::Uuid::new_v4()));
    }
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.json");
    if let Err(err) = fs::copy(path, &backup) {
        let notice = format!(
            "Failed backing up corrupt {fname} ({err}); saves are paused to prevent data loss"
        );
        *LAST_RECOVERY_NOTICE
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(notice);
        eprintln!(
            "[Breso] Failed backing up {} to {}: {err} (reason: {reason})",
            path.display(),
            backup.display()
        );
        return false;
    }
    let notice = format!(
        "Recovered {fname} (backup saved to {})",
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
    true
}

pub fn save_config(cfg: &AppConfig) -> Result<(), String> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if CONFIG_LOAD_FAILED.load(std::sync::atomic::Ordering::Acquire) {
        return Err(
            "Refusing to overwrite config.json because the previous load failed due to an I/O error"
                .to_string(),
        );
    }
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
                    if existing.accent_color.is_none()
                        || is_legacy_builtin_accent(&existing.id, existing.accent_color.as_deref())
                    {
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

fn is_legacy_builtin_accent(agent_id: &str, current: Option<&str>) -> bool {
    let Some(hex) = current.map(|s| s.trim().to_ascii_lowercase()) else {
        return false;
    };
    matches!(
        (agent_id, hex.as_str()),
        ("claude", "#f59e0b")
            | ("codex", "#22c55e")
            | ("gemini", "#38bdf8")
            | ("opencode", "#a78bfa")
            | ("copilot", "#818cf8")
            | ("cursor", "#94a3b8")
            | ("qwen", "#6d6afc")
            | ("kilo", "#eab308")
    )
}

fn is_untouched_legacy_aider(a: &AgentPreset) -> bool {
    a.builtin
        && a.id == "aider"
        && a.command == "aider"
        && a.args.is_empty()
        && a.resume_args.is_empty()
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
        assert!(!cfg.workflow_defaults.manual);
        assert!(cfg.workflow_defaults.stages.is_empty());
        assert_eq!(cfg.swarm_defaults.mode, crate::team::SwarmSetupMode::Auto);
        assert!(cfg.swarm_defaults.coordinator_agent.is_empty());
    }

    #[test]
    fn team_defaults_roundtrip_without_changing_existing_config_fields() {
        let cfg = AppConfig {
            workflow_defaults: crate::team::WorkflowDefaults {
                manual: true,
                stages: vec![
                    crate::team::StageConfig {
                        agent_id: "claude".into(),
                        model: "opus".into(),
                    },
                    crate::team::StageConfig {
                        agent_id: "codex".into(),
                        model: String::new(),
                    },
                    crate::team::StageConfig {
                        agent_id: "claude".into(),
                        model: String::new(),
                    },
                ],
            },
            swarm_defaults: crate::team::SwarmDefaults {
                mode: crate::team::SwarmSetupMode::CoordinatorOnly,
                coordinator_agent: "claude".into(),
                coordinator_model: "sonnet".into(),
                role_configs: Vec::new(),
            },
            ..Default::default()
        };
        let raw = serde_json::to_string_pretty(&cfg).expect("serialize");
        let loaded: AppConfig = serde_json::from_str(&raw).expect("deserialize");
        assert_eq!(loaded.workflow_defaults, cfg.workflow_defaults);
        assert_eq!(loaded.swarm_defaults, cfg.swarm_defaults);
        assert_eq!(loaded.default_git_worktree, cfg.default_git_worktree);
    }
    #[test]
    fn schema_v4_migrates_worktree_default_off_and_preserves_explicit_choice() {
        for old_schema in [2, 3] {
            let mut old = AppConfig {
                schema_version: old_schema,
                default_git_worktree: true,
                ..Default::default()
            };
            migrate_config(&mut old);
            assert_eq!(old.schema_version, CURRENT_CONFIG_SCHEMA_VERSION);
            assert!(!old.default_git_worktree);
        }

        let mut current = AppConfig {
            schema_version: CURRENT_CONFIG_SCHEMA_VERSION,
            default_git_worktree: true,
            ..Default::default()
        };
        migrate_config(&mut current);
        assert!(current.default_git_worktree);
        assert!(!AppConfig::default().default_git_worktree);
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
        let cline = cfg.agents.iter().find(|a| a.id == "cline").unwrap();
        assert!(cline.resume_args.is_empty());
        let amp = cfg.agents.iter().find(|a| a.id == "amp").unwrap();
        assert!(amp.resume_args.is_empty());
        assert_eq!(cfg.agents.last().map(|a| a.id.as_str()), Some("shell"));
    }

    #[test]
    fn migrates_legacy_builtin_accents_without_clobbering_custom_colors() {
        let mut cfg = AppConfig::default();
        for a in &mut cfg.agents {
            match a.id.as_str() {
                "codex" => a.accent_color = Some("#22c55e".to_string()),
                "claude" => a.accent_color = Some("#f59e0b".to_string()),
                "opencode" => a.accent_color = Some("#a78bfa".to_string()),
                // Explicit user customization must survive migration.
                "gemini" => a.accent_color = Some("#ff00ff".to_string()),
                _ => {}
            }
        }
        ensure_defaults(&mut cfg);
        let accent = |id: &str| {
            cfg.agents
                .iter()
                .find(|a| a.id == id)
                .unwrap()
                .accent_color
                .clone()
        };
        assert_eq!(accent("codex"), None);
        assert_eq!(accent("opencode"), None);
        assert_eq!(accent("claude").as_deref(), Some("#d97757"));
        assert_eq!(accent("gemini").as_deref(), Some("#ff00ff"));
    }
}
