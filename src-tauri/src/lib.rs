mod config_store;
mod env_probe;
mod external_terminal;
mod git_info;
mod hook_server;
mod models;
mod proxy_router;
mod pty_manager;
mod pty_protocol;
mod pty_shell;
mod task_store;

use hook_server::HookServer;
use models::{
    AppConfig, DetectedEnvironment, ExternalTerminalKind, LaunchMode, PersistedTask, Project,
    ProjectGroup, ProjectLayoutPatch, ProxyMode, ProxyProbeResult, ProxyProfile, SessionInfo,
    SwitchProxyResponse,
};
use proxy_router::{probe_target, resolve_route_policy, ProxyRouterManager};
use pty_manager::PtyManager;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::menu::{MenuBuilder, PredefinedMenuItem, SubmenuBuilder};
use tauri::{AppHandle, Emitter, Manager, State};
use uuid::Uuid;

struct AppState {
    config: Mutex<AppConfig>,
    env: Mutex<DetectedEnvironment>,
    pty: PtyManager,
    proxy: ProxyRouterManager,
    hook_server: Mutex<Option<HookServer>>,
    session_ops: tokio::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    shutdown_done: AtomicBool,
}

impl AppState {
    async fn session_op_lock(&self, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self.session_ops.lock().await;
        Arc::clone(
            map.entry(session_id.to_string())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    }
}

/// Pushes updated RoutePolicy to all currently wired live session proxy routers.
async fn sync_live_proxy_routers(state: &Arc<AppState>) {
    let (cfg, sys_proxy) = {
        let c = state
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let e = state
            .env
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .system_proxy
            .clone();
        (c, e)
    };
    let live = state.pty.list_sessions();
    let mut updates = Vec::new();
    for sess in live {
        if !sess.router_wired {
            continue;
        }
        if let Ok((policy, _)) = resolve_route_policy(&sess.proxy_mode, &cfg, &sys_proxy) {
            updates.push((sess.id, policy));
        }
    }
    state.proxy.update_many_policies(updates).await;
}

/// Refreshes macOS System Proxy via `scutil --proxy` and returns the latest info.
fn refresh_system_proxy_in_state(state: &Arc<AppState>) -> models::SystemProxyInfo {
    let fresh = env_probe::probe_macos_system_proxy();
    let mut env = state.env.lock().unwrap_or_else(|e| e.into_inner());
    env.system_proxy = fresh.clone();
    fresh
}

#[tauri::command]
fn get_bootstrap(state: State<'_, Arc<AppState>>) -> Result<BootstrapPayload, String> {
    let config = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let env = state.env.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let live_map: HashMap<String, SessionInfo> = state
        .pty
        .list_sessions()
        .into_iter()
        .map(|s| (s.id.clone(), s))
        .collect();
    let valid_project_ids: HashSet<String> = config.projects.iter().map(|p| p.id.clone()).collect();

    // Preserve the exact task ordering stored in tasks.json
    let mut sessions = Vec::new();
    let mut seen_ids = HashSet::new();
    for task in task_store::load_tasks() {
        if !valid_project_ids.contains(&task.project_id) {
            continue;
        }
        seen_ids.insert(task.id.clone());
        if let Some(live) = live_map.get(&task.id) {
            sessions.push(live.clone());
        } else {
            sessions.push(task.to_stopped_session_info());
        }
    }
    for (id, live) in live_map {
        if !seen_ids.contains(&id) && valid_project_ids.contains(&live.project_id) {
            sessions.push(live);
        }
    }

    let mut git_branches = HashMap::new();
    for p in &config.projects {
        if let Some(branch) = git_info::read_git_branch(&p.path) {
            git_branches.insert(p.id.clone(), branch);
        }
    }
    Ok(BootstrapPayload {
        config,
        env,
        sessions,
        git_branches,
    })
}

#[derive(serde::Serialize)]
struct BootstrapPayload {
    config: AppConfig,
    env: DetectedEnvironment,
    sessions: Vec<SessionInfo>,
    git_branches: HashMap<String, String>,
}

#[tauri::command]
async fn refresh_environment(
    state: State<'_, Arc<AppState>>,
) -> Result<DetectedEnvironment, String> {
    let agents = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .agents
        .clone();
    let fresh = tokio::task::spawn_blocking(move || env_probe::probe_environment(&agents))
        .await
        .map_err(|e| format!("Environment probe failed: {e}"))?;
    *state.env.lock().unwrap_or_else(|e| e.into_inner()) = fresh.clone();
    sync_live_proxy_routers(&state).await;
    Ok(fresh)
}

#[tauri::command]
fn get_project_branch(path: String) -> Option<String> {
    git_info::read_git_branch(&path)
}

#[tauri::command]
fn add_project(state: State<'_, Arc<AppState>>, path: String) -> Result<Project, String> {
    let raw = path.trim();
    let normalized = if raw == "/" {
        "/".to_string()
    } else {
        raw.trim_end_matches('/').to_string()
    };
    if normalized.is_empty() || !Path::new(&normalized).is_dir() {
        return Err(format!("Directory does not exist: {normalized}"));
    }

    let preferred_agent = {
        let env = state.env.lock().unwrap_or_else(|e| e.into_inner());
        env.detected_agents
            .iter()
            .find(|a| a.available && a.id != "shell")
            .map(|a| a.id.clone())
    };

    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = cfg.projects.iter().find(|p| p.path == normalized) {
        return Ok(existing.clone());
    }

    let name = Path::new(&normalized)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| normalized.clone());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let project = Project {
        id: Uuid::new_v4().to_string(),
        name,
        path: normalized,
        default_agent_id: preferred_agent,
        proxy_override: None,
        created_at: now,
        collapsed: false,
        pinned: false,
        group_id: None,
    };
    cfg.projects.push(project.clone());
    config_store::save_config(&cfg)?;
    Ok(project)
}

