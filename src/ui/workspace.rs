use crate::artifacts::{
    list_directory, read_file_preview, read_git_file_diff, read_workspace_file_activity,
    ChangeKind, DirEntryInfo, FileDiffPreview, FilePreview, WorkspaceFileActivity,
};
use crate::config_store;
use crate::env_probe;
use crate::external_terminal::{open_in_external_terminal, ExternalLaunchParams};
use crate::git_info::read_git_branch;
use crate::hook_server::HookServer;
use crate::iterm_profile::{load_iterm2_default_visual_profile, ItermVisualProfile};
use crate::models::{
    AppConfig, DetectedEnvironment, ExternalTerminalKind, LaunchMode, PersistedTask, Project,
    ProjectGroup, ProxyMode, ProxyProbeResult, ProxyProfile, SessionInfo, SessionStatus,
};
use crate::proxy_router::{resolve_route_policy, ProxyRouterManager, RoutePolicy};
use crate::pty_shell::has_agy_cached_conversation;
use crate::session_manager::{SessionManager, SpawnSessionRequest};
use crate::task_store;
use crate::themes::{self, TerminalTheme};
use crate::ui::terminal_view::{TerminalAppearance, TerminalView};
use crate::ui::text_input::TextInput;
use crate::ui::{palette, ThemeChrome};
use gpui::{
    actions, div, prelude::*, px, App, Context, Entity, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, MouseButton, PathPromptOptions, Render, Window,
};

actions!(breso, [OpenSettings]);
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const IDLE_FOLD_THRESHOLD: usize = 3;

