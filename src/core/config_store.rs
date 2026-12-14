use crate::models::{
    default_agent_presets, default_no_proxy_rules, default_sidebar_density, AppConfig,
    ProjectGroup, ProjectLayoutPatch,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

pub fn config_file_path() -> Result<PathBuf, String> {
    let base = dirs::home_dir().ok_or_else(|| "Unable to locate home directory".to_string())?;
    Ok(base.join(".config").join("breso").join("config.json"))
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
    ensure_defaults(&mut cfg);
    cfg
}

pub fn backup_corrupt_file(path: &std::path::Path, reason: &str) {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let backup = path.with_extension(format!("json.corrupt.{ts}"));
    let _ = fs::copy(path, &backup);
    eprintln!(
        "[Breso] Failed to parse {}: {reason}. Backed up to {}",
        path.display(),
        backup.display()
    );
}

pub fn save_config(cfg: &AppConfig) -> Result<(), String> {
    let path = config_file_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {e}"))?;
        restrict_dir_permissions(parent);
    }

    let tmp_path = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4()));
    let serialized = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("Failed to serialize config: {e}"))?;
    fs::write(&tmp_path, serialized).map_err(|e| format!("Failed to write temp config: {e}"))?;
    restrict_file_permissions(&tmp_path);
    fs::rename(&tmp_path, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("Failed to persist config: {e}")
    })?;
    Ok(())
}

#[cfg(unix)]
pub fn restrict_dir_permissions(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
pub fn restrict_dir_permissions(_path: &std::path::Path) {}

#[cfg(unix)]
pub fn restrict_file_permissions(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
pub fn restrict_file_permissions(_path: &std::path::Path) {}

pub fn ensure_defaults(cfg: &mut AppConfig) {
    if cfg.agents.is_empty() {
        cfg.agents = default_agent_presets();
    } else {
        for preset in default_agent_presets() {
            if let Some(existing) = cfg.agents.iter_mut().find(|a| a.id == preset.id) {
                if existing.builtin {
                    existing.name = preset.name;
                    existing.popularity_rank = preset.popularity_rank;
                    existing.resume_args = preset.resume_args;
                    existing.pick_args = preset.pick_args;
                    existing.install_command = preset.install_command;
                    existing.docs_url = preset.docs_url;
                }
            } else {
                cfg.agents.push(preset);
            }
        }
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

/// Apply sidebar ordering, group assignments, collapse flags, and density without touching
/// unrelated config fields (proxy profiles, agents, theme, etc.).
#[allow(dead_code)]
pub fn apply_sidebar_layout(
    cfg: &mut AppConfig,
    patches: &[ProjectLayoutPatch],
    project_groups: Vec<ProjectGroup>,
    sidebar_density: Option<String>,
) {
    let mut cleaned_groups = Vec::new();
    let mut seen_group_ids = HashSet::new();
    for mut g in project_groups {
        let trimmed = g.name.trim().to_string();
        if trimmed.is_empty() || g.id.trim().is_empty() || !seen_group_ids.insert(g.id.clone()) {
            continue;
        }
        g.name = trimmed;
        cleaned_groups.push(g);
    }
    cfg.project_groups = cleaned_groups;

    if let Some(density) = sidebar_density {
        if density == "compact" || density == "comfortable" {
            cfg.sidebar_density = density;
        }
    }

    let mut existing_by_id: HashMap<String, crate::models::Project> =
        cfg.projects.drain(..).map(|p| (p.id.clone(), p)).collect();

    let mut reordered = Vec::with_capacity(existing_by_id.len());
    for patch in patches {
        if let Some(mut proj) = existing_by_id.remove(&patch.id) {
            proj.collapsed = patch.collapsed;
            proj.pinned = patch.pinned;
            proj.group_id = if patch.pinned {
                None
            } else {
                patch
                    .group_id
                    .as_ref()
                    .filter(|gid| seen_group_ids.contains(*gid))
                    .cloned()
            };
            reordered.push(proj);
        }
    }

    // Preserve any project added concurrently that wasn't included in the patch
    let mut remaining: Vec<crate::models::Project> = existing_by_id.into_values().collect();
    remaining.sort_by_key(|p| p.created_at);
    for mut proj in remaining {
        if let Some(gid) = &proj.group_id {
            if !seen_group_ids.contains(gid) {
                proj.group_id = None;
            }
        }
        reordered.push(proj);
    }

    cfg.projects = reordered;
    ensure_defaults(cfg);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Project;

    fn sample_project(id: &str, created_at: u64) -> Project {
        Project {
            id: id.to_string(),
            name: format!("proj-{id}"),
            path: format!("/tmp/{id}"),
            default_agent_id: None,
            proxy_override: None,
            created_at,
            collapsed: false,
            pinned: false,
            group_id: None,
        }
    }

    #[test]
    fn deserializes_legacy_config_without_sidebar_fields() {
        let legacy = r#"{
            "projects": [{
                "id": "p1",
                "name": "demo",
                "path": "/tmp/demo",
                "default_agent_id": "claude",
                "proxy_override": null,
                "created_at": 1700000000
            }]
        }"#;
        let mut cfg: AppConfig = serde_json::from_str(legacy).expect("legacy json parses");
        ensure_defaults(&mut cfg);
        assert_eq!(cfg.sidebar_density, "compact");
        assert!(cfg.project_groups.is_empty());
        assert!(!cfg.projects[0].collapsed);
        assert!(cfg.projects[0].group_id.is_none());
    }

    #[test]
    fn applies_sidebar_layout_reorders_validates_groups_and_preserves_unknown() {
        let mut cfg = AppConfig {
            projects: vec![
                sample_project("p1", 10),
                sample_project("p2", 20),
                sample_project("p3", 30),
            ],
            ..Default::default()
        };

        let groups = vec![ProjectGroup {
            id: "g-archive".to_string(),
            name: "  Archived  ".to_string(),
            collapsed: true,
        }];
        let patches = vec![
            ProjectLayoutPatch {
                id: "p2".to_string(),
                collapsed: true,
                pinned: false,
                group_id: Some("g-archive".to_string()),
            },
            ProjectLayoutPatch {
                id: "p1".to_string(),
                collapsed: false,
                pinned: true,
                group_id: Some("g-archive".to_string()),
            },
        ];

        apply_sidebar_layout(&mut cfg, &patches, groups, Some("comfortable".to_string()));

        assert_eq!(cfg.sidebar_density, "comfortable");
        assert_eq!(cfg.project_groups.len(), 1);
        assert_eq!(cfg.project_groups[0].name, "Archived");
        assert_eq!(
            cfg.projects
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            vec!["p2", "p1", "p3"]
        );
        assert!(cfg.projects[0].collapsed);
        assert_eq!(cfg.projects[0].group_id.as_deref(), Some("g-archive"));
        // Pinned project clears group_id and stays at top-level pinned area
        assert!(cfg.projects[1].pinned);
        assert!(cfg.projects[1].group_id.is_none());
        // Unpatched project preserved safely at tail
        assert_eq!(cfg.projects[2].id, "p3");
    }
}