#[tauri::command]
async fn remove_project(state: State<'_, Arc<AppState>>, project_id: String) -> Result<(), String> {
    let session_ids: Vec<String> = state
        .pty
        .list_sessions()
        .into_iter()
        .filter(|s| s.project_id == project_id)
        .map(|s| s.id)
        .collect();

    for sid in session_ids {
        state.pty.close_session(&sid);
        state.proxy.remove_session(&sid).await;
    }
    let _ = task_store::remove_tasks_for_project(&project_id);

    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.projects.retain(|p| p.id != project_id);
    config_store::save_config(&cfg)?;
    Ok(())
}

#[tauri::command]
async fn save_proxy_profile(
    state: State<'_, Arc<AppState>>,
    profile: ProxyProfile,
) -> Result<AppConfig, String> {
    // Validate upstream URL upfront before saving
    proxy_router::parse_upstream_url(&profile.upstream_url)?;

    let updated = {
        let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = cfg.proxy_profiles.iter_mut().find(|p| p.id == profile.id) {
            *existing = profile;
        } else {
            cfg.proxy_profiles.push(profile);
        }
        config_store::save_config(&cfg)?;
        cfg.clone()
    };
    sync_live_proxy_routers(&state).await;
    Ok(updated)
}

#[tauri::command]
async fn delete_proxy_profile(
    state: State<'_, Arc<AppState>>,
    profile_id: String,
) -> Result<AppConfig, String> {
    let (updated, fallback_mode) = {
        let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.proxy_profiles.retain(|p| p.id != profile_id);
        if matches!(&cfg.default_proxy_mode, ProxyMode::Custom { profile_id: id } if id == &profile_id)
        {
            cfg.default_proxy_mode = ProxyMode::InheritShell;
        }
        for project in &mut cfg.projects {
            if matches!(&project.proxy_override, Some(ProxyMode::Custom { profile_id: id }) if id == &profile_id)
            {
                project.proxy_override = None;
            }
        }
        for agent in &mut cfg.agents {
            if matches!(&agent.default_proxy_mode, Some(ProxyMode::Custom { profile_id: id }) if id == &profile_id)
            {
                agent.default_proxy_mode = None;
            }
        }
        config_store::save_config(&cfg)?;
        (cfg.clone(), cfg.default_proxy_mode.clone())
    };

    // Cascade-clean tasks.json and live sessions referencing the deleted profile
    task_store::cascade_delete_proxy_profile(&profile_id, &fallback_mode);
    for sess in state.pty.list_sessions() {
        if matches!(&sess.proxy_mode, ProxyMode::Custom { profile_id: id } if id == &profile_id) {
            state
                .pty
                .update_session_proxy_mode(&sess.id, fallback_mode.clone(), None);
        }
    }
    sync_live_proxy_routers(&state).await;
    Ok(updated)
}

#[tauri::command]
fn save_sidebar_layout(
    state: State<'_, Arc<AppState>>,
    projects: Vec<ProjectLayoutPatch>,
    project_groups: Vec<ProjectGroup>,
    sidebar_density: Option<String>,
) -> Result<AppConfig, String> {
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    config_store::apply_sidebar_layout(&mut cfg, &projects, project_groups, sidebar_density);
    config_store::save_config(&cfg)?;
    Ok(cfg.clone())
}

