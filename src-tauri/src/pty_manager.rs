use crate::git_info;
use crate::hook_server::DeterministicStatus;
use crate::models::{
    AgentPreset, PersistedTask, ProxyMode, RuntimeKind, SessionInfo, SessionStatus,
};
use crate::pty_protocol::{
    extract_osc7_cwd, extract_osc_status, extract_osc_title, sanitize_auto_title, BelOscState,
    OutputActivityTracker, PromptInputCapture,
};
use crate::pty_shell::{
    apply_env_directly, build_non_zsh_launch_snippet, create_zsh_wrapper, inspect_foreground_agent,
    is_process_alive, write_session_hook_args, ZshWrapperParams,
};
use crate::task_store::{self, MAX_SNAPSHOT_BYTES};
use base64::Engine;
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};

pub use crate::pty_shell::shell_quote;

pub type SessionCleanupCallback = Arc<dyn Fn(String) + Send + Sync>;

#[derive(Debug, Clone, Serialize)]
pub struct PtyOutputPayload {
    pub session_id: String,
    /// Base64-encoded raw terminal bytes (lossless ANSI/UTF-8)
    pub data_b64: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionStatusPayload {
    pub session_id: String,
    pub status: SessionStatus,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionTitlePayload {
    pub session_id: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionMetaPayload {
    pub session_id: String,
    pub cwd: String,
    pub git_branch: Option<String>,
    pub agent_id: String,
    pub agent_name: String,
    pub title: String,
}

static NEXT_RUN_ID: AtomicU64 = AtomicU64::new(1);

struct LivePtySession {
    run_id: u64,
    info: SessionInfo,
    /// Persistent primary agent identity so exiting an agent back to shell never downgrades tasks.json.
    primary_agent_id: String,
    primary_agent_name: String,
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    child: Option<Box<dyn portable_pty::Child + Send + Sync>>,
    zdotdir: Option<PathBuf>,
    prompt_capture: PromptInputCapture,
    auto_titled_from_prompt: bool,
    output_tail: Arc<Mutex<Vec<u8>>>,
    activity: Arc<Mutex<OutputActivityTracker>>,
    /// True once the UI has persisted a clean xterm snapshot for this session.
    has_clean_ui_snapshot: Arc<AtomicBool>,
    /// True once a protocol/hook that reports `Working` (e.g. Claude `--settings` or OSC 7501) has fired.
    /// Completion-only hooks (e.g. Codex `notify`) do NOT set this, keeping `Idle -> Running` tracking alive.
    has_working_hook: Arc<AtomicBool>,
    /// True once any deterministic hook/protocol completion signal has been observed.
    has_done_hook: Arc<AtomicBool>,
}

impl LivePtySession {
    fn to_persisted_task(&self, now: u64) -> PersistedTask {
        let mut persisted = PersistedTask::from_session(&self.info, now);
        if persisted.agent_id == "shell" && self.primary_agent_id != "shell" {
            persisted.agent_id = self.primary_agent_id.clone();
            persisted.agent_name = self.primary_agent_name.clone();
        }
        persisted
    }
}

pub struct PtyManager {
    sessions: Arc<Mutex<HashMap<String, LivePtySession>>>,
    on_eof_cleanup: Mutex<Option<SessionCleanupCallback>>,
}

impl PtyManager {
    pub fn new() -> Self {
        Self::cleanup_stale_zdotdirs();
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            on_eof_cleanup: Mutex::new(None),
        }
    }

    pub fn set_eof_cleanup(&self, cb: SessionCleanupCallback) {
        *self
            .on_eof_cleanup
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    pub fn mark_clean_snapshot(&self, session_id: &str) {
        let guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(sess) = guard.get(session_id) {
            sess.has_clean_ui_snapshot.store(true, Ordering::Relaxed);
        }
    }

    /// Removes orphaned temporary ZDOTDIR wrappers left behind if a previous Breso process crashed.
    pub fn cleanup_stale_zdotdirs() {
        let tmp = std::env::temp_dir();
        let Ok(entries) = fs::read_dir(&tmp) else {
            return;
        };
        let my_pid = std::process::id();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            let Some(rest) = name_str.strip_prefix("breso-zdot-") else {
                continue;
            };
            let owner_alive = rest
                .split_once('-')
                .and_then(|(pid_part, _)| pid_part.parse::<u32>().ok())
                .map(|pid| pid == my_pid || is_process_alive(pid))
                .unwrap_or(false);
            if !owner_alive {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }

    pub fn list_sessions(&self) -> Vec<SessionInfo> {
        let guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let mut list: Vec<SessionInfo> = guard.values().map(|s| s.info.clone()).collect();
        list.sort_by_key(|s| s.created_at);
        list
    }

    pub fn get_session_info(&self, session_id: &str) -> Option<SessionInfo> {
        let guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        guard.get(session_id).map(|s| s.info.clone())
    }

    pub fn update_session_proxy_mode(
        &self,
        session_id: &str,
        mode: ProxyMode,
        local_port: Option<u16>,
    ) {
        let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(sess) = guard.get_mut(session_id) {
            sess.info.proxy_mode = mode;
            if local_port.is_some() {
                sess.info.local_proxy_port = local_port;
            }
        }
    }

    pub fn rename_session(&self, session_id: &str, title: String) -> Result<SessionInfo, String> {
        let trimmed = title.trim().to_string();
        let (info, should_persist) = {
            let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            let sess = guard
                .get_mut(session_id)
                .ok_or_else(|| format!("Session not found: {session_id}"))?;
            if !trimmed.is_empty() {
                sess.info.title = trimmed.clone();
                sess.info.custom_title = true;
                (sess.info.clone(), true)
            } else {
                (sess.info.clone(), false)
            }
        };
        if should_persist {
            task_store::update_task_title(session_id, &trimmed, true);
        }
        Ok(info)
    }

    pub fn move_session_project(
        &self,
        session_id: &str,
        target_project_id: &str,
    ) -> Option<SessionInfo> {
        let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(sess) = guard.get_mut(session_id) {
            sess.info.project_id = target_project_id.to_string();
            return Some(sess.info.clone());
        }
        None
    }

    /// Applies an authoritative status event received from a lifecycle hook (Claude/Codex).
    /// Respects `run_id` and never resurrects an `Exited` session.
    pub fn apply_deterministic_status(
        &self,
        app: &AppHandle,
        session_id: &str,
        run_id: Option<u64>,
        event: DeterministicStatus,
    ) {
        let next_status = {
            let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            let Some(sess) = guard.get_mut(session_id) else {
                return;
            };
            if let Some(expected_run) = run_id {
                if sess.run_id != expected_run {
                    return;
                }
            }
            if sess.info.status == SessionStatus::Exited || !sess.info.is_live {
                return;
            }
            apply_status_event_locked(sess, event, true)
        };

        if let Some(status) = next_status {
            let _ = app.emit(
                "session-status",
                SessionStatusPayload {
                    session_id: session_id.to_string(),
                    status,
                },
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_session(
        &self,
        app: &AppHandle,
        session_id: String,
        project_id: String,
        agent: &AgentPreset,
        known_agents: &[AgentPreset],
        title: String,
        custom_title: bool,
        created_at_override: Option<u64>,
        override_args: Option<&[String]>,
        initial_command: Option<&str>,
        cwd: &str,
        shell: &str,
        shell_path_env: &str,
        proxy_mode: ProxyMode,
        local_proxy_port: Option<u16>,
        no_proxy_rules: &[String],
        ca_cert_path: Option<&str>,
        hook_endpoint: Option<(u16, &str)>,
        cols: u16,
        rows: u16,
    ) -> Result<SessionInfo, String> {
        let run_id = NEXT_RUN_ID.fetch_add(1, Ordering::Relaxed);
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: rows.max(10),
                cols: cols.max(20),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("Failed to open PTY: {e}"))?;

        let is_zsh = shell.ends_with("zsh");
        let zdotdir = if is_zsh {
            Some(create_zsh_wrapper(&ZshWrapperParams {
                session_id: &session_id,
                run_id,
                proxy_mode: &proxy_mode,
                local_proxy_port,
                no_proxy_rules,
                ca_cert_path,
                agent,
                override_args,
                initial_command,
                hook_endpoint,
            })?)
        } else if hook_endpoint.is_some() && !agent.command.trim().is_empty() {
            let dir = std::env::temp_dir().join(format!(
                "breso-zdot-{}-{}-{}",
                std::process::id(),
                session_id,
                run_id
            ));
            if fs::create_dir_all(&dir).is_ok() {
                crate::config_store::restrict_dir_permissions(&dir);
                Some(dir)
            } else {
                None
            }
        } else {
            None
        };

        let mut cmd = CommandBuilder::new(shell);
        if is_zsh {
            cmd.arg("-il");
        } else {
            let hook_extra_args = zdotdir
                .as_deref()
                .map(|d| write_session_hook_args(d, &session_id, run_id, agent, hook_endpoint))
                .unwrap_or_default();
            if let Some(launch_snippet) = build_non_zsh_launch_snippet(
                shell,
                agent,
                &hook_extra_args,
                override_args,
                initial_command,
            ) {
                cmd.args(["-lc", &launch_snippet]);
            } else {
                cmd.arg("-l");
            }
        }
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "Breso");
        cmd.env("PATH", shell_path_env);
        let lang = std::env::var("LANG")
            .ok()
            .filter(|v| {
                v.to_ascii_uppercase().contains("UTF-8") || v.to_ascii_uppercase().contains("UTF8")
            })
            .unwrap_or_else(|| "en_US.UTF-8".to_string());
        cmd.env("LANG", &lang);
        cmd.env("LC_CTYPE", &lang);

        if is_zsh {
            if let Some(dir) = &zdotdir {
                if let Ok(orig) = std::env::var("ZDOTDIR") {
                    cmd.env("BRESO_ORIG_ZDOTDIR", orig);
                }
                cmd.env("ZDOTDIR", dir.to_string_lossy().to_string());
            }
        } else {
            apply_env_directly(
                &mut cmd,
                &proxy_mode,
                local_proxy_port,
                no_proxy_rules,
                ca_cert_path,
                agent,
            );
        }

        let mut child = match pair.slave.spawn_command(cmd) {
            Ok(c) => c,
            Err(e) => {
                if let Some(dir) = &zdotdir {
                    let _ = fs::remove_dir_all(dir);
                }
                return Err(format!("Failed to spawn shell '{shell}': {e}"));
            }
        };

        let mut reader = match pair.master.try_clone_reader() {
            Ok(r) => r,
            Err(e) => {
                let _ = child.kill();
                let _ = child.try_wait();
                if let Some(dir) = &zdotdir {
                    let _ = fs::remove_dir_all(dir);
                }
                return Err(format!("Failed to clone PTY reader: {e}"));
            }
        };
        let writer = match pair.master.take_writer() {
            Ok(w) => w,
            Err(e) => {
                let _ = child.kill();
                let _ = child.try_wait();
                if let Some(dir) = &zdotdir {
                    let _ = fs::remove_dir_all(dir);
                }
                return Err(format!("Failed to take PTY writer: {e}"));
            }
        };

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let router_wired = matches!(proxy_mode, ProxyMode::SyncSystem | ProxyMode::Custom { .. })
            && local_proxy_port.is_some();

        let is_default_title =
            title == agent.name || title.starts_with(&format!("{} #", agent.name));
        let already_prompt_titled = custom_title || !is_default_title;

        let info = SessionInfo {
            id: session_id.clone(),
            project_id,
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
            title,
            custom_title,
            cwd: cwd.to_string(),
            git_branch: git_info::read_git_branch(cwd),
            runtime: RuntimeKind::BuiltinPty,
            status: SessionStatus::Starting,
            proxy_mode,
            local_proxy_port,
            router_wired,
            is_live: true,
            created_at: created_at_override.unwrap_or(now),
        };

        let shell_pid = child.process_id().map(|p| p as i32);
        let started_at = Instant::now();
        let activity_tracker = Arc::new(Mutex::new(OutputActivityTracker::new(started_at)));
        let output_tail = Arc::new(Mutex::new(Vec::<u8>::with_capacity(8192)));
        let snapshot_dirty = Arc::new(AtomicBool::new(false));
        let has_clean_ui_snapshot = Arc::new(AtomicBool::new(false));
        let has_working_hook = Arc::new(AtomicBool::new(false));
        let has_done_hook = Arc::new(AtomicBool::new(false));
        let master_arc = Arc::new(Mutex::new(pair.master));
        let writer_arc = Arc::new(Mutex::new(writer));
        let agents_catalog = known_agents.to_vec();
        let eof_cleanup_cb = self
            .on_eof_cleanup
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

        {
            let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            guard.insert(
                session_id.clone(),
                LivePtySession {
                    run_id,
                    info: info.clone(),
                    primary_agent_id: agent.id.clone(),
                    primary_agent_name: agent.name.clone(),
                    master: Arc::clone(&master_arc),
                    writer: Arc::clone(&writer_arc),
                    child: Some(child),
                    zdotdir,
                    prompt_capture: PromptInputCapture::default(),
                    auto_titled_from_prompt: already_prompt_titled,
                    output_tail: Arc::clone(&output_tail),
                    activity: Arc::clone(&activity_tracker),
                    has_clean_ui_snapshot: Arc::clone(&has_clean_ui_snapshot),
                    has_working_hook: Arc::clone(&has_working_hook),
                    has_done_hook: Arc::clone(&has_done_hook),
                },
            );
        }

        // Dedicated reader thread streaming raw PTY bytes lossless via base64
        let app_reader = app.clone();
        let sessions_ref = Arc::clone(&self.sessions);
        let sid_reader = session_id.clone();
        let activity_ref = Arc::clone(&activity_tracker);
        let tail_ref = Arc::clone(&output_tail);
        let dirty_reader = Arc::clone(&snapshot_dirty);
        let clean_snap_reader = Arc::clone(&has_clean_ui_snapshot);
        let working_hook_reader = Arc::clone(&has_working_hook);

        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut osc_carry = Vec::<u8>::new();
            let mut osc7_carry = Vec::<u8>::new();
            let mut osc_status_carry = Vec::<u8>::new();
            let mut bel_osc_state = BelOscState::default();
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        let (is_current, reaped_child, cleanup_zdotdir) = {
                            let mut guard = sessions_ref.lock().unwrap_or_else(|e| e.into_inner());
                            match guard.get_mut(&sid_reader) {
                                Some(s) if s.run_id == run_id => {
                                    s.info.is_live = false;
                                    s.info.status = SessionStatus::Exited;
                                    (true, s.child.take(), s.zdotdir.take())
                                }
                                _ => (false, None, None),
                            }
                        };
                        if let Some(mut c) = reaped_child {
                            reap_child_process(&mut c);
                        }
                        if let Some(dir) = cleanup_zdotdir {
                            let _ = fs::remove_dir_all(dir);
                        }
                        if is_current {
                            if !clean_snap_reader.load(Ordering::Relaxed) {
                                let snap =
                                    tail_ref.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                let _ = task_store::save_raw_snapshot_fallback(&sid_reader, &snap);
                            }
                            let _ = app_reader.emit(
                                "session-status",
                                SessionStatusPayload {
                                    session_id: sid_reader.clone(),
                                    status: SessionStatus::Exited,
                                },
                            );
                            if let Some(cb) = &eof_cleanup_cb {
                                cb(sid_reader.clone());
                            }
                        }
                        break;
                    }
                    Ok(n) => {
                        let (is_current, is_shell_now) = {
                            let guard = sessions_ref.lock().unwrap_or_else(|e| e.into_inner());
                            match guard.get(&sid_reader) {
                                Some(s) if s.run_id == run_id => (true, s.info.agent_id == "shell"),
                                _ => (false, false),
                            }
                        };
                        if !is_current {
                            break;
                        }
                        let chunk = &buf[..n];
                        let has_standalone_bel = bel_osc_state.scan_for_bel(chunk);
                        let has_working_sig = working_hook_reader.load(Ordering::Relaxed);
                        let is_working = if !has_working_sig && !is_shell_now {
                            let mut tracker =
                                activity_ref.lock().unwrap_or_else(|e| e.into_inner());
                            tracker.note_output(chunk, Instant::now())
                        } else {
                            false
                        };
                        {
                            let mut tail = tail_ref.lock().unwrap_or_else(|e| e.into_inner());
                            tail.extend_from_slice(chunk);
                            if tail.len() > MAX_SNAPSHOT_BYTES * 2 {
                                let drain_to = tail.len() - MAX_SNAPSHOT_BYTES;
                                tail.drain(..drain_to);
                            }
                        }
                        dirty_reader.store(true, Ordering::Relaxed);

                        for proto_status in extract_osc_status(&mut osc_status_carry, chunk) {
                            apply_deterministic_status_for_run(
                                &sessions_ref,
                                &app_reader,
                                &sid_reader,
                                run_id,
                                proto_status,
                            );
                        }

                        if let Some(osc_title) = extract_osc_title(&mut osc_carry, chunk) {
                            if let Some(clean) = sanitize_auto_title(&osc_title) {
                                maybe_set_auto_title(
                                    &sessions_ref,
                                    &app_reader,
                                    &sid_reader,
                                    run_id,
                                    clean,
                                );
                            }
                        }

                        if let Some(new_cwd) = extract_osc7_cwd(&mut osc7_carry, chunk) {
                            maybe_update_cwd(
                                &sessions_ref,
                                &app_reader,
                                &sid_reader,
                                run_id,
                                new_cwd,
                            );
                        }

                        let b64 = base64::engine::general_purpose::STANDARD.encode(chunk);
                        let _ = app_reader.emit(
                            "pty-output",
                            PtyOutputPayload {
                                session_id: sid_reader.clone(),
                                data_b64: b64,
                            },
                        );

                        if !working_hook_reader.load(Ordering::Relaxed) && !is_shell_now {
                            if has_standalone_bel {
                                activity_ref
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .clear_running();
                                set_status_if_run(
                                    &sessions_ref,
                                    &app_reader,
                                    &sid_reader,
                                    run_id,
                                    SessionStatus::Attention,
                                );
                            } else if is_working {
                                set_status_if_run(
                                    &sessions_ref,
                                    &app_reader,
                                    &sid_reader,
                                    run_id,
                                    SessionStatus::Running,
                                );
                            }
                        }
                    }
                }
            }
        });

        // Lightweight monitor thread: git branch, foreground process group, Shell status, fallback idle
        let app_idle = app.clone();
        let sessions_idle = Arc::clone(&self.sessions);
        let sid_idle = session_id;
        let activity_idle = Arc::clone(&activity_tracker);
        let tail_idle = Arc::clone(&output_tail);
        let dirty_idle = Arc::clone(&snapshot_dirty);
        let clean_snap_idle = Arc::clone(&has_clean_ui_snapshot);
        let working_hook_idle = Arc::clone(&has_working_hook);
        let done_hook_idle = Arc::clone(&has_done_hook);

        std::thread::spawn(move || {
            let mut last_fg_pid: Option<i32> = None;
            let mut saw_agent_fg = false;
            loop {
                std::thread::sleep(Duration::from_millis(1200));
                let (current_status, current_cwd, mut current_agent_id, master_handle) = {
                    let guard = sessions_idle.lock().unwrap_or_else(|e| e.into_inner());
                    match guard.get(&sid_idle) {
                        Some(s) if s.run_id == run_id => (
                            s.info.status.clone(),
                            s.info.cwd.clone(),
                            s.info.agent_id.clone(),
                            Arc::clone(&s.master),
                        ),
                        _ => break,
                    }
                };
                if current_status == SessionStatus::Exited {
                    break;
                }
                #[cfg(unix)]
                let fg_pid = master_handle
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .process_group_leader();
                #[cfg(not(unix))]
                let fg_pid: Option<i32> = None;

                if dirty_idle.swap(false, Ordering::Relaxed)
                    && !clean_snap_idle.load(Ordering::Relaxed)
                {
                    let snap = tail_idle.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let _ = task_store::save_raw_snapshot_fallback(&sid_idle, &snap);
                }

                let fresh_branch = git_info::read_git_branch(&current_cwd);

                let mut detected_agent: Option<(String, String)> = None;
                let mut fg_changed = false;
                if fg_pid != last_fg_pid {
                    let had_prev_fg = last_fg_pid.is_some();
                    last_fg_pid = fg_pid;
                    fg_changed = had_prev_fg;
                    if let Some(pid) = fg_pid {
                        if Some(pid) == shell_pid {
                            if saw_agent_fg || started_at.elapsed() >= Duration::from_secs(4) {
                                detected_agent = Some(("shell".to_string(), "Shell".to_string()));
                            }
                        } else {
                            saw_agent_fg = true;
                            if let Some(matched) = inspect_foreground_agent(pid, &agents_catalog) {
                                detected_agent = Some(matched);
                            }
                        }
                    }
                }

                if let Some(updated_agent_id) = maybe_sync_live_meta(
                    &sessions_idle,
                    &app_idle,
                    &sid_idle,
                    run_id,
                    fresh_branch,
                    detected_agent,
                    &agents_catalog,
                ) {
                    if updated_agent_id != current_agent_id {
                        working_hook_idle.store(false, Ordering::Relaxed);
                        done_hook_idle.store(false, Ordering::Relaxed);
                        activity_idle
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .reset(Instant::now());
                        current_agent_id = updated_agent_id;
                    }
                } else if fg_changed && fg_pid == shell_pid && saw_agent_fg {
                    working_hook_idle.store(false, Ordering::Relaxed);
                    done_hook_idle.store(false, Ordering::Relaxed);
                }

                if current_agent_id == "shell" {
                    let shell_has_fg_cmd = fg_pid.is_some()
                        && fg_pid != shell_pid
                        && started_at.elapsed() >= Duration::from_secs(2);
                    if shell_has_fg_cmd {
                        activity_idle
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .note_running_external(Instant::now());
                        set_status_if_run(
                            &sessions_idle,
                            &app_idle,
                            &sid_idle,
                            run_id,
                            SessionStatus::Running,
                        );
                    } else if current_status == SessionStatus::Starting
                        && started_at.elapsed() >= Duration::from_millis(1600)
                    {
                        activity_idle
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clear_running_wall();
                        set_status_if_run(
                            &sessions_idle,
                            &app_idle,
                            &sid_idle,
                            run_id,
                            SessionStatus::Idle,
                        );
                    } else if current_status == SessionStatus::Running && fg_pid == shell_pid {
                        let ran_dur = activity_idle
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clear_running_wall();
                        let next = if ran_dur
                            .map(|d| d >= Duration::from_secs(2))
                            .unwrap_or(false)
                        {
                            SessionStatus::Attention
                        } else {
                            SessionStatus::Idle
                        };
                        set_status_if_run(&sessions_idle, &app_idle, &sid_idle, run_id, next);
                    }
                } else {
                    let has_working_sig = working_hook_idle.load(Ordering::Relaxed);
                    let quiet_for = activity_idle
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .last_substantive_output
                        .elapsed();
                    match current_status {
                        SessionStatus::Starting => {
                            if quiet_for >= Duration::from_millis(1800)
                                || started_at.elapsed() >= Duration::from_secs(4)
                            {
                                activity_idle
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .clear_running();
                                set_status_if_run(
                                    &sessions_idle,
                                    &app_idle,
                                    &sid_idle,
                                    run_id,
                                    SessionStatus::Idle,
                                );
                            }
                        }
                        SessionStatus::Running
                            if !has_working_sig && quiet_for >= Duration::from_millis(3000) =>
                        {
                            let ran_dur = activity_idle
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .clear_running();
                            let next = if ran_dur
                                .map(|d| d >= Duration::from_secs(2))
                                .unwrap_or(false)
                            {
                                SessionStatus::Attention
                            } else {
                                SessionStatus::Idle
                            };
                            set_status_if_run(&sessions_idle, &app_idle, &sid_idle, run_id, next);
                        }
                        _ => {}
                    }
                }
            }
        });

        Ok(info)
    }