struct PreparedProxy {
    local_port: Option<u16>,
    ca_cert_path: Option<String>,
    no_proxy_rules: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    Appearance,
    Proxy,
    ExternalTerminal,
    Shortcuts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RightPanelTab {
    Changes,
    Links,
    Files,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkSortMode {
    Recent,
    Host,
}

#[derive(Clone, Debug)]
pub enum ActiveModal {
    None,
    NewTask {
        project_id: String,
        launch_mode: LaunchMode,
    },
    QuickSwitcher {
        selected_idx: usize,
    },
    Settings {
        tab: SettingsTab,
    },
    ConfirmClose {
        session_id: String,
        title: String,
    },
    FilePreview(FilePreview),
    FileDiff(FileDiffPreview),
}

#[derive(Clone, Debug)]
pub enum ContextMenuKind {
    Project { project_id: String },
    Session { session_id: String },
    Group { group_id: String },
}

#[derive(Clone, Debug)]
pub struct DraggedProject {
    pub project_id: String,
    pub label: String,
}

#[derive(Clone, Debug)]
pub struct DraggedSession {
    pub session_id: String,
    pub label: String,
}

pub struct BresoWorkspace {
    pub runtime: Arc<tokio::runtime::Runtime>,
    pub config: AppConfig,
    pub env: DetectedEnvironment,
    pub proxy_manager: Arc<ProxyRouterManager>,
    pub hook_server: Option<Arc<HookServer>>,
    pub sessions: Arc<SessionManager>,
    pub tasks: Vec<PersistedTask>,
    pub project_branches: HashMap<String, Option<String>>,

    pub active_session_id: Option<String>,
    pub terminal_view: Entity<TerminalView>,
    pub root_focus: FocusHandle,

    // Sidebar state
    pub sidebar_open: bool,
    pub sidebar_filter_input: Entity<TextInput>,
    pub sidebar_filter: String,
    pub active_only: bool,
    pub expanded_idle_projects: HashSet<String>,
    pub renaming_session_id: Option<String>,
    pub rename_input: Entity<TextInput>,
    pub adding_group: bool,
    pub group_name_input: Entity<TextInput>,
    pub open_context_menu: Option<ContextMenuKind>,

    // Topbar menus
    pub proxy_menu_open: bool,
    pub external_menu_open: bool,

    // Right-hand orthogonal Changes / Links / Files panel
    pub right_panel_open: bool,
    pub right_panel_tab: RightPanelTab,
    pub right_filter_input: Entity<TextInput>,
    pub right_filter: String,
    pub link_sort: LinkSortMode,
    pub collapsed_right_sections: HashSet<&'static str>,
    pub expanded_dirs: HashSet<String>,
    pub dir_cache: HashMap<String, Vec<DirEntryInfo>>,
    pub workspace_activity: WorkspaceFileActivity,
    pub workspace_activity_cwd: String,

    // Modals & form inputs
    pub modal: ActiveModal,
    pub new_task_title_input: Entity<TextInput>,
    pub quick_switcher_input: Entity<TextInput>,
    pub quick_switcher_query: String,

    // Settings proxy profile draft & diagnostics
    pub proxy_name_input: Entity<TextInput>,
    pub proxy_url_input: Entity<TextInput>,
    pub proxy_ca_input: Entity<TextInput>,
    pub custom_term_input: Entity<TextInput>,
    pub probe_results: Vec<ProxyProbeResult>,
    pub probing: bool,

    // Font family, local iTerm2 visual profile & discovered system monospace/Nerd fonts
    pub iterm_profile: Option<ItermVisualProfile>,
    pub font_family: String,
    pub available_mono_fonts: Vec<String>,
    pub toast: Option<(String, bool, Instant)>,
    last_ui_version: u64,
}

impl BresoWorkspace {
    pub fn new(
        runtime: Arc<tokio::runtime::Runtime>,
        sessions: Arc<SessionManager>,
        proxy_manager: Arc<ProxyRouterManager>,
        installed_fonts: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let config = config_store::load_config();
        let tasks = task_store::load_tasks();

        // Start loopback HookServer for Claude Code & Codex deterministic status hooks
        let sessions_for_hook = Arc::clone(&sessions);
        let hook_server = runtime
            .block_on(HookServer::start(Arc::new(move |sid, run_id, sig| {
                sessions_for_hook.handle_hook_status(sid, run_id, sig);
            })))
            .ok()
            .map(Arc::new);

        // Pre-populate stopped sessions so persisted tasks & ANSI snapshots are immediately viewable
        for task in &tasks {
            sessions.ensure_stopped_session(task);
        }

        let mut project_branches = HashMap::new();
        for proj in &config.projects {
            project_branches.insert(proj.id.clone(), read_git_branch(&proj.path));
        }

        let initial_env = DetectedEnvironment {
            shell: std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string()),
            shell_path_env: std::env::var("PATH").unwrap_or_default(),
            shell_proxies: Default::default(),
            system_proxy: env_probe::probe_macos_system_proxy(),
            recommended_mode: ProxyMode::InheritShell,
            installed_terminals: vec![
                ExternalTerminalKind::Iterm2,
                ExternalTerminalKind::TerminalApp,
            ],
            detected_agents: config
                .agents
                .iter()
                .map(|a| crate::models::DetectedAgent {
                    id: a.id.clone(),
                    available: a.id == "shell",
                    resolved_path: None,
                })
                .collect(),
        };

        let weak_resume = cx.weak_entity();
        let weak_fontsize = cx.weak_entity();
        let iterm_profile = load_iterm2_default_visual_profile();
        let resolved_theme = themes::resolve_theme(&config.terminal_theme, iterm_profile.as_ref());
        let available_mono_fonts = themes::filter_mono_fonts(&installed_fonts);
        let default_font_family = iterm_profile
            .as_ref()
            .map(|p| p.font_family.clone())
            .unwrap_or_else(|| themes::pick_best_mono_font(&installed_fonts));
        let font_family = config
            .terminal_font_family
            .clone()
            .filter(|f| !f.trim().is_empty())
            .unwrap_or(default_font_family);
        let default_font_size = iterm_profile.as_ref().map(|p| p.font_size).unwrap_or(12.0);
        let font_size = config.terminal_font_size.unwrap_or(default_font_size);
        let line_spacing = config.terminal_line_spacing.unwrap_or_else(|| {
            iterm_profile
                .as_ref()
                .map(|p| p.vertical_spacing)
                .unwrap_or(1.0)
        });
        let terminal_view = cx.new(|cx| {
            TerminalView::new(
                TerminalAppearance {
                    theme: resolved_theme,
                    font_family: font_family.clone(),
                    font_size,
                    default_font_size,
                    line_spacing,
                },
                move |sid, window, cx| {
                    let _ = weak_resume.update(cx, |this, cx| {
                        this.resume_session(&sid, false, window, cx);
                    });
                },
                move |new_sz, cx| {
                    let _ = weak_fontsize.update(cx, |this, cx| {
                        this.config.terminal_font_size = Some(new_sz);
                        this.save_config_now(cx);
                    });
                },
                cx,
            )
        });

        let weak_filter = cx.weak_entity();
        let weak_filter_esc = cx.weak_entity();
        let sidebar_filter_input = cx.new(|cx| {
            TextInput::new("Filter projects & tasks...", cx)
                .with_font_size(11.5)
                .on_change(move |q, _w, cx| {
                    let text = q.to_string();
                    let _ = weak_filter.update(cx, |this, cx| {
                        this.sidebar_filter = text;
                        cx.notify();
                    });
                })
                .on_escape(move |window, cx| {
                    let _ = weak_filter_esc.update(cx, |this, cx| {
                        this.sidebar_filter.clear();
                        this.sidebar_filter_input.update(cx, |i, cx| i.clear(cx));
                        let fh = this.terminal_view.read(cx).focus_handle(cx);
                        fh.focus(window, cx);
                        cx.notify();
                    });
                })
        });

        let weak_rename_sub = cx.weak_entity();
        let weak_rename_esc = cx.weak_entity();
        let rename_input = cx.new(|cx| {
            TextInput::new("Task title...", cx)
                .with_font_size(12.0)
                .on_submit(move |val, window, cx| {
                    let v = val.to_string();
                    let _ = weak_rename_sub.update(cx, |this, cx| {
                        this.commit_rename(&v, window, cx);
                    });
                })
                .on_escape(move |window, cx| {
                    let _ = weak_rename_esc.update(cx, |this, cx| {
                        this.renaming_session_id = None;
                        let fh = this.terminal_view.read(cx).focus_handle(cx);
                        fh.focus(window, cx);
                        cx.notify();
                    });
                })
        });

        let weak_grp_sub = cx.weak_entity();
        let weak_grp_esc = cx.weak_entity();
        let group_name_input = cx.new(|cx| {
            TextInput::new("New group name...", cx)
                .with_font_size(11.5)
                .on_submit(move |val, _w, cx| {
                    let v = val.to_string();
                    let _ = weak_grp_sub.update(cx, |this, cx| {
                        this.create_project_group(&v, cx);
                    });
                })
                .on_escape(move |_w, cx| {
                    let _ = weak_grp_esc.update(cx, |this, cx| {
                        this.adding_group = false;
                        cx.notify();
                    });
                })
        });

        let weak_nt_sub = cx.weak_entity();
        let weak_nt_esc = cx.weak_entity();
        let new_task_title_input = cx.new(|cx| {
            TextInput::new("Optional task title (press Enter to launch)...", cx)
                .with_font_size(12.5)
                .on_submit(move |val, window, cx| {
                    let title = val.to_string();
                    let _ = weak_nt_sub.update(cx, |this, cx| {
                        this.submit_new_task_default_agent(title, window, cx);
                    });
                })
                .on_escape(move |window, cx| {
                    let _ = weak_nt_esc.update(cx, |this, cx| {
                        this.close_modal(window, cx);
                    });
                })
        });

        let weak_qs_chg = cx.weak_entity();
        let weak_qs_sub = cx.weak_entity();
        let weak_qs_esc = cx.weak_entity();
        let quick_switcher_input = cx.new(|cx| {
            TextInput::new("Jump to task or project...", cx)
                .with_font_size(13.5)
                .on_change(move |q, _w, cx| {
                    let text = q.to_string();
                    let _ = weak_qs_chg.update(cx, |this, cx| {
                        this.quick_switcher_query = text;
                        if let ActiveModal::QuickSwitcher { selected_idx } = &mut this.modal {
                            *selected_idx = 0;
                        }
                        cx.notify();
                    });
                })
                .on_submit(move |_q, window, cx| {
                    let _ = weak_qs_sub.update(cx, |this, cx| {
                        this.activate_quick_switcher_selection(window, cx);
                    });
                })
                .on_escape(move |window, cx| {
                    let _ = weak_qs_esc.update(cx, |this, cx| {
                        this.close_modal(window, cx);
                    });
                })
        });

        let proxy_name_input =
            cx.new(|cx| TextInput::new("Profile name (e.g. Clash)", cx).with_font_size(12.0));
        let proxy_url_input = cx.new(|cx| {
            TextInput::new("http://127.0.0.1:7897 or socks5://127.0.0.1:1080", cx)
                .with_font_size(12.0)
        });
        let proxy_ca_input =
            cx.new(|cx| TextInput::new("Optional CA cert path (.pem)", cx).with_font_size(12.0));
        let initial_custom_tpl = config
            .terminal_config
            .custom_command_template
            .clone()
            .unwrap_or_default();
        let custom_term_input = cx.new(|cx| {
            let mut input = TextInput::new("Custom terminal template ({cwd}, {command})", cx)
                .with_font_size(12.0);
            if !initial_custom_tpl.is_empty() {
                input.set_text(initial_custom_tpl, cx);
            }
            input
        });

        // Probe real login shell + installed agents asynchronously so window opens instantaneously
        let agents_for_probe = config.agents.clone();
        cx.spawn(async move |weak, cx| {
            let detected = cx
                .background_executor()
                .spawn(async move { env_probe::probe_environment(&agents_for_probe) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.env = detected;
                cx.notify();
            });
        })
        .detach();

        // Background UI state & toast sync (200ms) + macOS System Proxy watcher (every 8s)
        let sessions_for_poll = Arc::clone(&sessions);
        cx.spawn(async move |weak, cx| {
            let mut ticks: u64 = 0;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                ticks = ticks.wrapping_add(1);
                let current_ver = sessions_for_poll.ui_version.load(Ordering::Acquire);
                let ok = weak.update(cx, |this, cx| {
                    let mut dirty = false;
                    if current_ver != this.last_ui_version {
                        this.last_ui_version = current_ver;
                        dirty = true;
                    }
                    if let Some((_, _, at)) = this.toast {
                        if at.elapsed() > Duration::from_secs(4) {
                            this.toast = None;
                            dirty = true;
                        }
                    }
                    if dirty {
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    break;
                }

                // Every ~2.6s, refresh clean Git/workspace activity when right-hand panel is open
                if ticks.is_multiple_of(13) {
                    let maybe_target = weak
                        .update(cx, |this, _cx| {
                            if this.right_panel_open {
                                let cwd = this.active_session_info().map(|s| s.cwd)?;
                                let since = this.active_session_started_at();
                                Some((cwd, since))
                            } else {
                                None
                            }
                        })
                        .ok()
                        .flatten();
                    if let Some((cwd, since)) = maybe_target {
                        let cwd_bg = cwd.clone();
                        let fresh = cx
                            .background_executor()
                            .spawn(async move { read_workspace_file_activity(&cwd_bg, since) })
                            .await;
                        let _ = weak.update(cx, |this, cx| {
                            if this.active_session_info().map(|s| s.cwd).as_deref()
                                == Some(cwd.as_str())
                                && (this.workspace_activity != fresh
                                    || this.workspace_activity_cwd != cwd)
                            {
                                this.workspace_activity = fresh;
                                this.workspace_activity_cwd = cwd;
                                cx.notify();
                            }
                        });
                    }
                }

                // Every ~60s, persist clean ANSI snapshots for live sessions in the background
                if ticks.is_multiple_of(300) {
                    let sess_snap = Arc::clone(&sessions_for_poll);
                    cx.background_executor()
                        .spawn(async move {
                            sess_snap.snapshot_live_sessions();
                        })
                        .await;
                }

                // Every ~8s, refresh macOS system proxy and hot-push updates to live SyncSystem routers
                if ticks.is_multiple_of(40) {
                    let fresh_sys = cx
                        .background_executor()
                        .spawn(async move { env_probe::probe_macos_system_proxy() })
                        .await;
                    let _ = weak.update(cx, |this, cx| {
                        let old_up = this.env.system_proxy.primary_upstream();
                        let new_up = fresh_sys.primary_upstream();
                        let changed = old_up != new_up
                            || this.env.system_proxy.exceptions != fresh_sys.exceptions
                            || this.env.system_proxy.pac_enabled != fresh_sys.pac_enabled;
                        this.env.system_proxy = fresh_sys;
                        if changed {
                            this.sync_system_proxy_routers();
                            cx.notify();
                        }
                    });
                }
            }
        })
        .detach();

        let weak_rfilter = cx.weak_entity();
        let weak_rfilter_esc = cx.weak_entity();
        let right_filter_input = cx.new(|cx| {
            TextInput::new("Filter changes, links, files...", cx)
                .with_font_size(11.0)
                .on_change(move |q, _w, cx| {
                    let text = q.to_string();
                    let _ = weak_rfilter.update(cx, |this, cx| {
                        this.right_filter = text;
                        cx.notify();
                    });
                })
                .on_escape(move |window, cx| {
                    let _ = weak_rfilter_esc.update(cx, |this, cx| {
                        this.right_filter.clear();
                        this.right_filter_input.update(cx, |i, cx| i.clear(cx));
                        let fh = this.terminal_view.read(cx).focus_handle(cx);
                        fh.focus(window, cx);
                        cx.notify();
                    });
                })
        });

        let first_session_id = tasks.first().map(|t| t.id.clone());
        let mut ws = Self {
            runtime,
            config,
            env: initial_env,
            proxy_manager,
            hook_server,
            sessions,
            tasks,
            project_branches,
            active_session_id: first_session_id.clone(),
            terminal_view,
            root_focus: cx.focus_handle(),
            sidebar_open: true,
            sidebar_filter_input,
            sidebar_filter: String::new(),
            active_only: false,
            expanded_idle_projects: HashSet::new(),
            renaming_session_id: None,
            rename_input,
            adding_group: false,
            group_name_input,
            open_context_menu: None,
            proxy_menu_open: false,
            external_menu_open: false,
            right_panel_open: true,
            right_panel_tab: RightPanelTab::Changes,
            right_filter_input,
            right_filter: String::new(),
            link_sort: LinkSortMode::Recent,
            // Keep pre-existing Git changes / older folder files collapsed by default so This Session stays noise-free
            collapsed_right_sections: HashSet::from(["other_changes"]),
            expanded_dirs: HashSet::new(),
            dir_cache: HashMap::new(),
            workspace_activity: WorkspaceFileActivity::default(),
            workspace_activity_cwd: String::new(),
            modal: ActiveModal::None,
            new_task_title_input,
            quick_switcher_input,
            quick_switcher_query: String::new(),
            proxy_name_input,
            proxy_url_input,
            proxy_ca_input,
            custom_term_input,
            probe_results: Vec::new(),
            probing: false,
            iterm_profile,
            font_family,
            available_mono_fonts,
            toast: None,
            last_ui_version: 0,
        };

        if let Some(ref sid) = first_session_id {
            let sess = ws.sessions.get(sid);
            ws.terminal_view
                .update(cx, |tv, cx| tv.set_session(sess, cx));
        }
        // Populate initial right-hand Artifacts (git changes) & Files tree since panel opens by default
        ws.refresh_git_changes_now(cx);
        ws.refresh_active_files_root(cx);

        ws
    }

    pub fn set_toast(&mut self, msg: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        self.toast = Some((msg.into(), is_error, Instant::now()));
        cx.notify();
    }

    pub fn save_config_now(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = config_store::save_config(&self.config) {
            self.set_toast(format!("Failed saving config: {e}"), true, cx);
        }
    }

    pub fn all_session_infos(&self) -> Vec<SessionInfo> {
        let live_map = self.sessions.list_infos();
        let mut out = Vec::with_capacity(self.tasks.len());
        let mut seen = HashSet::new();
        for task in &self.tasks {
            seen.insert(task.id.clone());
            if let Some(info) = live_map.get(&task.id) {
                out.push(info.clone());
            } else {
                out.push(task.to_stopped_session_info());
            }
        }
        for (id, info) in live_map {
            if !seen.contains(&id) {
                out.push(info);
            }
        }
        out
    }

    pub fn active_session_info(&self) -> Option<SessionInfo> {
        let sid = self.active_session_id.as_deref()?;
        self.sessions
            .get(sid)
            .map(|s| s.info_snapshot())
            .or_else(|| {
                self.tasks
                    .iter()
                    .find(|t| t.id == sid)
                    .map(|t| t.to_stopped_session_info())
            })
    }

    pub fn select_session(
        &mut self,
        session_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_context_menu = None;
        self.proxy_menu_open = false;
        self.external_menu_open = false;
        self.active_session_id = Some(session_id.to_string());
        self.sessions.clear_attention(session_id);

        let sess = self.sessions.get(session_id).or_else(|| {
            self.tasks
                .iter()
                .find(|t| t.id == session_id)
                .map(|t| self.sessions.ensure_stopped_session(t))
        });

        let should_auto_resume = sess.as_ref().map(|s| !s.is_live()).unwrap_or(false);
        self.terminal_view
            .update(cx, |tv, cx| tv.set_session(sess, cx));
        let fh = self.terminal_view.read(cx).focus_handle(cx);
        fh.focus(window, cx);

        if should_auto_resume {
            self.resume_session(session_id, false, window, cx);
        }
        if self.right_panel_open {
            self.refresh_git_changes_now(cx);
            self.refresh_active_files_root(cx);
        }
        cx.notify();
    }

    pub fn add_project_via_picker(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select Project Folder".into()),
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = weak.update(cx, |this, cx| {
                        this.add_project_path(path, cx);
                    });
                }
            }
        })
        .detach();
    }

    pub fn add_project_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let path_str = path.to_string_lossy().to_string();
        if let Some(existing) = self.config.projects.iter().find(|p| p.path == path_str) {
            let pid = existing.id.clone();
            self.open_new_task_modal(&pid, cx);
            return;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path_str.clone());
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_secs();
        let project = Project {
            id: id.clone(),
            name,
            path: path_str.clone(),
            default_agent_id: None,
            proxy_override: None,
            created_at: now,
            collapsed: false,
            pinned: false,
            group_id: None,
        };
        self.project_branches
            .insert(id.clone(), read_git_branch(&path_str));
        self.config.projects.push(project);
        self.save_config_now(cx);
        self.open_new_task_modal(&id, cx);
    }

    pub fn remove_project(&mut self, project_id: &str, cx: &mut Context<Self>) {
        self.open_context_menu = None;
        let to_close: Vec<String> = self
            .tasks
            .iter()
            .filter(|t| t.project_id == project_id)
            .map(|t| t.id.clone())
            .collect();
        for sid in &to_close {
            self.sessions.close_session(sid);
            let pm = Arc::clone(&self.proxy_manager);
            let sid_owned = sid.clone();
            self.runtime
                .spawn(async move { pm.remove_session(&sid_owned).await });
        }
        let _ = task_store::remove_tasks_for_project(project_id);
        self.tasks.retain(|t| t.project_id != project_id);
        self.config.projects.retain(|p| p.id != project_id);
        self.project_branches.remove(project_id);
        self.save_config_now(cx);

        if self
            .active_session_id
            .as_ref()
            .is_some_and(|id| to_close.contains(id))
        {
            self.active_session_id = self.tasks.first().map(|t| t.id.clone());
            let next = self
                .active_session_id
                .as_deref()
                .and_then(|id| self.sessions.get(id));
            self.terminal_view
                .update(cx, |tv, cx| tv.set_session(next, cx));
            if self.right_panel_open {
                self.refresh_git_changes_now(cx);
                self.refresh_active_files_root(cx);
            }
        }
        cx.notify();
    }

    pub fn open_new_task_modal(&mut self, project_id: &str, cx: &mut Context<Self>) {
        self.open_context_menu = None;
        self.proxy_menu_open = false;
        self.external_menu_open = false;
        self.new_task_title_input.update(cx, |i, cx| i.clear(cx));
        // Unified rule for ALL directories (new or existing):
        // if this directory has a prior session for the chosen agent, continue it; otherwise start fresh.
        self.modal = ActiveModal::NewTask {
            project_id: project_id.to_string(),
            launch_mode: LaunchMode::ContinueLast,
        };
        cx.notify();
    }

    pub fn submit_new_task_default_agent(
        &mut self,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (project_id, launch_mode) = match self.modal.clone() {
            ActiveModal::NewTask {
                project_id,
                launch_mode,
            } => (project_id, launch_mode),
            _ => return,
        };
        let default_agent_id = self
            .config
            .agents
            .iter()
            .find(|a| {
                a.id != "shell"
                    && self
                        .env
                        .detected_agents
                        .iter()
                        .any(|d| d.id == a.id && d.available)
            })
            .map(|a| a.id.clone())
            .unwrap_or_else(|| "shell".to_string());
        self.create_task_session(
            &project_id,
            &default_agent_id,
            launch_mode,
            Some(title),
            None,
            window,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_task_session(
        &mut self,
        project_id: &str,
        agent_id: &str,
        launch_mode: LaunchMode,
        custom_title_raw: Option<String>,
        initial_command: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self
            .config
            .projects
            .iter()
            .find(|p| p.id == project_id)
            .cloned()
        else {
            return;
        };
        let Some(agent) = self
            .config
            .agents
            .iter()
            .find(|a| a.id == agent_id)
            .cloned()
        else {
            return;
        };

        let proxy_mode = project
            .proxy_override
            .clone()
            .or_else(|| agent.default_proxy_mode.clone())
            .unwrap_or_else(|| self.config.default_proxy_mode.clone());

        let session_id = uuid::Uuid::new_v4().to_string();
        let prepared_proxy = match self.prepare_proxy_for_session(&session_id, &proxy_mode) {
            Ok(v) => v,
            Err(e) => {
                self.set_toast(e, true, cx);
                return;
            }
        };

        let has_sibling_live_agy = agent.id == "agy"
            && self.sessions.list_infos().values().any(|other| {
                other.project_id == project.id && other.agent_id == "agy" && other.is_live
            });

        let override_args = match launch_mode {
            LaunchMode::Fresh => None,
            LaunchMode::ContinueLast => {
                if agent.resume_args.is_empty() {
                    None
                } else if agent.id == "agy" {
                    // Unified folder-scoped rule: only pass `agy --continue` when THIS exact folder
                    // has a cached conversation (and no sibling tab already holds it); otherwise start fresh
                    // so `agy --continue` never falls back to another folder's idle conversation.
                    if !has_sibling_live_agy && has_agy_cached_conversation(&project.path) {
                        Some(agent.resume_args.clone())
                    } else {
                        None
                    }
                } else {
                    Some(agent.resume_args.clone())
                }
            }
            LaunchMode::PickHistory => {
                if !agent.pick_args.is_empty() {
                    Some(agent.pick_args.clone())
                } else {
                    None
                }
            }
        };

        let trimmed_title = custom_title_raw
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let (title, custom_title) = match trimmed_title {
            Some(t) => (t, true),
            None => (agent.name.clone(), false),
        };

        let (cols, rows) = self.terminal_view.read(cx).grid_dims();
        let hook_endpoint = self.hook_server.as_ref().map(|h| (h.port, h.token.clone()));

        let req = SpawnSessionRequest {
            session_id: session_id.clone(),
            project_id: project.id.clone(),
            cwd: project.path.clone(),
            shell: self.env.shell.clone(),
            agent: agent.clone(),
            override_args,
            title: title.clone(),
            custom_title,
            initial_command,
            proxy_mode: proxy_mode.clone(),
            local_proxy_port: prepared_proxy.local_port,
            no_proxy_rules: prepared_proxy.no_proxy_rules,
            ca_cert_path: prepared_proxy.ca_cert_path,
            cols,
            rows,
            all_agents: self.config.agents.clone(),
            hook_endpoint,
        };

        match self.sessions.spawn_or_restart(req, false) {
            Ok(sess) => {
                let info = sess.info_snapshot();
                let persisted = PersistedTask::from_session(&info, now_secs());
                let _ = task_store::upsert_task(persisted.clone());
                self.tasks.insert(0, persisted);

                // Expand project if collapsed
                if let Some(p) = self.config.projects.iter_mut().find(|p| p.id == project_id) {
                    if p.collapsed {
                        p.collapsed = false;
                        self.save_config_now(cx);
                    }
                }

                self.active_session_id = Some(session_id);
                self.modal = ActiveModal::None;
                self.terminal_view
                    .update(cx, |tv, cx| tv.set_session(Some(sess), cx));
                let fh = self.terminal_view.read(cx).focus_handle(cx);
                fh.focus(window, cx);
                if self.right_panel_open {
                    self.refresh_git_changes_now(cx);
                    self.refresh_active_files_root(cx);
                }
                cx.notify();
            }
            Err(e) => {
                self.set_toast(format!("Failed starting session: {e}"), true, cx);
            }
        }
    }

    pub fn resume_session(
        &mut self,
        session_id: &str,
        fresh_restart: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_context_menu = None;
        let info = if let Some(s) = self.sessions.get(session_id) {
            s.info_snapshot()
        } else if let Some(t) = self.tasks.iter().find(|t| t.id == session_id) {
            t.to_stopped_session_info()
        } else {
            return;
        };

        let agent = self
            .config
            .agents
            .iter()
            .find(|a| a.id == info.agent_id)
            .cloned()
            .unwrap_or_else(|| {
                self.config
                    .agents
                    .iter()
                    .find(|a| a.id == "shell")
                    .cloned()
                    .expect("shell preset exists")
            });

        let prepared_proxy = match self.prepare_proxy_for_session(session_id, &info.proxy_mode) {
            Ok(v) => v,
            Err(e) => {
                self.set_toast(e, true, cx);
                return;
            }
        };

        let target_cwd = if std::path::Path::new(&info.cwd).is_dir() {
            info.cwd.clone()
        } else {
            self.config
                .projects
                .iter()
                .find(|p| p.id == info.project_id)
                .map(|p| p.path.clone())
                .unwrap_or_else(|| info.cwd.clone())
        };

        // Unified folder-scoped rule for `agy`: only pass `--continue` when THIS exact folder has a
        // cached conversation and no other live `agy` tab in this project already holds it.
        let agy_can_continue = agent.id != "agy"
            || (has_agy_cached_conversation(&target_cwd)
                && !self.sessions.list_infos().values().any(|other| {
                    other.id != session_id
                        && other.project_id == info.project_id
                        && other.agent_id == "agy"
                        && other.is_live
                }));

        let override_args = if fresh_restart || agent.resume_args.is_empty() || !agy_can_continue {
            if fresh_restart {
                task_store::remove_snapshot(session_id);
            }
            None
        } else {
            Some(agent.resume_args.clone())
        };

        let (cols, rows) = self.terminal_view.read(cx).grid_dims();
        let hook_endpoint = self.hook_server.as_ref().map(|h| (h.port, h.token.clone()));

        let req = SpawnSessionRequest {
            session_id: session_id.to_string(),
            project_id: info.project_id.clone(),
            cwd: target_cwd,
            shell: self.env.shell.clone(),
            agent,
            override_args,
            title: info.title.clone(),
            custom_title: info.custom_title,
            initial_command: None,
            proxy_mode: info.proxy_mode.clone(),
            local_proxy_port: prepared_proxy.local_port,
            no_proxy_rules: prepared_proxy.no_proxy_rules,
            ca_cert_path: prepared_proxy.ca_cert_path,
            cols,
            rows,
            all_agents: self.config.agents.clone(),
            hook_endpoint,
        };

        match self.sessions.spawn_or_restart(req, !fresh_restart) {
            Ok(sess) => {
                if self.active_session_id.as_deref() == Some(session_id) {
                    self.terminal_view
                        .update(cx, |tv, cx| tv.set_session(Some(sess), cx));
                    let fh = self.terminal_view.read(cx).focus_handle(cx);
                    fh.focus(window, cx);
                }
                cx.notify();
            }
            Err(e) => {
                self.set_toast(format!("Failed resuming session: {e}"), true, cx);
            }
        }
    }

    pub fn request_close_session(
        &mut self,
        session_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_context_menu = None;
        if let Some(sess) = self.sessions.get(session_id) {
            let info = sess.info_snapshot();
            if info.status == SessionStatus::Running {
                self.modal = ActiveModal::ConfirmClose {
                    session_id: session_id.to_string(),
                    title: info.title,
                };
                cx.notify();
                return;
            }
        }
        self.force_close_session(session_id, window, cx);
    }

    pub fn force_close_session(
        &mut self,
        session_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sessions.close_session(session_id);
        let pm = Arc::clone(&self.proxy_manager);
        let sid_owned = session_id.to_string();
        self.runtime
            .spawn(async move { pm.remove_session(&sid_owned).await });
        let _ = task_store::remove_task(session_id);
        self.tasks.retain(|t| t.id != session_id);

        if self.active_session_id.as_deref() == Some(session_id) {
            self.active_session_id = self.tasks.first().map(|t| t.id.clone());
            let next = self
                .active_session_id
                .as_deref()
                .and_then(|id| self.sessions.get(id));
            self.terminal_view
                .update(cx, |tv, cx| tv.set_session(next, cx));
            if self.right_panel_open {
                self.refresh_git_changes_now(cx);
                self.refresh_active_files_root(cx);
            }
        }
        self.modal = ActiveModal::None;
        let fh = self.terminal_view.read(cx).focus_handle(cx);
        fh.focus(window, cx);
        cx.notify();
    }

    pub fn switch_active_session_proxy(&mut self, new_mode: ProxyMode, cx: &mut Context<Self>) {
        self.proxy_menu_open = false;
        let Some(sid) = self.active_session_id.clone() else {
            return;
        };
        let Some(sess) = self.sessions.get(&sid) else {
            return;
        };
        let info = sess.info_snapshot();
        let (policy, _ca) =
            match resolve_route_policy(&new_mode, &self.config, &self.env.system_proxy) {
                Ok(v) => v,
                Err(e) => {
                    self.set_toast(e, true, cx);
                    return;
                }
            };

        if info.router_wired {
            let pm = Arc::clone(&self.proxy_manager);
            let sid_c = sid.clone();
            self.runtime.block_on(async move {
                let _ = pm.update_session_policy(&sid_c, policy).await;
            });
            self.sessions
                .update_proxy_mode(&sid, new_mode.clone(), None);
            if let Some(t) = self.tasks.iter_mut().find(|t| t.id == sid) {
                t.proxy_mode = new_mode;
                let _ = task_store::upsert_task(t.clone());
            }
            self.set_toast("Proxy hot-switched for running session", false, cx);
        } else {
            self.sessions
                .update_proxy_mode(&sid, new_mode.clone(), None);
            if let Some(t) = self.tasks.iter_mut().find(|t| t.id == sid) {
                t.proxy_mode = new_mode;
                let _ = task_store::upsert_task(t.clone());
            }
            self.set_toast(
                "Proxy updated — restart session to re-wire Follow Terminal env",
                false,
                cx,
            );
        }
        cx.notify();
    }

    pub fn open_active_in_external(&mut self, kind: ExternalTerminalKind, cx: &mut Context<Self>) {
        self.external_menu_open = false;
        let Some(info) = self.active_session_info() else {
            return;
        };
        let agent = self
            .config
            .agents
            .iter()
            .find(|a| a.id == info.agent_id)
            .cloned()
            .unwrap_or_else(|| {
                self.config
                    .agents
                    .iter()
                    .find(|a| a.id == "shell")
                    .cloned()
                    .expect("shell preset exists")
            });

        let (upstream_url, ca_cert_path) = match &info.proxy_mode {
            ProxyMode::SyncSystem => (self.env.system_proxy.primary_upstream(), None),
            ProxyMode::Custom { profile_id } => self
                .config
                .proxy_profiles
                .iter()
                .find(|p| &p.id == profile_id)
                .map(|p| (Some(p.upstream_url.clone()), p.ca_cert_path.clone()))
                .unwrap_or((None, None)),
            ProxyMode::InheritShell | ProxyMode::Direct => (None, None),
        };

        let params = ExternalLaunchParams {
            terminal: &kind,
            custom_template: self
                .config
                .terminal_config
                .custom_command_template
                .as_deref(),
            cwd: &info.cwd,
            agent: &agent,
            proxy_mode: &info.proxy_mode,
            upstream_proxy_url: upstream_url.as_deref(),
            no_proxy_rules: &self.config.no_proxy_rules,
            ca_cert_path: ca_cert_path.as_deref(),
        };

        match open_in_external_terminal(&params) {
            Ok(()) => self.set_toast(
                format!("Opened in {}", external_kind_label(&kind)),
                false,
                cx,
            ),
            Err(e) => self.set_toast(e, true, cx),
        }
    }

    fn prepare_proxy_for_session(
        &self,
        session_id: &str,
        proxy_mode: &ProxyMode,
    ) -> Result<PreparedProxy, String> {
        let (policy, ca_cert_path) =
            resolve_route_policy(proxy_mode, &self.config, &self.env.system_proxy)?;
        let no_proxy_rules = policy.no_proxy_rules.clone();
        if matches!(proxy_mode, ProxyMode::InheritShell) {
            Ok(PreparedProxy {
                local_port: None,
                ca_cert_path,
                no_proxy_rules,
            })
        } else {
            let pm = Arc::clone(&self.proxy_manager);
            let sid = session_id.to_string();
            let port = self
                .runtime
                .block_on(async move { pm.ensure_session_router(&sid, policy).await })?;
            Ok(PreparedProxy {
                local_port: Some(port),
                ca_cert_path,
                no_proxy_rules,
            })
        }
    }

    fn sync_system_proxy_routers(&self) {
        let infos = self.sessions.list_infos();
        let mut updates: Vec<(String, RoutePolicy)> = Vec::new();
        for (sid, info) in infos {
            if info.is_live && info.router_wired && info.proxy_mode == ProxyMode::SyncSystem {
                if let Ok((policy, _)) = resolve_route_policy(
                    &ProxyMode::SyncSystem,
                    &self.config,
                    &self.env.system_proxy,
                ) {
                    updates.push((sid, policy));
                }
            }
        }
        if !updates.is_empty() {
            let pm = Arc::clone(&self.proxy_manager);
            self.runtime
                .spawn(async move { pm.update_many_policies(updates).await });
        }
    }

    pub fn begin_rename_session(
        &mut self,
        session_id: &str,
        current_title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_context_menu = None;
        self.renaming_session_id = Some(session_id.to_string());
        self.rename_input
            .update(cx, |i, cx| i.set_text(current_title.to_string(), cx));
        let fh = self.rename_input.read(cx).focus_handle(cx);
        fh.focus(window, cx);
        cx.notify();
    }

    pub fn commit_rename(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(sid) = self.renaming_session_id.take() {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                self.sessions.rename(&sid, trimmed.to_string());
                task_store::update_task_title(&sid, trimmed, true);
                if let Some(t) = self.tasks.iter_mut().find(|t| t.id == sid) {
                    t.title = trimmed.to_string();
                    t.custom_title = true;
                }
            }
        }
        let fh = self.terminal_view.read(cx).focus_handle(cx);
        fh.focus(window, cx);
        cx.notify();
    }

    pub fn create_project_group(&mut self, name: &str, cx: &mut Context<Self>) {
        let trimmed = name.trim();
        self.adding_group = false;
        self.group_name_input.update(cx, |i, cx| i.clear(cx));
        if trimmed.is_empty() {
            cx.notify();
            return;
        }
        self.config.project_groups.push(ProjectGroup {
            id: uuid::Uuid::new_v4().to_string(),
            name: trimmed.to_string(),
            collapsed: false,
        });
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn delete_project_group(&mut self, group_id: &str, cx: &mut Context<Self>) {
        self.open_context_menu = None;
        self.config.project_groups.retain(|g| g.id != group_id);
        for p in &mut self.config.projects {
            if p.group_id.as_deref() == Some(group_id) {
                p.group_id = None;
            }
        }
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn toggle_project_pinned(&mut self, project_id: &str, cx: &mut Context<Self>) {
        self.open_context_menu = None;
        if let Some(p) = self.config.projects.iter_mut().find(|p| p.id == project_id) {
            p.pinned = !p.pinned;
            if p.pinned {
                p.group_id = None;
            }
        }
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn move_project_to_group(
        &mut self,
        project_id: &str,
        group_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.open_context_menu = None;
        if let Some(p) = self.config.projects.iter_mut().find(|p| p.id == project_id) {
            p.group_id = group_id;
            if p.group_id.is_some() {
                p.pinned = false;
            }
        }
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn reorder_project(&mut self, source_id: &str, target_id: &str, cx: &mut Context<Self>) {
        if source_id == target_id {
            return;
        }
        let Some(src_idx) = self.config.projects.iter().position(|p| p.id == source_id) else {
            return;
        };
        let mut item = self.config.projects.remove(src_idx);
        let Some(dst_idx) = self.config.projects.iter().position(|p| p.id == target_id) else {
            self.config.projects.push(item);
            return;
        };
        // Adopt target's group/pinned bucket so drop feels intuitive
        let target_pinned = self.config.projects[dst_idx].pinned;
        let target_group = self.config.projects[dst_idx].group_id.clone();
        item.pinned = target_pinned;
        item.group_id = if target_pinned { None } else { target_group };
        self.config.projects.insert(dst_idx, item);
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn move_project_relative(
        &mut self,
        project_id: &str,
        delta: isize,
        cx: &mut Context<Self>,
    ) {
        self.open_context_menu = None;
        let Some(idx) = self.config.projects.iter().position(|p| p.id == project_id) else {
            return;
        };
        let target = if delta < 0 {
            idx.saturating_sub(delta.unsigned_abs())
        } else {
            (idx + delta as usize).min(self.config.projects.len().saturating_sub(1))
        };
        if target != idx {
            let item = self.config.projects.remove(idx);
            self.config.projects.insert(target, item);
            self.save_config_now(cx);
            cx.notify();
        }
    }

    pub fn reorder_or_move_session(
        &mut self,
        source_session_id: &str,
        target_project_id: &str,
        before_session_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(src_idx) = self.tasks.iter().position(|t| t.id == source_session_id) else {
            return;
        };
        let mut task = self.tasks.remove(src_idx);
        let changed_project = task.project_id != target_project_id;
        task.project_id = target_project_id.to_string();

        if let Some(before_id) = before_session_id {
            if let Some(dst_idx) = self.tasks.iter().position(|t| t.id == before_id) {
                self.tasks.insert(dst_idx, task);
            } else {
                self.tasks.insert(0, task);
            }
        } else {
            self.tasks.insert(0, task);
        }

        let ordered_ids: Vec<String> = self.tasks.iter().map(|t| t.id.clone()).collect();
        if changed_project {
            self.sessions
                .move_to_project(source_session_id, target_project_id);
            let _ = task_store::move_task_project(
                source_session_id,
                target_project_id,
                Some(&ordered_ids),
            );
        } else {
            let _ = task_store::reorder_tasks(&ordered_ids);
        }
        cx.notify();
    }

    pub fn toggle_smart_collapse(&mut self, cx: &mut Context<Self>) {
        let infos = self.all_session_infos();
        let active_pids: HashSet<String> = infos
            .iter()
            .filter(|s| s.status == SessionStatus::Running || s.status == SessionStatus::Attention)
            .map(|s| s.project_id.clone())
            .collect();

        let idle_projects_open = self
            .config
            .projects
            .iter()
            .any(|p| !p.pinned && !active_pids.contains(&p.id) && !p.collapsed);

        if idle_projects_open {
            for p in &mut self.config.projects {
                if !p.pinned && !active_pids.contains(&p.id) {
                    p.collapsed = true;
                }
            }
        } else {
            for p in &mut self.config.projects {
                p.collapsed = false;
            }
        }
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn resolved_theme(&self) -> TerminalTheme {
        themes::resolve_theme(&self.config.terminal_theme, self.iterm_profile.as_ref())
    }

    pub fn effective_font_size(&self) -> f32 {
        self.config.terminal_font_size.unwrap_or_else(|| {
            self.iterm_profile
                .as_ref()
                .map(|p| p.font_size)
                .unwrap_or(12.0)
        })
    }

    pub fn effective_line_spacing(&self) -> f32 {
        self.config.terminal_line_spacing.unwrap_or_else(|| {
            self.iterm_profile
                .as_ref()
                .map(|p| p.vertical_spacing)
                .unwrap_or(1.0)
        })
    }

    pub fn set_terminal_theme(&mut self, theme_id: &str, cx: &mut Context<Self>) {
        self.config.terminal_theme = theme_id.to_string();
        let resolved = self.resolved_theme();
        self.terminal_view
            .update(cx, |tv, cx| tv.set_theme(resolved, cx));
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn set_font_family(&mut self, family: &str, cx: &mut Context<Self>) {
        self.font_family = family.to_string();
        self.config.terminal_font_family = Some(family.to_string());
        self.terminal_view
            .update(cx, |tv, cx| tv.set_font_family(family.to_string(), cx));
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let clamped = size.clamp(9.0, 26.0);
        self.config.terminal_font_size = Some(clamped);
        self.terminal_view
            .update(cx, |tv, cx| tv.set_font_size_silent(clamped, cx));
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn set_line_spacing(&mut self, spacing: f32, cx: &mut Context<Self>) {
        let clamped = spacing.clamp(0.9, 1.8);
        self.config.terminal_line_spacing = Some(clamped);
        self.terminal_view
            .update(cx, |tv, cx| tv.set_line_spacing(clamped, cx));
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn reset_appearance_to_iterm2(&mut self, cx: &mut Context<Self>) {
        self.iterm_profile = load_iterm2_default_visual_profile();
        self.config.terminal_theme = themes::MATCH_ITERM2_ID.to_string();
        self.config.terminal_font_family = None;
        self.config.terminal_font_size = None;
        self.config.terminal_line_spacing = None;

        let resolved = self.resolved_theme();
        let fam = self
            .iterm_profile
            .as_ref()
            .map(|p| p.font_family.clone())
            .unwrap_or_else(|| "Monaco".to_string());
        let sz = self.effective_font_size();
        let ls = self.effective_line_spacing();
        self.font_family = fam.clone();

        self.terminal_view.update(cx, |tv, cx| {
            tv.set_theme(resolved, cx);
            tv.set_font_family(fam, cx);
            tv.set_font_size_silent(sz, cx);
            tv.set_line_spacing(ls, cx);
        });
        self.save_config_now(cx);
        self.set_toast(
            "Synced appearance with local iTerm2 default profile",
            false,
            cx,
        );
        cx.notify();
    }

    pub fn toggle_right_panel(&mut self, cx: &mut Context<Self>) {
        self.right_panel_open = !self.right_panel_open;
        if self.right_panel_open {
            self.refresh_git_changes_now(cx);
            self.refresh_active_files_root(cx);
        }
        cx.notify();
    }

    pub fn active_session_started_at(&self) -> u64 {
        self.active_session_id
            .as_deref()
            .and_then(|id| self.sessions.get(id))
            .map(|s| s.started_at_secs())
            .unwrap_or(0)
    }

    pub fn refresh_git_changes_now(&mut self, cx: &mut Context<Self>) {
        let Some(cwd) = self.active_session_info().map(|s| s.cwd) else {
            self.workspace_activity = WorkspaceFileActivity::default();
            self.workspace_activity_cwd.clear();
            return;
        };
        let since = self.active_session_started_at();
        // Immediately clear stale activity from any previous project before async scan runs
        if self.workspace_activity_cwd != cwd {
            self.workspace_activity = WorkspaceFileActivity::default();
            self.workspace_activity_cwd = cwd.clone();
        }
        let cwd_bg = cwd.clone();
        cx.spawn(async move |weak, cx| {
            let fresh = cx
                .background_executor()
                .spawn(async move { read_workspace_file_activity(&cwd_bg, since) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.active_session_info().map(|s| s.cwd).as_deref() == Some(cwd.as_str()) {
                    this.workspace_activity = fresh;
                    this.workspace_activity_cwd = cwd;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn refresh_active_files_root(&mut self, cx: &mut Context<Self>) {
        let root = self
            .active_session_info()
            .map(|s| s.cwd)
            .or_else(|| self.config.projects.first().map(|p| p.path.clone()));
        if let Some(r) = root {
            let entries = list_directory(std::path::Path::new(&r));
            self.dir_cache.insert(r, entries);
            cx.notify();
        }
    }

    pub fn toggle_dir_expanded(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.expanded_dirs.contains(path) {
            self.expanded_dirs.remove(path);
        } else {
            self.expanded_dirs.insert(path.to_string());
            if !self.dir_cache.contains_key(path) {
                let entries = list_directory(std::path::Path::new(path));
                self.dir_cache.insert(path.to_string(), entries);
            }
        }
        cx.notify();
    }

    pub fn open_file_preview(&mut self, path: &str, cx: &mut Context<Self>) {
        match read_file_preview(std::path::Path::new(path)) {
            Ok(preview) => {
                self.modal = ActiveModal::FilePreview(preview);
                cx.notify();
            }
            Err(e) => {
                self.set_toast(e, true, cx);
            }
        }
    }

    pub fn open_git_diff_preview(
        &mut self,
        rel_path: &str,
        abs_path: &str,
        kind: ChangeKind,
        cx: &mut Context<Self>,
    ) {
        let Some(cwd) = self.active_session_info().map(|s| s.cwd) else {
            return;
        };
        match read_git_file_diff(&cwd, rel_path, abs_path, kind) {
            Ok(diff) => {
                self.modal = ActiveModal::FileDiff(diff);
                cx.notify();
            }
            Err(e) => {
                self.set_toast(e, true, cx);
            }
        }
    }

    pub fn add_proxy_profile(&mut self, cx: &mut Context<Self>) {
        let name = self.proxy_name_input.read(cx).text().trim().to_string();
        let url = self.proxy_url_input.read(cx).text().trim().to_string();
        let ca = self.proxy_ca_input.read(cx).text().trim().to_string();
        if name.is_empty() || url.is_empty() {
            self.set_toast(
                "Proxy profile requires both a name and upstream URL",
                true,
                cx,
            );
            return;
        }
        if let Err(e) = crate::proxy_router::parse_upstream_url(&url) {
            self.set_toast(e, true, cx);
            return;
        }
        self.config.proxy_profiles.push(ProxyProfile {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            upstream_url: url,
            ca_cert_path: if ca.is_empty() { None } else { Some(ca) },
            no_proxy_extra: Vec::new(),
        });
        self.proxy_name_input.update(cx, |i, cx| i.clear(cx));
        self.proxy_url_input.update(cx, |i, cx| i.clear(cx));
        self.proxy_ca_input.update(cx, |i, cx| i.clear(cx));
        self.save_config_now(cx);
        self.set_toast("Proxy profile saved", false, cx);
        cx.notify();
    }

    pub fn delete_proxy_profile(&mut self, profile_id: &str, cx: &mut Context<Self>) {
        self.config.proxy_profiles.retain(|p| p.id != profile_id);
        let fallback = ProxyMode::InheritShell;
        if matches!(&self.config.default_proxy_mode, ProxyMode::Custom { profile_id: pid } if pid == profile_id)
        {
            self.config.default_proxy_mode = fallback.clone();
        }
        for p in &mut self.config.projects {
            if matches!(&p.proxy_override, Some(ProxyMode::Custom { profile_id: pid }) if pid == profile_id)
            {
                p.proxy_override = None;
            }
        }
        task_store::cascade_delete_proxy_profile(profile_id, &fallback);
        for t in &mut self.tasks {
            if matches!(&t.proxy_mode, ProxyMode::Custom { profile_id: pid } if pid == profile_id) {
                t.proxy_mode = fallback.clone();
            }
        }
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn run_ai_endpoint_probes(&mut self, mode: ProxyMode, cx: &mut Context<Self>) {
        let Ok((policy, _)) = resolve_route_policy(&mode, &self.config, &self.env.system_proxy)
        else {
            self.set_toast("Could not resolve proxy policy for probe", true, cx);
            return;
        };
        self.probing = true;
        self.probe_results.clear();
        cx.notify();

        let runtime = Arc::clone(&self.runtime);
        cx.spawn(async move |weak, cx| {
            let results = cx
                .background_executor()
                .spawn(async move {
                    runtime.block_on(async move {
                        let targets = [
                            ("api.anthropic.com", 443),
                            ("api.openai.com", 443),
                            ("generativelanguage.googleapis.com", 443),
                            ("github.com", 443),
                        ];
                        let mut out = Vec::new();
                        for (host, port) in targets {
                            out.push(
                                crate::proxy_router::probe_target(
                                    &policy.upstream,
                                    &policy.no_proxy_rules,
                                    host,
                                    port,
                                )
                                .await,
                            );
                        }
                        out
                    })
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.probing = false;
                this.probe_results = results;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_quick_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_context_menu = None;
        self.proxy_menu_open = false;
        self.external_menu_open = false;
        self.quick_switcher_query.clear();
        self.quick_switcher_input.update(cx, |i, cx| i.clear(cx));
        self.modal = ActiveModal::QuickSwitcher { selected_idx: 0 };
        let fh = self.quick_switcher_input.read(cx).focus_handle(cx);
        fh.focus(window, cx);
        cx.notify();
    }

    pub fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = ActiveModal::None;
        self.open_context_menu = None;
        self.proxy_menu_open = false;
        self.external_menu_open = false;
        let fh = self.terminal_view.read(cx).focus_handle(cx);
        fh.focus(window, cx);
        cx.notify();
    }

    pub fn quick_switcher_items(&self) -> Vec<QuickSwitchItem> {
        let q = self.quick_switcher_query.trim().to_lowercase();
        let proj_names: HashMap<String, String> = self
            .config
            .projects
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();

        let mut sessions = self.all_session_infos();
        sessions.sort_by_key(|s| match s.status {
            SessionStatus::Attention => 0,
            SessionStatus::Running => 1,
            SessionStatus::Starting => 2,
            SessionStatus::Idle => 3,
            SessionStatus::Stopped | SessionStatus::Exited => 4,
        });

        let mut items = Vec::new();
        for s in sessions {
            let pname = proj_names
                .get(&s.project_id)
                .cloned()
                .unwrap_or_else(|| "Project".to_string());
            let hay = format!("{} {} {}", s.title, s.agent_name, pname).to_lowercase();
            if q.is_empty() || hay.contains(&q) {
                items.push(QuickSwitchItem::Session {
                    session: s,
                    project_name: pname,
                });
            }
        }
        for p in &self.config.projects {
            let hay = format!("{} {}", p.name, p.path).to_lowercase();
            if q.is_empty() || hay.contains(&q) {
                items.push(QuickSwitchItem::NewTaskInProject {
                    project_id: p.id.clone(),
                    project_name: p.name.clone(),
                    path: p.path.clone(),
                });
            }
        }
        items
    }

    pub fn activate_quick_switcher_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let idx = match self.modal {
            ActiveModal::QuickSwitcher { selected_idx } => selected_idx,
            _ => return,
        };
        let items = self.quick_switcher_items();
        let Some(item) = items.get(idx).cloned() else {
            return;
        };
        match item {
            QuickSwitchItem::Session { session, .. } => {
                self.modal = ActiveModal::None;
                self.select_session(&session.id, window, cx);
            }
            QuickSwitchItem::NewTaskInProject { project_id, .. } => {
                self.open_new_task_modal(&project_id, cx);
            }
        }
    }

    pub fn proxy_mode_label(&self, mode: &ProxyMode) -> String {
        match mode {
            ProxyMode::InheritShell => "Follow Terminal".to_string(),
            ProxyMode::SyncSystem => {
                if let Some(u) = self.env.system_proxy.primary_upstream() {
                    format!("System ({})", short_host(&u))
                } else {
                    "System Proxy".to_string()
                }
            }
            ProxyMode::Direct => "Direct".to_string(),
            ProxyMode::Custom { profile_id } => self
                .config
                .proxy_profiles
                .iter()
                .find(|p| &p.id == profile_id)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| "Custom Proxy".to_string()),
        }
    }

    fn cycle_session(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.is_empty() {
            return;
        }
        let cur = self
            .active_session_id
            .as_deref()
            .and_then(|id| self.tasks.iter().position(|t| t.id == id))
            .unwrap_or(0);
        let len = self.tasks.len() as isize;
        let next = ((cur as isize + delta).rem_euclid(len)) as usize;
        let sid = self.tasks[next].id.clone();
        self.select_session(&sid, window, cx);
    }

    fn handle_global_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        let cmd = ks.modifiers.platform && !ks.modifiers.control && !ks.modifiers.alt;
        let key = ks.key.as_str();

        // Handle Quick Switcher arrow navigation when open
        if let ActiveModal::QuickSwitcher { selected_idx } = self.modal {
            let count = self.quick_switcher_items().len();
            if key == "down" && count > 0 {
                self.modal = ActiveModal::QuickSwitcher {
                    selected_idx: (selected_idx + 1) % count,
                };
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if key == "up" && count > 0 {
                self.modal = ActiveModal::QuickSwitcher {
                    selected_idx: if selected_idx == 0 {
                        count - 1
                    } else {
                        selected_idx - 1
                    },
                };
                cx.notify();
                cx.stop_propagation();
                return;
            }
        }

        if key == "escape"
            && (!matches!(self.modal, ActiveModal::None)
                || self.open_context_menu.is_some()
                || self.proxy_menu_open
                || self.external_menu_open)
        {
            self.close_modal(window, cx);
            cx.stop_propagation();
            return;
        }

        if !cmd {
            return;
        }

        // While a modal is open, only allow ⌘W to dismiss it (avoid mutating background workspace)
        if !matches!(self.modal, ActiveModal::None) {
            if key == "w" {
                self.close_modal(window, cx);
                cx.stop_propagation();
            }
            return;
        }

        match key {
            "p" => {
                self.open_quick_switcher(window, cx);
                cx.stop_propagation();
            }
            "f" => {
                self.terminal_view
                    .update(cx, |tv, cx| tv.open_search(window, cx));
                cx.stop_propagation();
            }
            "t" => {
                let target_pid = self
                    .active_session_info()
                    .map(|s| s.project_id)
                    .or_else(|| self.config.projects.first().map(|p| p.id.clone()));
                if let Some(pid) = target_pid {
                    self.open_new_task_modal(&pid, cx);
                } else {
                    self.add_project_via_picker(cx);
                }
                cx.stop_propagation();
            }
            "w" => {
                if !matches!(self.modal, ActiveModal::None) {
                    self.close_modal(window, cx);
                } else if let Some(sid) = self.active_session_id.clone() {
                    self.request_close_session(&sid, window, cx);
                }
                cx.stop_propagation();
            }
            "b" => {
                self.sidebar_open = !self.sidebar_open;
                cx.notify();
                cx.stop_propagation();
            }
            "\\" => {
                self.toggle_right_panel(cx);
                cx.stop_propagation();
            }
            "," => {
                self.modal = ActiveModal::Settings {
                    tab: SettingsTab::Appearance,
                };
                cx.notify();
                cx.stop_propagation();
            }
            "[" => {
                self.cycle_session(-1, window, cx);
                cx.stop_propagation();
            }
            "]" => {
                self.cycle_session(1, window, cx);
                cx.stop_propagation();
            }
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => {
                if let Ok(n) = key.parse::<usize>() {
                    if let Some(task) = self.tasks.get(n - 1).cloned() {
                        self.select_session(&task.id, window, cx);
                    }
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }
}

#[derive(Clone)]
pub enum QuickSwitchItem {
    Session {
        session: SessionInfo,
        project_name: String,
    },
    NewTaskInProject {
        project_id: String,
        project_name: String,
        path: String,
    },
}

impl Focusable for BresoWorkspace {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.root_focus.clone()
    }
}

impl Render for BresoWorkspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.resolved_theme();
        let chrome = ThemeChrome::from_theme(&theme);
        let mut root = div()
            .relative()
            .flex()
            .flex_row()
            .size_full()
            .bg(chrome.app_bg)
            .text_color(palette::text_primary())
            .track_focus(&self.root_focus)
            .on_action(cx.listener(|this, _: &OpenSettings, _w, cx| {
                this.open_context_menu = None;
                this.proxy_menu_open = false;
                this.external_menu_open = false;
                this.modal = ActiveModal::Settings {
                    tab: SettingsTab::Appearance,
                };
                cx.notify();
            }))
            .on_key_down(cx.listener(Self::handle_global_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _w, cx| {
                    if this.open_context_menu.is_some()
                        || this.proxy_menu_open
                        || this.external_menu_open
                    {
                        this.open_context_menu = None;
                        this.proxy_menu_open = false;
                        this.external_menu_open = false;
                        cx.notify();
                    }
                }),
            );

        if self.sidebar_open {
            root = root.child(self.render_sidebar(window, cx));
        }

        // Main center workspace pane (Topbar + Native Metal TerminalView)
        root = root.child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(self.render_topbar(window, cx))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .overflow_hidden()
                        .child(self.terminal_view.clone()),
                ),
        );

        // Optional right-hand structured Artifacts & Files drawer (⌘\)
        if self.right_panel_open {
            root = root.child(self.render_right_panel(window, cx));
        }

        // Toast notification (bottom-right)
        if let Some((ref msg, is_err, _)) = self.toast {
            let border = if is_err {
                palette::status_danger()
            } else {
                palette::accent_border()
            };
            root = root.child(
                div()
                    .absolute()
                    .bottom(px(16.0))
                    .right(px(16.0))
                    .max_w(px(380.0))
                    .px_3()
                    .py_2()
                    .rounded(px(8.0))
                    .bg(palette::modal_bg())
                    .border_1()
                    .border_color(border)
                    .shadow_lg()
                    .text_size(px(12.0))
                    .text_color(palette::text_primary())
                    .child(msg.clone()),
            );
        }

        // Modal overlay
        if let Some(modal_el) = self.render_modal(window, cx) {
            root = root.child(modal_el);
        }

        root
    }
}

pub fn external_kind_label(kind: &ExternalTerminalKind) -> &'static str {
    match kind {
        ExternalTerminalKind::Iterm2 => "iTerm2",
        ExternalTerminalKind::TerminalApp => "Terminal.app",
        ExternalTerminalKind::Ghostty => "Ghostty",
        ExternalTerminalKind::Custom => "Custom Terminal",
    }
}

fn short_host(url: &str) -> String {
    url.trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_start_matches("socks5://")
        .to_string()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