#[tauri::command]
async fn save_app_config(
    state: State<'_, Arc<AppState>>,
    mut config: AppConfig,
) -> Result<AppConfig, String> {
    for p in &config.proxy_profiles {
        proxy_router::parse_upstream_url(&p.upstream_url)?;
    }
    let saved = {
        let mut guard = state.config.lock().unwrap_or_else(|e| e.into_inner());
        config_store::ensure_defaults(&mut config);
        config_store::save_config(&config)?;
        *guard = config.clone();
        config
    };
    sync_live_proxy_routers(&state).await;
    Ok(saved)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn create_session(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    project_id: String,
    agent_id: String,
    title: Option<String>,
    initial_command: Option<String>,
    launch_mode: Option<LaunchMode>,
    proxy_mode: Option<ProxyMode>,
    cols: Option<u16>,
    rows: Option<u16>,
) -> Result<SessionInfo, String> {
    let (cfg, mut env) = {
        let c = state
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let e = state.env.lock().unwrap_or_else(|e| e.into_inner()).clone();
        (c, e)
    };

    let project = cfg
        .projects
        .iter()
        .find(|p| p.id == project_id)
        .ok_or_else(|| format!("Project not found: {project_id}"))?
        .clone();
    if !Path::new(&project.path).is_dir() {
        return Err(format!(
            "Project directory does not exist: {}",
            project.path
        ));
    }

    let agent = cfg
        .agents
        .iter()
        .find(|a| a.id == agent_id)
        .ok_or_else(|| format!("Agent preset not found: {agent_id}"))?
        .clone();

    // Auto-number duplicate agent sessions inside the same project without collisions
    let custom_title_opt = title
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    let has_custom_title = custom_title_opt.is_some();
    let resolved_title = match custom_title_opt {
        Some(custom) => custom,
        None => {
            let mut existing_titles: HashSet<String> = HashSet::new();
            for s in state.pty.list_sessions() {
                if s.project_id == project.id {
                    existing_titles.insert(s.title);
                }
            }
            for t in task_store::load_tasks() {
                if t.project_id == project.id {
                    existing_titles.insert(t.title);
                }
            }
            if !existing_titles.contains(&agent.name) {
                agent.name.clone()
            } else {
                let mut n = 2usize;
                loop {
                    let candidate = format!("{} #{}", agent.name, n);
                    if !existing_titles.contains(&candidate) {
                        break candidate;
                    }
                    n += 1;
                }
            }
        }
    };

    // Resolution priority: explicit session override -> project override -> agent default -> global default
    let mut effective_mode = proxy_mode
        .or_else(|| project.proxy_override.clone())
        .or_else(|| agent.default_proxy_mode.clone())
        .unwrap_or_else(|| cfg.default_proxy_mode.clone());
    if matches!(&effective_mode, ProxyMode::Custom { profile_id } if !cfg.proxy_profiles.iter().any(|p| &p.id == profile_id))
    {
        effective_mode = cfg.default_proxy_mode.clone();
    }
    if matches!(effective_mode, ProxyMode::SyncSystem) {
        env.system_proxy = refresh_system_proxy_in_state(&state);
    }

    let session_id = Uuid::new_v4().to_string();

    let (policy, ca_cert) = resolve_route_policy(&effective_mode, &cfg, &env.system_proxy)?;
    let needs_router = matches!(
        effective_mode,
        ProxyMode::SyncSystem | ProxyMode::Custom { .. }
    );
    let local_port = if needs_router {
        Some(
            state
                .proxy
                .ensure_session_router(&session_id, policy.clone())
                .await?,
        )
    } else {
        None
    };

    let hook_ep = {
        let guard = state.hook_server.lock().unwrap_or_else(|e| e.into_inner());
        guard.as_ref().map(|h| (h.port, h.token.clone()))
    };
    let hook_ep_ref = hook_ep.as_ref().map(|(p, t)| (*p, t.as_str()));

    let override_args = match launch_mode.unwrap_or_default() {
        LaunchMode::ContinueLast if !agent.resume_args.is_empty() => {
            Some(agent.resume_args.as_slice())
        }
        LaunchMode::PickHistory if !agent.pick_args.is_empty() => Some(agent.pick_args.as_slice()),
        LaunchMode::PickHistory if !agent.resume_args.is_empty() => {
            Some(agent.resume_args.as_slice())
        }
        _ => None,
    };

    let spawn_res = state.pty.spawn_session(
        &app,
        session_id.clone(),
        project.id,
        &agent,
        &cfg.agents,
        resolved_title,
        has_custom_title,
        None,
        override_args,
        initial_command.as_deref(),
        &project.path,
        &env.shell,
        &env.shell_path_env,
        effective_mode,
        local_port,
        &policy.no_proxy_rules,
        ca_cert.as_deref(),
        hook_ep_ref,
        cols.unwrap_or(110),
        rows.unwrap_or(32),
    );

    let info = match spawn_res {
        Ok(info) => info,
        Err(err) => {
            if needs_router {
                state.proxy.remove_session(&session_id).await;
            }
            return Err(err);
        }
    };

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let _ = task_store::upsert_task(PersistedTask::from_session(&info, now));

    Ok(info)
}

#[tauri::command]
async fn resume_session(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    session_id: String,
    continue_conversation: bool,
    cols: Option<u16>,
    rows: Option<u16>,
) -> Result<SessionInfo, String> {
    let op_lock = state.session_op_lock(&session_id).await;
    let _op_guard = op_lock.lock().await;

    let (cfg, mut env) = {
        let c = state
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let e = state.env.lock().unwrap_or_else(|e| e.into_inner()).clone();
        (c, e)
    };

    // 1) Validate persisted task, working directory, and proxy policy BEFORE destroying live session/snapshot
    let persisted = task_store::load_tasks()
        .into_iter()
        .find(|t| t.id == session_id)
        .ok_or_else(|| format!("Persisted task not found: {session_id}"))?;

    let effective_cwd = if Path::new(&persisted.cwd).is_dir() {
        persisted.cwd.clone()
    } else if let Some(proj) = cfg.projects.iter().find(|p| p.id == persisted.project_id) {
        if Path::new(&proj.path).is_dir() {
            proj.path.clone()
        } else {
            return Err(format!(
                "Working directory no longer exists: {}",
                persisted.cwd
            ));
        }
    } else {
        return Err(format!(
            "Working directory no longer exists: {}",
            persisted.cwd
        ));
    };

    let agent = cfg
        .agents
        .iter()
        .find(|a| a.id == persisted.agent_id)
        .cloned()
        .unwrap_or_else(|| models::default_agent_presets().into_iter().last().unwrap());

    let effective_proxy_mode = match &persisted.proxy_mode {
        ProxyMode::Custom { profile_id }
            if !cfg.proxy_profiles.iter().any(|p| &p.id == profile_id) =>
        {
            cfg.default_proxy_mode.clone()
        }
        other => other.clone(),
    };
    if matches!(effective_proxy_mode, ProxyMode::SyncSystem) {
        env.system_proxy = refresh_system_proxy_in_state(&state);
    }

    let (policy, ca_cert) = resolve_route_policy(&effective_proxy_mode, &cfg, &env.system_proxy)?;

    // 2) Now safely tear down any prior live handle before respawning under the same task id
    state.pty.close_session(&session_id);
    state.proxy.remove_session(&session_id).await;
    if !continue_conversation {
        task_store::remove_snapshot(&session_id);
    }

    let needs_router = matches!(
        effective_proxy_mode,
        ProxyMode::SyncSystem | ProxyMode::Custom { .. }
    );
    let local_port = if needs_router {
        Some(
            state
                .proxy
                .ensure_session_router(&session_id, policy.clone())
                .await?,
        )
    } else {
        None
    };

    let override_args = if continue_conversation && !agent.resume_args.is_empty() {
        Some(agent.resume_args.as_slice())
    } else {
        None
    };

    let hook_ep = {
        let guard = state.hook_server.lock().unwrap_or_else(|e| e.into_inner());
        guard.as_ref().map(|h| (h.port, h.token.clone()))
    };
    let hook_ep_ref = hook_ep.as_ref().map(|(p, t)| (*p, t.as_str()));

    let spawn_res = state.pty.spawn_session(
        &app,
        persisted.id.clone(),
        persisted.project_id.clone(),
        &agent,
        &cfg.agents,
        persisted.title.clone(),
        persisted.custom_title,
        Some(persisted.created_at),
        override_args,
        None,
        &effective_cwd,
        &env.shell,
        &env.shell_path_env,
        effective_proxy_mode,
        local_port,
        &policy.no_proxy_rules,
        ca_cert.as_deref(),
        hook_ep_ref,
        cols.unwrap_or(110),
        rows.unwrap_or(32),
    );

    let info = match spawn_res {
        Ok(info) => info,
        Err(err) => {
            if needs_router {
                state.proxy.remove_session(&session_id).await;
            }
            return Err(err);
        }
    };

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let _ = task_store::upsert_task(PersistedTask::from_session(&info, now));

    Ok(info)
}

#[tauri::command]
fn get_session_snapshot(session_id: String) -> Option<String> {
    task_store::load_snapshot_b64(&session_id)
}

#[tauri::command]
fn sync_live_session_view(state: State<'_, Arc<AppState>>, session_id: String) -> Option<String> {
    // Prefer live in-memory PTY output tail over potentially stale disk snapshots
    let tail = state.pty.nudge_redraw(&session_id);
    tail.or_else(|| task_store::load_snapshot_b64(&session_id))
}

#[tauri::command]
fn save_session_snapshot(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    content: String,
) -> Result<(), String> {
    task_store::save_clean_snapshot(&session_id, &content)?;
    state.pty.mark_clean_snapshot(&session_id);
    Ok(())
}

#[tauri::command]
fn reorder_tasks(ordered_ids: Vec<String>) -> Result<(), String> {
    task_store::reorder_tasks(&ordered_ids)
}

#[tauri::command]
fn move_task_to_project(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    target_project_id: String,
    ordered_ids: Option<Vec<String>>,
) -> Result<SessionInfo, String> {
    let exists = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .projects
        .iter()
        .any(|p| p.id == target_project_id);
    if !exists {
        return Err(format!("Target project not found: {target_project_id}"));
    }

    let live_updated = state
        .pty
        .move_session_project(&session_id, &target_project_id);
    let persisted =
        task_store::move_task_project(&session_id, &target_project_id, ordered_ids.as_deref())?;

    if let Some(info) = live_updated {
        Ok(info)
    } else if let Some(task) = persisted {
        Ok(task.to_stopped_session_info())
    } else {
        Err(format!("Task not found: {session_id}"))
    }
}

#[tauri::command]
fn rename_session(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    title: String,
) -> Result<SessionInfo, String> {
    if state.pty.get_session_info(&session_id).is_some() {
        return state.pty.rename_session(&session_id, title);
    }
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err("Task title cannot be empty".to_string());
    }
    task_store::update_task_title(&session_id, trimmed, true);
    let updated = task_store::load_tasks()
        .into_iter()
        .find(|t| t.id == session_id)
        .ok_or_else(|| format!("Session not found: {session_id}"))?;
    Ok(updated.to_stopped_session_info())
}