    pub fn write_input(&self, app: &AppHandle, session_id: &str, data: &str) -> Result<(), String> {
        let (writer_arc, activity_arc) = {
            let guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            let sess = guard
                .get(session_id)
                .ok_or_else(|| format!("Session not found: {session_id}"))?;
            (Arc::clone(&sess.writer), Arc::clone(&sess.activity))
        };

        {
            let mut writer = writer_arc.lock().unwrap_or_else(|e| e.into_inner());
            writer
                .write_all(data.as_bytes())
                .map_err(|e| format!("Failed writing to PTY: {e}"))?;
            writer
                .flush()
                .map_err(|e| format!("Failed flushing PTY: {e}"))?;
        }
        activity_arc
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .note_input(data, Instant::now());

        let emitted_title = {
            let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(sess) = guard.get_mut(session_id) {
                if sess.info.agent_id != "shell"
                    && !sess.info.custom_title
                    && !sess.auto_titled_from_prompt
                {
                    if let Some(summary) = sess.prompt_capture.feed(data) {
                        sess.info.title = summary.clone();
                        sess.auto_titled_from_prompt = true;
                        Some(summary)
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            }
        };

        if let Some(title) = emitted_title {
            task_store::update_task_title(session_id, &title, false);
            let _ = app.emit(
                "session-title",
                SessionTitlePayload {
                    session_id: session_id.to_string(),
                    title,
                },
            );
        }
        Ok(())
    }

    pub fn resize(&self, session_id: &str, cols: u16, rows: u16) -> Result<(), String> {
        let (master_arc, activity_arc) = {
            let guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            let sess = guard
                .get(session_id)
                .ok_or_else(|| format!("Session not found: {session_id}"))?;
            (Arc::clone(&sess.master), Arc::clone(&sess.activity))
        };
        activity_arc
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .note_resize(Instant::now());
        master_arc
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .resize(PtySize {
                rows: rows.max(5),
                cols: cols.max(10),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("Failed resizing PTY: {e}"))?;
        Ok(())
    }

    /// Forces a live PTY foreground TUI to repaint by sending a spaced SIGWINCH bounce off-lock.
    pub fn nudge_redraw(&self, session_id: &str) -> Option<String> {
        let (master_arc, activity_arc, tail_arc) = {
            let guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            let sess = guard.get(session_id)?;
            (
                Arc::clone(&sess.master),
                Arc::clone(&sess.activity),
                Arc::clone(&sess.output_tail),
            )
        };
        activity_arc
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .note_resize(Instant::now());
        let orig_size = master_arc
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_size()
            .ok();
        if let Some(size) = orig_size {
            let bumped = PtySize {
                cols: if size.cols > 20 {
                    size.cols - 1
                } else {
                    size.cols + 1
                },
                ..size
            };
            let _ = master_arc
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .resize(bumped);
            std::thread::sleep(Duration::from_millis(35));
            let _ = master_arc
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .resize(size);
        }
        let tail_snapshot = tail_arc.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if tail_snapshot.is_empty() {
            None
        } else {
            let slice = if tail_snapshot.len() > MAX_SNAPSHOT_BYTES {
                let raw_tail = &tail_snapshot[tail_snapshot.len() - MAX_SNAPSHOT_BYTES..];
                match raw_tail.iter().position(|&b| b == b'\n') {
                    Some(pos) if pos + 1 < raw_tail.len() => &raw_tail[pos + 1..],
                    _ => raw_tail,
                }
            } else {
                tail_snapshot.as_slice()
            };
            Some(base64::engine::general_purpose::STANDARD.encode(slice))
        }
    }

    pub fn clear_attention(&self, app: &AppHandle, session_id: &str) {
        let cleared = {
            let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(sess) = guard.get_mut(session_id) {
                if sess.info.status == SessionStatus::Attention {
                    sess.info.status = SessionStatus::Idle;
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if cleared {
            let _ = app.emit(
                "session-status",
                SessionStatusPayload {
                    session_id: session_id.to_string(),
                    status: SessionStatus::Idle,
                },
            );
        }
    }

    pub fn close_session(&self, session_id: &str) {
        let removed = {
            let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            guard.remove(session_id)
        };
        if let Some(mut sess) = removed {
            terminate_session_tree(&mut sess);
        }
    }

    pub fn close_all(&self) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let drained: Vec<LivePtySession> = {
            let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            guard.drain().map(|(_, v)| v).collect()
        };
        if drained.is_empty() {
            return;
        }
        let batch: Vec<PersistedTask> = drained.iter().map(|s| s.to_persisted_task(now)).collect();
        let _ = task_store::upsert_tasks_batch(batch);

        for mut sess in drained {
            if !sess.has_clean_ui_snapshot.load(Ordering::Relaxed) {
                let snap = sess
                    .output_tail
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let _ = task_store::save_raw_snapshot_fallback(&sess.info.id, &snap);
            }
            terminate_session_tree(&mut sess);
        }
    }
}

fn terminate_session_tree(sess: &mut LivePtySession) {
    #[cfg(unix)]
    let fg_pgid = sess
        .master
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .process_group_leader();
    #[cfg(unix)]
    let shell_pid = sess.child.as_ref().and_then(|c| c.process_id());

    #[cfg(unix)]
    unsafe {
        if let Some(pgid) = fg_pgid {
            if pgid > 1 {
                libc::kill(-pgid, libc::SIGTERM);
            }
        }
        if let Some(pid) = shell_pid {
            if pid > 1 {
                libc::kill(-(pid as libc::pid_t), libc::SIGTERM);
            }
        }
    }

    if let Some(mut child) = sess.child.take() {
        let mut exited = false;
        for _ in 0..8 {
            if matches!(child.try_wait(), Ok(Some(_))) {
                exited = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        if !exited {
            #[cfg(unix)]
            unsafe {
                if let Some(pgid) = fg_pgid {
                    if pgid > 1 {
                        libc::kill(-pgid, libc::SIGKILL);
                    }
                }
                if let Some(pid) = shell_pid {
                    if pid > 1 {
                        libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
                    }
                }
            }
            let _ = child.kill();
            reap_child_process(&mut child);
        }
    }

    if let Some(dir) = sess.zdotdir.take() {
        let _ = fs::remove_dir_all(dir);
    }
}

fn reap_child_process(child: &mut Box<dyn portable_pty::Child + Send + Sync>) {
    for _ in 0..5 {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.try_wait();
}

fn apply_status_event_locked(
    sess: &mut LivePtySession,
    event: DeterministicStatus,
    from_hook: bool,
) -> Option<SessionStatus> {
    let target = match event {
        DeterministicStatus::Working => {
            sess.has_working_hook.store(true, Ordering::Relaxed);
            sess.activity
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .note_running_external(Instant::now());
            SessionStatus::Running
        }
        DeterministicStatus::Attention => {
            sess.has_done_hook.store(true, Ordering::Relaxed);
            sess.activity
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_running();
            SessionStatus::Attention
        }
        DeterministicStatus::Done => {
            sess.has_done_hook.store(true, Ordering::Relaxed);
            let was_running = sess.info.status == SessionStatus::Running;
            let is_completion_only_hook =
                from_hook && !sess.has_working_hook.load(Ordering::Relaxed);
            sess.activity
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_running();
            if was_running || is_completion_only_hook {
                SessionStatus::Attention
            } else {
                SessionStatus::Idle
            }
        }
        DeterministicStatus::Idle => {
            sess.activity
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_running();
            SessionStatus::Idle
        }
    };
    if sess.info.status != target {
        sess.info.status = target.clone();
        Some(target)
    } else {
        None
    }
}

fn apply_deterministic_status_for_run(
    sessions: &Arc<Mutex<HashMap<String, LivePtySession>>>,
    app: &AppHandle,
    session_id: &str,
    run_id: u64,
    event: DeterministicStatus,
) {
    let next_status = {
        let mut guard = sessions.lock().unwrap_or_else(|e| e.into_inner());
        let Some(sess) = guard.get_mut(session_id) else {
            return;
        };
        if sess.run_id != run_id || sess.info.status == SessionStatus::Exited || !sess.info.is_live
        {
            return;
        }
        apply_status_event_locked(sess, event, false)
    };
    if let Some(status) = next_status {
        let _ = app.emit(
            "session-status",
            SessionStatusPayload {
                session_id: session_id.to_string(),
                status,
            },
        );
    }
}

fn set_status_if_run(
    sessions: &Arc<Mutex<HashMap<String, LivePtySession>>>,
    app: &AppHandle,
    session_id: &str,
    run_id: u64,
    next: SessionStatus,
) {
    let changed = {
        let mut guard = sessions.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(sess) = guard.get_mut(session_id) {
            if sess.run_id == run_id && sess.info.status != next {
                sess.info.status = next.clone();
                true
            } else {
                false
            }
        } else {
            false
        }
    };

    if changed {
        let _ = app.emit(
            "session-status",
            SessionStatusPayload {
                session_id: session_id.to_string(),
                status: next,
            },
        );
    }
}

fn maybe_set_auto_title(
    sessions: &Arc<Mutex<HashMap<String, LivePtySession>>>,
    app: &AppHandle,
    session_id: &str,
    run_id: u64,
    title: String,
) {
    let changed = {
        let mut guard = sessions.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(sess) = guard.get_mut(session_id) {
            if sess.run_id != run_id || sess.info.agent_id == "shell" {
                false
            } else if !sess.info.custom_title
                && !sess.auto_titled_from_prompt
                && sess.info.title != title
            {
                sess.info.title = title.clone();
                true
            } else {
                false
            }
        } else {
            false
        }
    };
    if changed {
        task_store::update_task_title(session_id, &title, false);
        let _ = app.emit(
            "session-title",
            SessionTitlePayload {
                session_id: session_id.to_string(),
                title,
            },
        );
    }
}

fn maybe_update_cwd(
    sessions: &Arc<Mutex<HashMap<String, LivePtySession>>>,
    app: &AppHandle,
    session_id: &str,
    run_id: u64,
    new_cwd: String,
) {
    if !Path::new(&new_cwd).is_dir() {
        return;
    }
    let fresh_branch = git_info::read_git_branch(&new_cwd);
    let payload = {
        let mut guard = sessions.lock().unwrap_or_else(|e| e.into_inner());
        let Some(sess) = guard.get_mut(session_id) else {
            return;
        };
        if sess.run_id != run_id || sess.info.cwd == new_cwd {
            return;
        }
        sess.info.cwd = new_cwd;
        sess.info.git_branch = fresh_branch;
        SessionMetaPayload {
            session_id: session_id.to_string(),
            cwd: sess.info.cwd.clone(),
            git_branch: sess.info.git_branch.clone(),
            agent_id: sess.info.agent_id.clone(),
            agent_name: sess.info.agent_name.clone(),
            title: sess.info.title.clone(),
        }
    };
    task_store::update_task_meta(
        session_id,
        &payload.cwd,
        &payload.agent_id,
        &payload.agent_name,
        &payload.title,
    );
    let _ = app.emit("session-meta", payload);
}

fn maybe_sync_live_meta(
    sessions: &Arc<Mutex<HashMap<String, LivePtySession>>>,
    app: &AppHandle,
    session_id: &str,
    run_id: u64,
    fresh_branch: Option<String>,
    detected_agent: Option<(String, String)>,
    known_agents: &[AgentPreset],
) -> Option<String> {
    let mut persist_needed = false;
    let (updated_agent_id, payload) = {
        let mut guard = sessions.lock().unwrap_or_else(|e| e.into_inner());
        let sess = guard.get_mut(session_id)?;
        if sess.run_id != run_id {
            return None;
        }
        let mut changed = false;

        if sess.info.git_branch != fresh_branch {
            sess.info.git_branch = fresh_branch;
            changed = true;
        }

        if let Some((next_id, next_name)) = detected_agent {
            if sess.info.agent_id != next_id {
                let is_fallback_to_shell = next_id == "shell" && sess.primary_agent_id != "shell";
                let was_default_agent_title = !sess.info.custom_title
                    && !sess.auto_titled_from_prompt
                    && (sess.info.title == sess.info.agent_name
                        || sess
                            .info
                            .title
                            .starts_with(&format!("{} #", sess.info.agent_name))
                        || known_agents.iter().any(|a| a.name == sess.info.title));

                sess.info.agent_id = next_id.clone();
                sess.info.agent_name = next_name.clone();
                if !is_fallback_to_shell {
                    sess.primary_agent_id = next_id;
                    sess.primary_agent_name = next_name.clone();
                    if was_default_agent_title {
                        sess.info.title = next_name;
                    }
                    persist_needed = true;
                }
                changed = true;
            }
        }

        let current_agent = sess.info.agent_id.clone();
        if !changed {
            return Some(current_agent);
        }
        let meta = SessionMetaPayload {
            session_id: session_id.to_string(),
            cwd: sess.info.cwd.clone(),
            git_branch: sess.info.git_branch.clone(),
            agent_id: sess.info.agent_id.clone(),
            agent_name: sess.info.agent_name.clone(),
            title: sess.info.title.clone(),
        };
        (current_agent, meta)
    };

    if persist_needed {
        task_store::update_task_meta(
            session_id,
            &payload.cwd,
            &payload.agent_id,
            &payload.agent_name,
            &payload.title,
        );
    }
    let _ = app.emit("session-meta", payload);
    Some(updated_agent_id)
}