#[tauri::command]
fn write_session_input(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    session_id: String,
    data: String,
) -> Result<(), String> {
    state.pty.write_input(&app, &session_id, &data)
}

#[tauri::command]
fn resize_session(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    state.pty.resize(&session_id, cols, rows)
}

#[tauri::command]
fn clear_session_attention(app: AppHandle, state: State<'_, Arc<AppState>>, session_id: String) {
    state.pty.clear_attention(&app, &session_id);
}

#[tauri::command]
async fn close_session(state: State<'_, Arc<AppState>>, session_id: String) -> Result<(), String> {
    let op_lock = state.session_op_lock(&session_id).await;
    let _op_guard = op_lock.lock().await;
    state.pty.close_session(&session_id);
    state.proxy.remove_session(&session_id).await;
    let _ = task_store::remove_task(&session_id);
    state.session_ops.lock().await.remove(&session_id);
    Ok(())
}

/// Hot-switches the active proxy mode for a running session without restarting the CLI process
/// when the session is wired to Breso's local proxy router and no env/CA change is needed.
#[tauri::command]
async fn switch_session_proxy(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    proxy_mode: ProxyMode,
) -> Result<SwitchProxyResponse, String> {
    let (cfg, mut env) = {
        let c = state
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let e = state.env.lock().unwrap_or_else(|e| e.into_inner()).clone();
        (c, e)
    };
    if matches!(proxy_mode, ProxyMode::SyncSystem) {
        env.system_proxy = refresh_system_proxy_in_state(&state);
    }

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    if let Some(existing) = state.pty.get_session_info(&session_id) {
        let (policy, new_ca_cert) = resolve_route_policy(&proxy_mode, &cfg, &env.system_proxy)?;
        let prev_ca_cert = match &existing.proxy_mode {
            ProxyMode::Custom { profile_id } => cfg
                .proxy_profiles
                .iter()
                .find(|p| &p.id == profile_id)
                .and_then(|p| p.ca_cert_path.clone()),
            _ => None,
        };
        let ca_changed = prev_ca_cert
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            != new_ca_cert
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());

        let switching_to_shell_inherit = matches!(proxy_mode, ProxyMode::InheritShell);
        let hot_switched = existing.router_wired && !switching_to_shell_inherit && !ca_changed;

        let updated_port = if existing.router_wired {
            let port = state
                .proxy
                .ensure_session_router(&session_id, policy.clone())
                .await?;
            state
                .proxy
                .update_session_policy(&session_id, policy)
                .await?;
            Some(port)
        } else {
            None
        };

        state
            .pty
            .update_session_proxy_mode(&session_id, proxy_mode, updated_port);

        let session = state
            .pty
            .get_session_info(&session_id)
            .ok_or_else(|| format!("Session not found: {session_id}"))?;
        let _ = task_store::upsert_task(PersistedTask::from_session(&session, now));

        let note = if hot_switched {
            None
        } else if switching_to_shell_inherit && existing.router_wired {
            Some(
                "Saved Follow Terminal mode. Restart the task to clear Breso's local proxy env vars and use your shell proxy."
                    .to_string(),
            )
        } else if ca_changed {
            Some(
                "Proxy updated, but this profile uses a different custom CA certificate. Restart the task to apply CA env vars."
                    .to_string(),
            )
        } else {
            Some(
                "Proxy saved. Restart the task to apply (tasks started in System/Custom mode support zero-restart hot-switching)."
                    .to_string(),
            )
        };

        return Ok(SwitchProxyResponse {
            session,
            hot_switched,
            note,
        });
    }

    // Stopped/restored task: update persisted proxy mode for when it is resumed
    let mut persisted = task_store::load_tasks()
        .into_iter()
        .find(|t| t.id == session_id)
        .ok_or_else(|| format!("Session not found: {session_id}"))?;
    persisted.proxy_mode = proxy_mode;
    persisted.last_active_at = now;
    task_store::upsert_task(persisted.clone())?;

    Ok(SwitchProxyResponse {
        session: persisted.to_stopped_session_info(),
        hot_switched: false,
        note: Some("Proxy saved for next Resume.".to_string()),
    })
}

/// User-triggered connectivity diagnostics using the exact same proxy router logic as CLI sessions.
#[tauri::command]
async fn probe_proxy_mode(
    state: State<'_, Arc<AppState>>,
    proxy_mode: ProxyMode,
) -> Result<Vec<ProxyProbeResult>, String> {
    let (cfg, mut env) = {
        let c = state
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let e = state.env.lock().unwrap_or_else(|e| e.into_inner()).clone();
        (c, e)
    };
    if matches!(proxy_mode, ProxyMode::SyncSystem) {
        env.system_proxy = refresh_system_proxy_in_state(&state);
    }

    let policy = match &proxy_mode {
        ProxyMode::InheritShell => {
            // Honestly test the user's detected shell proxy env vars instead of silently forcing Direct
            let shell_url = env
                .shell_proxies
                .https_proxy
                .as_deref()
                .or(env.shell_proxies.http_proxy.as_deref())
                .or(env.shell_proxies.all_proxy.as_deref());
            let upstream = match shell_url {
                Some(u) => proxy_router::parse_upstream_url(u)?,
                None => proxy_router::UpstreamTarget::Direct,
            };
            let mut rules = cfg.no_proxy_rules.clone();
            if let Some(shell_np) = &env.shell_proxies.no_proxy {
                for r in shell_np.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    if !rules.iter().any(|x| x.eq_ignore_ascii_case(r)) {
                        rules.push(r.to_string());
                    }
                }
            }
            proxy_router::RoutePolicy {
                upstream,
                no_proxy_rules: rules,
            }
        }
        _ => resolve_route_policy(&proxy_mode, &cfg, &env.system_proxy)?.0,
    };

    let targets = [
        ("api.anthropic.com", 443),
        ("api.openai.com", 443),
        ("generativelanguage.googleapis.com", 443),
    ];

    let mut handles = Vec::new();
    for (host, port) in targets {
        let upstream = policy.upstream.clone();
        let rules = policy.no_proxy_rules.clone();
        handles.push(tokio::spawn(async move {
            probe_target(&upstream, &rules, host, port).await
        }));
    }

    let mut results = Vec::new();
    for h in handles {
        if let Ok(r) = h.await {
            results.push(r);
        }
    }
    Ok(results)
}

#[tauri::command]
async fn open_in_external_terminal(
    state: State<'_, Arc<AppState>>,
    project_id: String,
    agent_id: String,
    terminal: ExternalTerminalKind,
    proxy_mode: ProxyMode,
    cwd: Option<String>,
) -> Result<(), String> {
    let (cfg, mut env) = {
        let c = state
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let e = state.env.lock().unwrap_or_else(|e| e.into_inner()).clone();
        (c, e)
    };

    let project = cfg
        .projects
        .iter()
        .find(|p| p.id == project_id)
        .ok_or_else(|| format!("Project not found: {project_id}"))?
        .clone();

    let agent = cfg
        .agents
        .iter()
        .find(|a| a.id == agent_id)
        .ok_or_else(|| format!("Agent preset not found: {agent_id}"))?
        .clone();

    let effective_cwd = cwd
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty() && Path::new(p).is_dir())
        .unwrap_or(&project.path);

    if matches!(proxy_mode, ProxyMode::SyncSystem) {
        env.system_proxy = refresh_system_proxy_in_state(&state);
    }

    // Pass the REAL upstream proxy URL directly so external terminals remain 100% functional
    // even after Breso is closed (no dependency on Breso's in-process local proxy sockets).
    let (policy, ca_cert) = resolve_route_policy(&proxy_mode, &cfg, &env.system_proxy)?;
    let upstream_url: Option<String> = match &proxy_mode {
        ProxyMode::InheritShell | ProxyMode::Direct => None,
        ProxyMode::SyncSystem => env.system_proxy.primary_upstream(),
        ProxyMode::Custom { profile_id } => cfg
            .proxy_profiles
            .iter()
            .find(|p| &p.id == profile_id)
            .map(|p| p.upstream_url.clone()),
    };

    external_terminal::open_in_external_terminal(&external_terminal::ExternalLaunchParams {
        terminal: &terminal,
        custom_template: cfg.terminal_config.custom_command_template.as_deref(),
        cwd: effective_cwd,
        agent: &agent,
        proxy_mode: &proxy_mode,
        upstream_proxy_url: upstream_url.as_deref(),
        no_proxy_rules: &policy.no_proxy_rules,
        ca_cert_path: ca_cert.as_deref(),
    })
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    let parsed = url::Url::parse(url.trim()).map_err(|e| format!("Invalid URL: {e}"))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => return Err(format!("Blocked non-HTTP(S) URL scheme: {other}")),
    }
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("/usr/bin/open");
        c.arg(parsed.as_str());
        c
    };
    #[cfg(not(target_os = "macos"))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(parsed.as_str());
        c
    };
    cmd.spawn()
        .map_err(|e| format!("Failed opening URL in browser: {e}"))?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut initial_config = config_store::load_config();
    let detected_env = env_probe::probe_environment(&initial_config.agents);

    // On first launch (when no config file exists yet), initialize default proxy mode smartly
    if config_store::config_file_path()
        .map(|p| !p.exists())
        .unwrap_or(false)
    {
        initial_config.default_proxy_mode = detected_env.recommended_mode.clone();
    }

    let state = Arc::new(AppState {
        config: Mutex::new(initial_config),
        env: Mutex::new(detected_env),
        pty: PtyManager::new(),
        proxy: ProxyRouterManager::new(),
        hook_server: Mutex::new(None),
        session_ops: tokio::sync::Mutex::new(HashMap::new()),
        shutdown_done: AtomicBool::new(false),
    });

    // Clean up proxy router socket automatically when any PTY exits naturally
    let state_for_eof = Arc::clone(&state);
    state.pty.set_eof_cleanup(Arc::new(move |sid| {
        let st = Arc::clone(&state_for_eof);
        tauri::async_runtime::spawn(async move {
            st.proxy.remove_session(&sid).await;
        });
    }));

    let state_for_setup = Arc::clone(&state);
    let state_for_exit = Arc::clone(&state);

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(state)
        .setup(move |app| {
            // Start ephemeral loopback hook receiver for session-scoped agent lifecycle hooks
            let app_for_hooks = app.handle().clone();
            let state_for_hooks = Arc::clone(&state_for_setup);
            if let Ok(server) = tauri::async_runtime::block_on(HookServer::start(Arc::new(
                move |sid, run_id, event| {
                    state_for_hooks.pty.apply_deterministic_status(
                        &app_for_hooks,
                        sid,
                        run_id,
                        event,
                    );
                },
            ))) {
                *state_for_setup
                    .hook_server
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(server);
            }

            // Lightweight background watcher: detect macOS System Proxy (Clash/Surge/etc.) toggles
            // and immediately push updated RoutePolicy to all active SyncSystem routers.
            let app_for_proxy_watch = app.handle().clone();
            let state_for_proxy_watch = Arc::clone(&state_for_setup);
            tauri::async_runtime::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(8));
                interval.tick().await; // skip immediate first tick (just probed at startup)
                loop {
                    interval.tick().await;
                    let Ok(fresh) =
                        tokio::task::spawn_blocking(env_probe::probe_macos_system_proxy).await
                    else {
                        continue;
                    };
                    let changed = {
                        let mut env = state_for_proxy_watch
                            .env
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let diff = env.system_proxy.http_enabled != fresh.http_enabled
                            || env.system_proxy.http_url != fresh.http_url
                            || env.system_proxy.https_enabled != fresh.https_enabled
                            || env.system_proxy.https_url != fresh.https_url
                            || env.system_proxy.socks_enabled != fresh.socks_enabled
                            || env.system_proxy.socks_url != fresh.socks_url
                            || env.system_proxy.pac_enabled != fresh.pac_enabled
                            || env.system_proxy.pac_url != fresh.pac_url
                            || env.system_proxy.exceptions != fresh.exceptions;
                        if diff {
                            env.system_proxy = fresh;
                            Some(env.clone())
                        } else {
                            None
                        }
                    };
                    if let Some(updated_env) = changed {
                        sync_live_proxy_routers(&state_for_proxy_watch).await;
                        let _ = app_for_proxy_watch.emit("env-updated", updated_env);
                    }
                }
            });

            #[cfg(target_os = "macos")]
            {
                let app_menu = SubmenuBuilder::new(app, "Breso")
                    .item(&PredefinedMenuItem::about(app, Some("About Breso"), None)?)
                    .separator()
                    .item(&PredefinedMenuItem::hide(app, Some("Hide Breso"))?)
                    .item(&PredefinedMenuItem::hide_others(app, None)?)
                    .item(&PredefinedMenuItem::show_all(app, None)?)
                    .separator()
                    .item(&PredefinedMenuItem::quit(app, Some("Quit Breso"))?)
                    .build()?;
                let edit_menu = SubmenuBuilder::new(app, "Edit")
                    .item(&PredefinedMenuItem::undo(app, None)?)
                    .item(&PredefinedMenuItem::redo(app, None)?)
                    .separator()
                    .item(&PredefinedMenuItem::cut(app, None)?)
                    .item(&PredefinedMenuItem::copy(app, None)?)
                    .item(&PredefinedMenuItem::paste(app, None)?)
                    .item(&PredefinedMenuItem::select_all(app, None)?)
                    .build()?;
                // Deliberately omit `PredefinedMenuItem::close_window` so Cmd+W routes cleanly
                // to closing the active task tab rather than being intercepted by AppKit.
                let window_menu = SubmenuBuilder::new(app, "Window")
                    .item(&PredefinedMenuItem::minimize(app, None)?)
                    .item(&PredefinedMenuItem::maximize(app, None)?)
                    .build()?;
                let menu = MenuBuilder::new(app)
                    .items(&[&app_menu, &edit_menu, &window_menu])
                    .build()?;
                app.set_menu(menu)?;
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            #[cfg(target_os = "macos")]
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // Use app-level hide (equivalent to Cmd+H) rather than window.hide():
                // both Cmd+Tab and clicking the Dock icon natively unhide & focus the app,
                // while all running agents stay alive. Cmd+Q exits cleanly and saves snapshots.
                api.prevent_close();
                let _ = window.app_handle().hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_bootstrap,
            refresh_environment,
            get_project_branch,
            add_project,
            remove_project,
            save_proxy_profile,
            delete_proxy_profile,
            save_sidebar_layout,
            save_app_config,
            create_session,
            resume_session,
            get_session_snapshot,
            sync_live_session_view,
            save_session_snapshot,
            reorder_tasks,
            move_task_to_project,
            rename_session,
            write_session_input,
            resize_session,
            clear_session_attention,
            close_session,
            switch_session_proxy,
            probe_proxy_mode,
            open_in_external_terminal,
            open_external_url,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Breso")
        .run(move |app_handle, event| match event {
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => {
                let _ = app_handle.show();
                if let Some(win) = app_handle.get_webview_window("main") {
                    let _ = win.unminimize();
                    let _ = win.show();
                    let _ = win.set_focus();
                }
            }
            tauri::RunEvent::Exit if !state_for_exit.shutdown_done.swap(true, Ordering::SeqCst) => {
                state_for_exit.pty.close_all();
                if let Some(h) = state_for_exit
                    .hook_server
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                {
                    h.shutdown();
                }
                tauri::async_runtime::block_on(state_for_exit.proxy.shutdown_all());
            }
            _ => {}
        });
}
