use crate::artifacts::{
    list_directory, read_file_preview, read_git_file_diff, read_workspace_file_activity,
    ChangeKind, DirEntryInfo, FileDiffPreview, FilePreview, WorkspaceFileActivity,
};
use crate::config_store;
use crate::env_probe;
use crate::external_terminal::{open_in_external_terminal, ExternalLaunchParams};
use crate::git_info::read_git_branch;
use crate::git_ops::{self, GitCmdOutput, GitRepoStatus};
use crate::git_worktree;
use crate::hook_server::HookServer;
use crate::ipc_server::{
    IpcCommand, IpcEnvelope, IpcListResponse, IpcProjectSummary, IpcResponse, IpcSessionSummary,
};
use crate::iterm_profile::{load_iterm2_default_visual_profile, ItermVisualProfile};
use crate::models::{
    AgentHookKind, AgentPreset, AppConfig, AppSkin, DetectedAgent, DetectedEnvironment,
    ExternalTerminalKind, LaunchMode, PersistedTask, Project, ProjectGroup, ProxyMode,
    ProxyProbeResult, ProxyProfile, RemoteAccessMode, RemoteTransportKind, RuntimeKind,
    SessionInfo, SessionStatus, UiLanguage, WorkspaceTarget,
};
use crate::notifications;
use crate::platform;
use crate::proxy_router::{resolve_route_policy, ProxyRouterManager, RoutePolicy};
use crate::pty_shell::{
    probe_agent_folder_history, resolve_agent_folder_resume, FolderHistoryState, FolderResumePlan,
};
use crate::remote_control::{
    probe_tailscale_status, RemoteAction, RemoteControlHandle, RemoteServerPhase,
    TailscaleProbeResult,
};
use crate::remote_ssh::{self, SshConfigHost};
use crate::session_manager::{LiveTerminalSession, SessionManager, SpawnSessionRequest};
use crate::task_store;
use crate::team::{self, SwarmSetupMode, TeamKind, TeamRun};
use crate::themes::{self, TerminalTheme};
use crate::ui::terminal_view::{TerminalAppearance, TerminalView};
use crate::ui::text_input::TextInput;
use crate::ui::{palette, ThemeChrome};
use gpui::{
    actions, deferred, div, prelude::*, px, App, Context, Entity, FocusHandle, Focusable,
    FontWeight, IntoElement, KeyDownEvent, MouseButton, MouseMoveEvent, MouseUpEvent,
    PathPromptOptions, Pixels, Point, Render, Window,
};

actions!(breso, [OpenSettings]);
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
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
    Agents,
    Proxy,
    Remote,
    ExternalTerminal,
    Shortcuts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumeMode {
    /// Wake only if stopped/dormant; keep snapshot and resume folder history.
    WakeOnly,
    /// Restart even if live; keep snapshot and resume folder history (e.g. after switching proxy route).
    RestartResume,
    /// Restart even if live; delete snapshot and start a fresh conversation.
    RestartFresh,
}

/// Returns `None` when a live session should be left untouched, otherwise `Some(preserve_history)`.
pub(crate) fn resume_action_plan(mode: ResumeMode, is_live: bool) -> Option<bool> {
    match mode {
        ResumeMode::WakeOnly if is_live => None,
        ResumeMode::WakeOnly | ResumeMode::RestartResume => Some(true),
        ResumeMode::RestartFresh => Some(false),
    }
}

/// Normalizes a local folder path for cross-project / symlink-safe sibling collision checks.
fn canonical_folder_key(path: &str) -> String {
    let resolved = std::fs::canonicalize(path)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| path.to_string());
    let trimmed = resolved.trim_end_matches(['/', '\\']).to_string();
    if cfg!(windows) {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceViewMode {
    Terminal,
    MissionControl,
    WaitingInbox,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissionFilter {
    Active,
    Waiting,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissionSort {
    Status,
    Project,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarFilterTab {
    All,
    Waiting,
    Running,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RightPanelTab {
    Changes,
    Links,
    Files,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangesViewMode {
    Tree,
    Flat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangesStatusFilter {
    All,
    Modified,
    Added,
    Deleted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinksCategoryFilter {
    All,
    Output,
    Reference,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinksViewMode {
    ByDomain,
    Timeline,
}

#[derive(Clone, Debug)]
pub struct DiscardConfirmTarget {
    pub label: String,
    pub items: Vec<(String, ChangeKind)>,
}

#[derive(Clone, Debug)]
pub enum ActiveModal {
    None,
    NewTask {
        project_id: String,
        launch_mode: LaunchMode,
        folder_history: HashMap<String, FolderHistoryState>,
        is_git_repo: bool,
        use_worktree: bool,
    },
    AddSshProject {
        editing_project_id: Option<String>,
        use_tmux: bool,
        forward_proxy: bool,
        has_saved_password: bool,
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
        is_running: bool,
        worktree_path: Option<String>,
        worktree_branch: Option<String>,
        worktree_dirty: bool,
    },
    ConfirmRemoveProject {
        project_id: String,
        name: String,
        session_count: usize,
        is_ssh: bool,
    },
    FilePreview {
        preview: FilePreview,
        pretty_mode: bool,
    },
    FileDiff(FileDiffPreview),
    RemoteControl,
    Broadcast {
        targets: Vec<String>,
    },
}

#[derive(Clone, Debug)]
pub enum RemoteAgentProbeState {
    Probing,
    Detected(Vec<DetectedAgent>),
    Unavailable,
}

#[derive(Clone, Debug)]
pub enum ContextMenuKind {
    Project {
        project_id: String,
        pos: Point<Pixels>,
    },
    Session {
        session_id: String,
        pos: Point<Pixels>,
    },
    Group {
        group_id: String,
        pos: Point<Pixels>,
    },
}

#[derive(Clone, Debug)]
pub struct DraggedProject {
    pub project_id: String,
    pub label: String,
    pub source_index: usize,
    pub source_pinned: bool,
    pub source_group_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct DraggedSession {
    pub session_id: String,
    pub project_id: String,
    pub label: String,
    pub source_index: usize,
}

pub struct BresoWorkspace {
    pub runtime: Arc<tokio::runtime::Runtime>,
    pub config: AppConfig,
    pub env: DetectedEnvironment,
    pub env_probe_done: bool,
    pub proxy_manager: Arc<ProxyRouterManager>,
    pub hook_server: Option<Arc<HookServer>>,
    pub sessions: Arc<SessionManager>,
    pub tasks: Vec<PersistedTask>,
    pub project_branches: HashMap<String, Option<String>>,

    pub active_session_id: Option<String>,
    pub terminal_view: Entity<TerminalView>,
    pub companion_terminal_view: Entity<TerminalView>,
    pub companion_sessions: HashMap<String, Arc<LiveTerminalSession>>,
    pub companion_open_sessions: HashSet<String>,
    pub companion_height: f32,
    pub root_focus: FocusHandle,
    pub window_is_active: bool,
    pub notified_attention_sessions: HashSet<String>,
    pub notified_team_waiting: HashSet<String>,
    /// Per-session serialization lanes for follow-up prompt delivery. A second send waits instead
    /// of interleaving paste/Enter retries with the first (matching Orca's per-PTY submit queue).
    pub followup_lanes: HashMap<String, Arc<tokio::sync::Mutex<()>>>,

    // Left Icon Rail & View Mode
    pub view_mode: WorkspaceViewMode,
    pub mission_filter: MissionFilter,
    /// Mission Control grouping: urgency sections or per-project sections.
    pub mission_sort: MissionSort,
    pub pulse_tick: u8,
    /// Keyboard-focused card in Mission Control / Waiting Inbox.
    pub mission_focus_id: Option<String>,
    /// Session currently shown in the Peek overlay (Space key).
    pub peek_session_id: Option<String>,
    /// Fleet view to return to after opening a terminal from the wall/inbox.
    pub return_view: Option<WorkspaceViewMode>,
    /// Multi-selected live sessions for Broadcast in Mission Control / Waiting Inbox.
    pub mission_selected_ids: Vec<String>,
    /// Text field rendered inside the Broadcast modal.
    pub broadcast_input: Entity<TextInput>,

    // Lightweight Teams (fixed-stage Workflow + dynamic Swarm)
    pub team_runs: Vec<TeamRun>,
    /// Team ids interrupted by app restart that should auto-resume on the next tick.
    pub startup_resume_ids: Vec<String>,
    /// Selected Team template inside the unified New Task modal (None = single agent task).
    pub new_task_team_kind: Option<TeamKind>,
    pub workflow_model_inputs: Vec<Entity<TextInput>>,
    pub workflow_stage_agents: Vec<String>,
    pub workflow_picker_stage: Option<usize>,
    pub workflow_model_picker: Option<usize>,
    /// Automatic capability-profile routing for Workflow stages (manual pickers still available).
    pub workflow_auto_route: bool,
    /// Swarm setup mode: Auto / Coordinator-only / Manual.
    pub swarm_mode: SwarmSetupMode,
    /// Explicitly user-chosen Coordinator harness (empty = not chosen yet).
    pub swarm_lead_agent: String,
    /// Explicitly user-assigned harness per canonical Swarm role (aligned with SWARM_ROLES).
    pub swarm_role_agents: Vec<String>,
    /// Optional model input per canonical Swarm role.
    pub swarm_role_models: Vec<Entity<TextInput>>,
    pub swarm_role_picker: Option<usize>,
    pub swarm_role_model_picker: Option<usize>,
    pub swarm_agent_picker: bool,
    pub swarm_model_input: Entity<TextInput>,
    pub swarm_model_picker: bool,
    pub team_board_input: Entity<TextInput>,
    /// Fingerprint of Team/member states to refresh Sidebar/Mission Control previews on changes.
    pub team_ui_fingerprint: String,

    // Sidebar state
    pub sidebar_open: bool,
    pub sidebar_filter_input: Entity<TextInput>,
    pub sidebar_filter: String,
    pub sidebar_filter_tab: SidebarFilterTab,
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
    pub right_panel_width: f32,
    pub right_panel_resizing: bool,
    pub right_panel_tab: RightPanelTab,
    pub right_filter_input: Entity<TextInput>,
    pub right_filter: String,
    pub changes_view_mode: ChangesViewMode,
    pub changes_status_filter: ChangesStatusFilter,
    pub collapsed_change_dirs: HashSet<String>,
    pub links_category_filter: LinksCategoryFilter,
    pub links_view_mode: LinksViewMode,
    pub expanded_link_domains: HashSet<String>,
    pub collapsed_link_domains: HashSet<String>,
    pub pinned_links: HashSet<String>,
    pub collapsed_right_sections: HashSet<&'static str>,
    pub expanded_dirs: HashSet<String>,
    pub dir_cache: HashMap<String, Vec<DirEntryInfo>>,
    pub workspace_activity: WorkspaceFileActivity,
    pub workspace_activity_cwd: String,
    pub activity_in_flight: bool,
    pub remote_activity_notice: Option<String>,
    pub git_repo_status: GitRepoStatus,
    pub commit_msg_input: Entity<TextInput>,
    pub commit_amend: bool,
    pub selected_commit_paths: HashSet<String>,
    pub commit_selection_cwd: String,
    pub git_op_running: bool,
    pub last_git_op: Option<GitCmdOutput>,
    pub git_log_expanded: bool,
    pub git_branch_menu_open: bool,
    pub git_more_menu_open: bool,
    pub new_branch_input: Entity<TextInput>,
    pub pending_discard: Option<DiscardConfirmTarget>,

    // Modals & form inputs
    pub modal: ActiveModal,
    pub new_task_title_input: Entity<TextInput>,
    pub quick_switcher_input: Entity<TextInput>,
    pub quick_switcher_query: String,

    // Add/Edit Remote SSH Project modal state & per-SSH-project remote CLI probe cache
    pub ssh_config_hosts: Vec<SshConfigHost>,
    pub ssh_host_input: Entity<TextInput>,
    pub ssh_path_input: Entity<TextInput>,
    pub ssh_name_input: Entity<TextInput>,
    pub ssh_identity_input: Entity<TextInput>,
    pub ssh_password_input: Entity<TextInput>,
    pub remote_agent_probes: HashMap<String, RemoteAgentProbeState>,

    // Settings proxy profile draft & diagnostics
    pub proxy_name_input: Entity<TextInput>,
    pub proxy_url_input: Entity<TextInput>,
    pub proxy_ca_input: Entity<TextInput>,
    pub custom_term_input: Entity<TextInput>,
    pub probe_results: Vec<ProxyProbeResult>,
    pub probing: bool,

    // Settings custom agent draft
    pub agent_name_input: Entity<TextInput>,
    pub agent_cmd_input: Entity<TextInput>,
    pub agent_args_input: Entity<TextInput>,
    pub agent_resume_input: Entity<TextInput>,
    pub agent_hook_kind: AgentHookKind,

    // Mobile Remote Control (zero-server embedded PWA + Auto / Tailscale / Cloudflare Named / Custom)
    pub remote_control: Option<RemoteControlHandle>,
    pub remote_custom_url_input: Entity<TextInput>,
    pub remote_cf_token_input: Entity<TextInput>,
    pub remote_local_port_input: Entity<TextInput>,
    pub remote_ssh_host_input: Entity<TextInput>,
    pub remote_ssh_identity_input: Entity<TextInput>,
    pub remote_ssh_password_input: Entity<TextInput>,
    pub remote_ssh_use_keychain: bool,
    pub remote_tailscale_probe: Option<TailscaleProbeResult>,
    pub remote_tailscale_probing: bool,
    last_remote_devices_gen: u64,
    last_remote_was_running: bool,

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
        ipc_rx: Option<mpsc::Receiver<IpcEnvelope>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let config = config_store::load_config();
        crate::ui::palette::set_active_skin(config.app_skin);
        let recovery_notice = config_store::take_last_recovery_notice();
        let tasks = task_store::load_tasks();
        let mut team_runs = team::load_runs();
        if team::normalize_loaded_runs(&mut team_runs) {
            team::save_runs(&team_runs);
        }
        let startup_resume_ids: Vec<String> = team_runs
            .iter()
            .filter(|r| r.resume_pending)
            .map(|r| r.id.clone())
            .collect();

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
            let branch = if proj.target.is_ssh() {
                None
            } else {
                read_git_branch(&proj.path)
            };
            project_branches.insert(proj.id.clone(), branch);
        }

        let initial_env = DetectedEnvironment {
            shell: platform::default_shell(),
            shell_path_env: std::env::var("PATH").unwrap_or_default(),
            shell_proxies: Default::default(),
            system_proxy: env_probe::probe_system_proxy(),
            recommended_mode: ProxyMode::InheritShell,
            installed_terminals: platform::detect_installed_terminals(),
            available_shells: platform::detect_available_shells(),
            detected_agents: config
                .agents
                .iter()
                .map(|a| crate::models::DetectedAgent {
                    id: a.id.clone(),
                    available: a.id == "shell",
                    resolved_path: None,
                })
                .collect(),
            discovered_models: HashMap::new(),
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
        let weak_open_file = cx.weak_entity();
        let terminal_view = cx.new(|cx| {
            TerminalView::new(
                TerminalAppearance {
                    language: config.language,
                    theme: resolved_theme,
                    font_family: font_family.clone(),
                    font_size,
                    default_font_size,
                    line_spacing,
                },
                move |sid, window, cx| {
                    let _ = weak_resume.update(cx, |this, cx| {
                        this.resume_session(&sid, ResumeMode::WakeOnly, window, cx);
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
            .with_on_open_file(move |path, _window, cx| {
                let _ = weak_open_file.update(cx, |this, cx| {
                    this.open_file_preview(&path, cx);
                });
            })
        });

        let weak_comp_open_file = cx.weak_entity();
        let companion_terminal_view = cx.new(|cx| {
            TerminalView::new(
                TerminalAppearance {
                    language: config.language,
                    theme: resolved_theme,
                    font_family: font_family.clone(),
                    font_size,
                    default_font_size,
                    line_spacing,
                },
                |_sid, _window, _cx| {},
                |_new_sz, _cx| {},
                cx,
            )
            .with_on_open_file(move |path, _window, cx| {
                let _ = weak_comp_open_file.update(cx, |this, cx| {
                    this.open_file_preview(&path, cx);
                });
            })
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

        let weak_b_sub = cx.weak_entity();
        let weak_b_esc = cx.weak_entity();
        let broadcast_input = cx.new(|cx| {
            TextInput::new("Message to broadcast... (Enter to send)", cx)
                .with_font_size(12.5)
                .on_submit(move |val, window, cx| {
                    let text = val.to_string();
                    let _ = weak_b_sub.update(cx, |this, cx| {
                        this.submit_broadcast_modal(text, window, cx);
                    });
                })
                .on_escape(move |window, cx| {
                    let _ = weak_b_esc.update(cx, |this, cx| {
                        this.close_modal(window, cx);
                    });
                })
        });

        let model_placeholder = if config.language.is_zh() {
            "模型（留空用默认）"
        } else {
            "Model (blank = default)"
        };
        let mut workflow_model_inputs = Vec::new();
        for _ in 0..team::STAGE_COUNT {
            let weak_m_sub = cx.weak_entity();
            let weak_m_esc = cx.weak_entity();
            workflow_model_inputs.push(cx.new(|cx| {
                TextInput::new(model_placeholder, cx)
                    .with_font_size(11.5)
                    .on_submit(move |_val, _window, cx| {
                        let _ = weak_m_sub.update(cx, |this, cx| {
                            this.dismiss_team_pickers(cx);
                        });
                    })
                    .on_escape(move |window, cx| {
                        let _ = weak_m_esc.update(cx, |this, cx| {
                            if !this.dismiss_team_pickers(cx) {
                                this.close_modal(window, cx);
                            }
                        });
                    })
            }));
        }

        let swarm_model_placeholder = if config.language.is_zh() {
            "模型（留空用默认）"
        } else {
            "Model (blank = default)"
        };
        let mut swarm_role_models = Vec::new();
        for _ in 0..team::SWARM_ROLES.len() {
            let weak_m_sub = cx.weak_entity();
            let weak_m_esc = cx.weak_entity();
            swarm_role_models.push(cx.new(|cx| {
                TextInput::new(swarm_model_placeholder, cx)
                    .with_font_size(11.5)
                    .on_submit(move |_val, _window, cx| {
                        let _ = weak_m_sub.update(cx, |this, cx| {
                            this.dismiss_team_pickers(cx);
                        });
                    })
                    .on_escape(move |window, cx| {
                        let _ = weak_m_esc.update(cx, |this, cx| {
                            if !this.dismiss_team_pickers(cx) {
                                this.close_modal(window, cx);
                            }
                        });
                    })
            }));
        }
        let weak_sm_sub = cx.weak_entity();
        let weak_sm_esc = cx.weak_entity();
        let swarm_model_input = cx.new(|cx| {
            TextInput::new(swarm_model_placeholder, cx)
                .with_font_size(11.5)
                .on_submit(move |_val, _window, cx| {
                    let _ = weak_sm_sub.update(cx, |this, cx| {
                        this.dismiss_team_pickers(cx);
                    });
                })
                .on_escape(move |window, cx| {
                    let _ = weak_sm_esc.update(cx, |this, cx| {
                        if !this.dismiss_team_pickers(cx) {
                            this.close_modal(window, cx);
                        }
                    });
                })
        });
        let board_placeholder = if config.language.is_zh() {
            "发到共享 Board…"
        } else {
            "Message the Board..."
        };
        let weak_tb_sub = cx.weak_entity();
        let team_board_input = cx.new(|cx| {
            TextInput::new(board_placeholder, cx)
                .with_font_size(11.5)
                .on_submit(move |val, window, cx| {
                    let text = val.to_string();
                    let _ = weak_tb_sub.update(cx, |this, cx| {
                        this.submit_team_board_message(text, window, cx);
                    });
                })
        });

        let weak_nt_sub = cx.weak_entity();
        let weak_nt_esc = cx.weak_entity();
        let new_task_placeholder = if config.language.is_zh() {
            "描述任务或目标，回车开始…"
        } else {
            "Describe a task or goal… (Enter to start)"
        };
        let new_task_title_input = cx.new(|cx| {
            TextInput::new(new_task_placeholder, cx)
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

        let agent_name_input =
            cx.new(|cx| TextInput::new("Display name (e.g. Goose, Amp)", cx).with_font_size(12.0));
        let agent_cmd_input =
            cx.new(|cx| TextInput::new("Command binary (e.g. goose)", cx).with_font_size(12.0));
        let agent_args_input = cx.new(|cx| {
            TextInput::new("Default args (space-separated, optional)", cx).with_font_size(12.0)
        });
        let agent_resume_input = cx.new(|cx| {
            TextInput::new("Resume args (e.g. session -r, optional)", cx).with_font_size(12.0)
        });

        let weak_ssh_sub = cx.weak_entity();
        let weak_ssh_esc = cx.weak_entity();
        let ssh_host_input = cx.new(|cx| {
            TextInput::new(
                "SSH host (e.g. gpu-box, user@10.0.1.5, or ssh://host/path)",
                cx,
            )
            .with_font_size(12.5)
            .on_submit(move |_, window, cx| {
                let _ = weak_ssh_sub.update(cx, |this, cx| {
                    this.submit_add_ssh_project(window, cx);
                });
            })
            .on_escape(move |window, cx| {
                let _ = weak_ssh_esc.update(cx, |this, cx| {
                    this.close_modal(window, cx);
                });
            })
        });
        let weak_ssh_path_sub = cx.weak_entity();
        let weak_ssh_path_esc = cx.weak_entity();
        let ssh_path_input = cx.new(|cx| {
            TextInput::new("Remote path (e.g. ~/code/api or /srv/app, default ~)", cx)
                .with_font_size(12.0)
                .on_submit(move |_, window, cx| {
                    let _ = weak_ssh_path_sub.update(cx, |this, cx| {
                        this.submit_add_ssh_project(window, cx);
                    });
                })
                .on_escape(move |window, cx| {
                    let _ = weak_ssh_path_esc.update(cx, |this, cx| {
                        this.close_modal(window, cx);
                    });
                })
        });
        let weak_ssh_name_sub = cx.weak_entity();
        let weak_ssh_name_esc = cx.weak_entity();
        let ssh_name_input = cx.new(|cx| {
            TextInput::new("Display name (optional, e.g. GPU Box, Prod API)", cx)
                .with_font_size(12.0)
                .on_submit(move |_, window, cx| {
                    let _ = weak_ssh_name_sub.update(cx, |this, cx| {
                        this.submit_add_ssh_project(window, cx);
                    });
                })
                .on_escape(move |window, cx| {
                    let _ = weak_ssh_name_esc.update(cx, |this, cx| {
                        this.close_modal(window, cx);
                    });
                })
        });
        let weak_ssh_id_sub = cx.weak_entity();
        let weak_ssh_id_esc = cx.weak_entity();
        let ssh_identity_input = cx.new(|cx| {
            TextInput::new(
                "Identity file / .pem key (optional, e.g. ~/.ssh/ecs.pem)",
                cx,
            )
            .with_font_size(12.0)
            .on_submit(move |_, window, cx| {
                let _ = weak_ssh_id_sub.update(cx, |this, cx| {
                    this.submit_add_ssh_project(window, cx);
                });
            })
            .on_escape(move |window, cx| {
                let _ = weak_ssh_id_esc.update(cx, |this, cx| {
                    this.close_modal(window, cx);
                });
            })
        });
        let weak_ssh_pw_sub = cx.weak_entity();
        let weak_ssh_pw_esc = cx.weak_entity();
        let pw_placeholder = format!(
            "Password (optional · stored in {}, never in config.json)",
            platform::keychain_display_name()
        );
        let ssh_password_input = cx.new(|cx| {
            TextInput::new(pw_placeholder, cx)
                .with_font_size(12.0)
                .with_masked(true)
                .on_submit(move |_, window, cx| {
                    let _ = weak_ssh_pw_sub.update(cx, |this, cx| {
                        this.submit_add_ssh_project(window, cx);
                    });
                })
                .on_escape(move |window, cx| {
                    let _ = weak_ssh_pw_esc.update(cx, |this, cx| {
                        this.close_modal(window, cx);
                    });
                })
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
                this.env_probe_done = true;
                cx.notify();
            });
        })
        .detach();

        // Loop 1: Lightweight UI-version sync, exited-session proxy cleanup, and toast expiry (200ms)
        let sessions_for_poll = Arc::clone(&sessions);
        cx.spawn(async move |weak, cx| {
            let mut last_fleet_refresh = Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let current_ver = sessions_for_poll.ui_version.load(Ordering::Acquire);
                let exited_ids = sessions_for_poll.drain_exited_session_ids();
                let ok = weak.update(cx, |this, cx| {
                    let mut dirty = false;
                    if current_ver != this.last_ui_version {
                        this.last_ui_version = current_ver;
                        this.check_and_send_attention_notifications(cx);
                        dirty = true;
                    }
                    if let Some(ref rc) = this.remote_control {
                        let snap = rc.snapshot();
                        match snap.phase {
                            RemoteServerPhase::Running => {
                                this.last_remote_was_running = true;
                            }
                            RemoteServerPhase::Error { .. } => {
                                if this.last_remote_was_running {
                                    this.last_remote_was_running = false;
                                    let msg = this
                                        .t(
                                            "Phone remote disconnected — click the phone icon to reconnect",
                                            "手机远程连接已断开，点击顶栏手机图标重连",
                                        )
                                        .to_string();
                                    this.set_toast(msg, true, cx);
                                    dirty = true;
                                }
                            }
                            RemoteServerPhase::Starting | RemoteServerPhase::Stopped => {
                                this.last_remote_was_running = false;
                            }
                        }
                        if snap.devices_dirty_gen != this.last_remote_devices_gen {
                            this.last_remote_devices_gen = snap.devices_dirty_gen;
                            this.config.remote_control.paired_devices = snap.paired_devices;
                            this.save_config_now(cx);
                            dirty = true;
                        }
                    } else {
                        this.last_remote_was_running = false;
                    }
                    // Output-driven 5Hz pulse: only while a Running session emitted output recently
                    // (<1.5s). Quiet Running and idle fleets stay at 0Hz. Fleet views get a 1Hz clock
                    // so relative ages / fresh-Attention borders do not freeze when nothing is Running.
                    let now_ms = crate::session_manager::now_epoch_ms();
                    let infos_now = this.sessions.list_infos();
                    let digests_now = this.sessions.digests(None);
                    let has_recent_output = infos_now.values().any(|i| {
                        i.status == SessionStatus::Running
                            && digests_now
                                .get(&i.id)
                                .and_then(|d| d.last_output_at_ms)
                                .is_some_and(|ts| now_ms.saturating_sub(ts) < 1_500)
                    });
                    // 5 Hz only when the focused terminal is actually producing output. Mission
                    // Control is intentionally static (no pulsing/shimmering chrome) and only
                    // refreshes its 1 Hz age clock or on real state/output events.
                    let terminal_animating = this.view_mode == WorkspaceViewMode::Terminal
                        && this.window_is_active
                        && has_recent_output;
                    if terminal_animating {
                        this.pulse_tick = this.pulse_tick.wrapping_add(1);
                        dirty = true;
                    }
                    if matches!(
                        this.view_mode,
                        WorkspaceViewMode::MissionControl | WorkspaceViewMode::WaitingInbox
                    ) && last_fleet_refresh.elapsed() >= Duration::from_secs(1)
                    {
                        last_fleet_refresh = Instant::now();
                        if infos_now
                            .values()
                            .any(|i| i.is_live || i.status == SessionStatus::Attention)
                        {
                            dirty = true;
                        }
                    }
                    if !exited_ids.is_empty() {
                        let pm = Arc::clone(&this.proxy_manager);
                        for sid in exited_ids {
                            // Remove synchronously after live-check (shutdown() is non-blocking)
                            // so a fast restart can never lose its newly registered proxy handle.
                            if !this.sessions.get(&sid).is_some_and(|s| s.is_live()) {
                                this.runtime.block_on(pm.remove_session(&sid));
                            }
                        }
                        dirty = true;
                    }
                    if let Some((_, _, at)) = this.toast {
                        if at.elapsed() > Duration::from_secs(5) {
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
            }
        })
        .detach();

        // Loop 2: Independent right-panel git/filesystem activity refresh (3s, local projects only;
        // SSH projects refresh on-demand on select / Refresh to avoid spamming remote hosts)
        cx.spawn(async move |weak, cx| loop {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let maybe_target = weak.update(cx, |this, _cx| {
                if !this.right_panel_open || this.activity_in_flight {
                    return None;
                }
                let info = this.active_session_info()?;
                if info.target.is_ssh() {
                    return None;
                }
                let since = this.active_session_started_at();
                this.activity_in_flight = true;
                Some((info.cwd, since))
            });
            let Ok(maybe_target) = maybe_target else {
                break;
            };
            if let Some((cwd, since)) = maybe_target {
                let cwd_bg = cwd.clone();
                let (fresh, repo_status) = cx
                    .background_executor()
                    .spawn(async move {
                        let act = read_workspace_file_activity(&cwd_bg, since);
                        let st = if act.is_git_repo {
                            git_ops::read_git_repo_status(&cwd_bg)
                        } else {
                            GitRepoStatus::default()
                        };
                        (act, st)
                    })
                    .await;
                let _ = weak.update(cx, |this, cx| {
                    this.activity_in_flight = false;
                    if this.active_session_info().map(|s| s.cwd).as_deref() == Some(cwd.as_str())
                        && (this.workspace_activity != fresh
                            || this.git_repo_status != repo_status
                            || this.workspace_activity_cwd != cwd)
                    {
                        this.workspace_activity = fresh;
                        this.git_repo_status = repo_status;
                        this.workspace_activity_cwd = cwd.clone();
                        this.sync_commit_selection_for_cwd(&cwd);
                        cx.notify();
                    }
                });
            }
        })
        .detach();

        // Loop 3: Independent dirty-only ANSI snapshot saver (60s)
        let sessions_for_snap = Arc::clone(&sessions);
        cx.spawn(async move |weak, cx| loop {
            cx.background_executor()
                .timer(Duration::from_secs(60))
                .await;
            if weak.upgrade().is_none() {
                break;
            }
            let sess_snap = Arc::clone(&sessions_for_snap);
            cx.background_executor()
                .spawn(async move {
                    sess_snap.snapshot_live_sessions();
                })
                .await;
        })
        .detach();

        // Loop 4: Independent OS System Proxy watcher (10s)
        cx.spawn(async move |weak, cx| loop {
            cx.background_executor()
                .timer(Duration::from_secs(10))
                .await;
            if weak.upgrade().is_none() {
                break;
            }
            let fresh_sys = cx
                .background_executor()
                .spawn(async move { env_probe::probe_system_proxy() })
                .await;
            let ok = weak.update(cx, |this, cx| {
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
            if ok.is_err() {
                break;
            }
        })
        .detach();

        // Loop 5: Local CLI control plane IPC dispatcher (`Breso list|new|send|tail|focus`)
        if let Some(rx) = ipc_rx {
            let weak_ipc = cx.weak_entity();
            window
                .spawn(cx, async move |cx| loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(45))
                        .await;
                    let mut batch = Vec::new();
                    let mut disconnected = false;
                    loop {
                        match rx.try_recv() {
                            Ok(env) => batch.push(env),
                            Err(mpsc::TryRecvError::Empty) => break,
                            Err(mpsc::TryRecvError::Disconnected) => {
                                disconnected = true;
                                break;
                            }
                        }
                    }
                    for env in batch {
                        let _ = cx.update(|window, app| {
                            let resp = weak_ipc
                                .update(app, |this, cx| {
                                    this.handle_ipc_command(env.command, window, cx)
                                })
                                .unwrap_or_else(|_| IpcResponse::err("Workspace closed"));
                            let _ = env.reply.send(resp);
                        });
                    }
                    if disconnected {
                        break;
                    }
                })
                .detach();
        }

        // Loop 6: Team orchestration tick (fixed-stage Workflow advancement + Swarm status)
        let weak_team_tick = cx.weak_entity();
        window
            .spawn(cx, async move |cx| loop {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let alive = cx.update(|window, app| {
                    weak_team_tick
                        .update(app, |this, cx| {
                            this.tick_team_runs(window, cx);
                        })
                        .is_ok()
                });
                if !alive.unwrap_or(false) {
                    break;
                }
            })
            .detach();

        // Keep window focus state strictly in sync with the OS so:
        // 1) Switching away from Breso never emits a belated ghost notification for a session
        //    the user was already looking at.
        // 2) Returning to Breso immediately clears the active task's notification banner.
        cx.observe_window_activation(window, |this, window, cx| {
            let active = window.is_window_active();
            if !active && this.window_is_active {
                if let Some(sid) = this.active_session_id.clone() {
                    if this
                        .sessions
                        .get(&sid)
                        .is_some_and(|s| s.info_snapshot().status == SessionStatus::Attention)
                    {
                        this.notified_attention_sessions.insert(sid);
                    }
                }
            }
            this.window_is_active = active;
            if active {
                if let Some(sid) = this.active_session_id.clone() {
                    if this.view_mode == WorkspaceViewMode::Terminal
                        && matches!(this.modal, ActiveModal::None)
                        && this.should_auto_dismiss_on_select(&sid)
                    {
                        if let Some(sess) = this.sessions.get(&sid) {
                            if sess.info_snapshot().status == SessionStatus::Attention {
                                sess.acknowledge_attention();
                                this.notified_attention_sessions.remove(&sid);
                            }
                        }
                    } else if this
                        .sessions
                        .get(&sid)
                        .is_some_and(|s| s.info_snapshot().status == SessionStatus::Attention)
                    {
                        this.notified_attention_sessions.insert(sid.clone());
                    }
                    cx.dismiss_system_notification(&sid).detach();
                }
            }
            cx.notify();
        })
        .detach();

        // Clicking a native OS Breso notification brings Breso to front and opens that exact task
        let weak_notif = cx.weak_entity();
        let notif_win_handle = window.window_handle();
        cx.on_system_notification_response(move |response, app| {
            let sid = response.tag.to_string();
            let _ = notif_win_handle.update(app, |_, window, cx| {
                cx.activate(true);
                window.activate_window();
                let _ = weak_notif.update(cx, |this, cx| {
                    this.select_session(&sid, window, cx);
                });
            });
        });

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

        let weak_commit_sub = cx.weak_entity();
        let commit_msg_input = cx.new(|cx| {
            TextInput::new("Commit message...", cx)
                .with_font_size(11.0)
                .on_submit(move |_, _w, cx| {
                    let _ = weak_commit_sub.update(cx, |this, cx| {
                        this.run_git_commit(cx);
                    });
                })
        });
        let weak_branch_sub = cx.weak_entity();
        let weak_branch_esc = cx.weak_entity();
        let new_branch_input = cx.new(|cx| {
            TextInput::new("New branch name...", cx)
                .with_font_size(11.0)
                .on_submit(move |_, _w, cx| {
                    let _ = weak_branch_sub.update(cx, |this, cx| {
                        this.run_git_create_branch(cx);
                    });
                })
                .on_escape(move |_, cx| {
                    let _ = weak_branch_esc.update(cx, |this, cx| {
                        this.git_branch_menu_open = false;
                        cx.notify();
                    });
                })
        });

        let initial_custom_remote = config
            .remote_control
            .custom_public_url
            .clone()
            .unwrap_or_default();
        let remote_custom_url_input = cx.new(|cx| {
            let mut ti = TextInput::new("https://breso.yourdomain.com", cx).with_font_size(11.5);
            if !initial_custom_remote.is_empty() {
                ti.set_text(initial_custom_remote, cx);
            }
            ti
        });
        let initial_cf_token = config
            .remote_control
            .cloudflare_tunnel_token
            .clone()
            .unwrap_or_default();
        let remote_cf_token_input = cx.new(|cx| {
            let mut ti = TextInput::new("eyJhIjoi... (Cloudflare Zero Trust Tunnel Token)", cx)
                .with_font_size(11.5)
                .with_masked(true);
            if !initial_cf_token.is_empty() {
                ti.set_text(initial_cf_token, cx);
            }
            ti
        });
        let initial_remote_port = config
            .remote_control
            .effective_fixed_local_port()
            .to_string();
        let remote_local_port_input = cx.new(|cx| {
            let mut ti = TextInput::new("41900", cx).with_font_size(11.5);
            ti.set_text(initial_remote_port, cx);
            ti
        });
        let initial_remote_ssh_host = config
            .remote_control
            .custom_ssh_host
            .clone()
            .unwrap_or_default();
        let remote_ssh_host_input = cx.new(|cx| {
            let mut ti = TextInput::new("user@vps.example.com (optional)", cx).with_font_size(11.5);
            if !initial_remote_ssh_host.is_empty() {
                ti.set_text(initial_remote_ssh_host, cx);
            }
            ti
        });
        let initial_remote_ssh_identity = config
            .remote_control
            .custom_ssh_identity
            .clone()
            .unwrap_or_default();
        let remote_ssh_identity_input = cx.new(|cx| {
            let mut ti = TextInput::new("~/.ssh/id_ed25519 (optional)", cx).with_font_size(11.5);
            if !initial_remote_ssh_identity.is_empty() {
                ti.set_text(initial_remote_ssh_identity, cx);
            }
            ti
        });
        let remote_ssh_password_input = cx.new(|cx| {
            TextInput::new(
                format!(
                    "Password -> {} (optional)",
                    platform::keychain_display_name()
                ),
                cx,
            )
            .with_font_size(11.5)
            .with_masked(true)
        });
        let remote_ssh_use_keychain = config.remote_control.custom_ssh_use_keychain;
        let first_session_id = tasks.first().map(|t| t.id.clone());
        let initial_available: Vec<String> = config
            .agents
            .iter()
            .filter(|a| !a.hidden && a.id != "shell")
            .map(|a| a.id.clone())
            .collect();
        let initial_stage_agents = team::default_stage_agents(&initial_available);
        let mut ws = Self {
            runtime,
            config,
            env: initial_env,
            env_probe_done: false,
            proxy_manager,
            hook_server,
            sessions,
            tasks,
            project_branches,
            active_session_id: first_session_id.clone(),
            terminal_view,
            companion_terminal_view,
            companion_sessions: HashMap::new(),
            companion_open_sessions: HashSet::new(),
            companion_height: 220.0,
            root_focus: cx.focus_handle(),
            window_is_active: true,
            notified_attention_sessions: HashSet::new(),
            notified_team_waiting: HashSet::new(),
            followup_lanes: HashMap::new(),
            view_mode: WorkspaceViewMode::Terminal,
            mission_filter: MissionFilter::Active,
            mission_sort: MissionSort::Project,
            pulse_tick: 0,
            mission_focus_id: None,
            peek_session_id: None,
            return_view: None,
            mission_selected_ids: Vec::new(),
            broadcast_input,
            team_runs,
            startup_resume_ids,
            new_task_team_kind: None,
            workflow_model_inputs,
            workflow_stage_agents: initial_stage_agents,
            workflow_picker_stage: None,
            workflow_model_picker: None,
            workflow_auto_route: true,
            swarm_mode: SwarmSetupMode::Auto,
            swarm_lead_agent: String::new(),
            swarm_role_agents: vec![String::new(); team::SWARM_ROLES.len()],
            swarm_role_models,
            swarm_role_picker: None,
            swarm_role_model_picker: None,
            swarm_agent_picker: false,
            swarm_model_input,
            swarm_model_picker: false,
            team_board_input,
            team_ui_fingerprint: String::new(),
            sidebar_open: true,
            sidebar_filter_input,
            sidebar_filter: String::new(),
            sidebar_filter_tab: SidebarFilterTab::All,
            expanded_idle_projects: HashSet::new(),
            renaming_session_id: None,
            rename_input,
            adding_group: false,
            group_name_input,
            open_context_menu: None,
            proxy_menu_open: false,
            external_menu_open: false,
            right_panel_open: true,
            right_panel_width: 320.0,
            right_panel_resizing: false,
            right_panel_tab: RightPanelTab::Changes,
            right_filter_input,
            right_filter: String::new(),
            changes_view_mode: ChangesViewMode::Tree,
            changes_status_filter: ChangesStatusFilter::All,
            collapsed_change_dirs: HashSet::new(),
            links_category_filter: LinksCategoryFilter::All,
            links_view_mode: LinksViewMode::ByDomain,
            expanded_link_domains: HashSet::new(),
            collapsed_link_domains: HashSet::new(),
            pinned_links: HashSet::new(),
            // Keep pre-existing Git changes & mentioned-only REF files collapsed by default
            collapsed_right_sections: HashSet::from(["other_changes", "ref_files"]),
            expanded_dirs: HashSet::new(),
            dir_cache: HashMap::new(),
            workspace_activity: WorkspaceFileActivity::default(),
            workspace_activity_cwd: String::new(),
            activity_in_flight: false,
            remote_activity_notice: None,
            git_repo_status: GitRepoStatus::default(),
            commit_msg_input,
            commit_amend: false,
            selected_commit_paths: HashSet::new(),
            commit_selection_cwd: String::new(),
            git_op_running: false,
            last_git_op: None,
            git_log_expanded: false,
            git_branch_menu_open: false,
            git_more_menu_open: false,
            new_branch_input,
            pending_discard: None,
            modal: ActiveModal::None,
            new_task_title_input,
            quick_switcher_input,
            quick_switcher_query: String::new(),
            ssh_config_hosts: Vec::new(),
            ssh_host_input,
            ssh_path_input,
            ssh_name_input,
            ssh_identity_input,
            ssh_password_input,
            remote_agent_probes: HashMap::new(),
            proxy_name_input,
            proxy_url_input,
            proxy_ca_input,
            custom_term_input,
            probe_results: Vec::new(),
            probing: false,
            agent_name_input,
            agent_cmd_input,
            agent_args_input,
            agent_resume_input,
            agent_hook_kind: AgentHookKind::None,
            remote_control: None,
            remote_custom_url_input,
            remote_cf_token_input,
            remote_local_port_input,
            remote_ssh_host_input,
            remote_ssh_identity_input,
            remote_ssh_password_input,
            remote_ssh_use_keychain,
            remote_tailscale_probe: None,
            remote_tailscale_probing: false,
            last_remote_devices_gen: 0,
            last_remote_was_running: false,
            iterm_profile,
            font_family,
            available_mono_fonts,
            toast: recovery_notice.map(|msg| (msg, true, Instant::now())),
            last_ui_version: 0,
        };

        if let Some(ref sid) = first_session_id {
            let sess = ws.sessions.get(sid);
            ws.terminal_view
                .update(cx, |tv, cx| tv.set_session(sess, cx));
        }
        ws.sync_input_placeholders(cx);
        // Populate initial right-hand Artifacts (git changes) & Files tree since panel opens by default
        ws.refresh_git_changes_now(cx);
        ws.refresh_active_files_root(cx);

        ws
    }

    pub(crate) fn t<'a>(&self, en: &'a str, zh: &'a str) -> &'a str {
        self.config.language.t(en, zh)
    }

    pub fn set_language(&mut self, language: UiLanguage, cx: &mut Context<Self>) {
        if self.config.language == language {
            return;
        }
        self.config.language = language;
        self.save_config_now(cx);
        crate::apply_app_menus(language, cx);
        self.terminal_view
            .update(cx, |tv, cx| tv.set_language(language, cx));
        self.companion_terminal_view
            .update(cx, |tv, cx| tv.set_language(language, cx));
        if let Some(ref rc) = self.remote_control {
            rc.set_language(language);
        }
        self.sync_input_placeholders(cx);
        let msg = language.t("Switched language to English", "界面语言已切换为简体中文");
        self.set_toast(msg, false, cx);
        cx.notify();
    }

    pub fn sync_input_placeholders(&mut self, cx: &mut Context<Self>) {
        let lang = self.config.language;
        let p_filter = lang.t("Filter projects & tasks...", "筛选项目或任务…");
        let p_rename = lang.t("Task title...", "任务标题…");
        let p_group = lang.t("New group name...", "新建分组名称…");
        let p_new_task = lang.t("Describe the task or goal...", "描述任务或目标…");
        let p_qs = lang.t("Jump to task or project...", "跳转到任务或项目…");
        let p_proxy_name = lang.t("Profile name (e.g. Clash)", "配置名称（如 Clash）");
        let p_proxy_url = lang.t(
            "http://127.0.0.1:7897 or socks5://127.0.0.1:1080",
            "http://127.0.0.1:7897 或 socks5://127.0.0.1:1080",
        );
        let p_proxy_ca = lang.t("Optional CA cert path (.pem)", "可选 CA 证书路径 (.pem)");
        let p_custom_term = lang.t(
            "Custom terminal template ({cwd}, {command})",
            "自定义外部终端命令模板（支持 {cwd}、{command}）",
        );
        let p_agent_name = lang.t(
            "Display name (e.g. Goose, Amp)",
            "显示名称（如 Goose、Amp）",
        );
        let p_agent_cmd = lang.t("Command binary (e.g. goose)", "命令二进制名（如 goose）");
        let p_agent_args = lang.t(
            "Default args (space-separated, optional)",
            "默认参数（空格分隔，可选）",
        );
        let p_agent_resume = lang.t(
            "Resume args (e.g. session -r, optional)",
            "续聊参数（如 session -r，可选）",
        );
        let p_ssh_host = lang.t(
            "SSH host (e.g. gpu-box, user@10.0.1.5, or ssh://host/path)",
            "SSH 主机（如 gpu-box、user@10.0.1.5 或 ssh://host/path）",
        );
        let p_ssh_path = lang.t(
            "Remote path (e.g. ~/code/api or /srv/app, default ~)",
            "远端目录（如 ~/code/api 或 /srv/app，默认 ~）",
        );
        let p_ssh_name = lang.t(
            "Display name (optional, e.g. GPU Box, Prod API)",
            "显示名称（可选，如 GPU 训练机、Prod API）",
        );
        let p_ssh_id = lang.t(
            "Identity file / .pem key (optional, e.g. ~/.ssh/ecs.pem)",
            "私钥 / 证书路径（可选，如 ~/.ssh/ecs.pem）",
        );
        let p_ssh_pw = if lang.is_zh() {
            format!(
                "密码（可选 · 安全存入 {}，绝不写入 config.json）",
                platform::keychain_display_name()
            )
        } else {
            format!(
                "Password (optional · stored in {}, never in config.json)",
                platform::keychain_display_name()
            )
        };
        let p_right_filter = lang.t("Filter changes, links, files...", "筛选变更、链接或文件…");
        let p_commit_msg = lang.t("Commit message... (Enter)", "输入提交信息…（回车提交）");
        let p_new_branch = lang.t("New branch name...", "新建分支名称…");

        self.sidebar_filter_input
            .update(cx, |i, cx| i.set_placeholder(p_filter, cx));
        self.rename_input
            .update(cx, |i, cx| i.set_placeholder(p_rename, cx));
        self.group_name_input
            .update(cx, |i, cx| i.set_placeholder(p_group, cx));
        self.new_task_title_input
            .update(cx, |i, cx| i.set_placeholder(p_new_task, cx));
        self.quick_switcher_input
            .update(cx, |i, cx| i.set_placeholder(p_qs, cx));
        self.proxy_name_input
            .update(cx, |i, cx| i.set_placeholder(p_proxy_name, cx));
        self.proxy_url_input
            .update(cx, |i, cx| i.set_placeholder(p_proxy_url, cx));
        self.proxy_ca_input
            .update(cx, |i, cx| i.set_placeholder(p_proxy_ca, cx));
        self.custom_term_input
            .update(cx, |i, cx| i.set_placeholder(p_custom_term, cx));
        self.agent_name_input
            .update(cx, |i, cx| i.set_placeholder(p_agent_name, cx));
        self.agent_cmd_input
            .update(cx, |i, cx| i.set_placeholder(p_agent_cmd, cx));
        self.agent_args_input
            .update(cx, |i, cx| i.set_placeholder(p_agent_args, cx));
        self.agent_resume_input
            .update(cx, |i, cx| i.set_placeholder(p_agent_resume, cx));
        self.ssh_host_input
            .update(cx, |i, cx| i.set_placeholder(p_ssh_host, cx));
        self.ssh_path_input
            .update(cx, |i, cx| i.set_placeholder(p_ssh_path, cx));
        self.ssh_name_input
            .update(cx, |i, cx| i.set_placeholder(p_ssh_name, cx));
        self.ssh_identity_input
            .update(cx, |i, cx| i.set_placeholder(p_ssh_id, cx));
        self.ssh_password_input
            .update(cx, |i, cx| i.set_placeholder(p_ssh_pw, cx));
        self.right_filter_input
            .update(cx, |i, cx| i.set_placeholder(p_right_filter, cx));
        self.commit_msg_input
            .update(cx, |i, cx| i.set_placeholder(p_commit_msg, cx));
        self.new_branch_input
            .update(cx, |i, cx| i.set_placeholder(p_new_branch, cx));
    }

    pub fn set_toast(&mut self, msg: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        self.toast = Some((msg.into(), is_error, Instant::now()));
        cx.notify();
    }

    pub fn save_config_now(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = config_store::save_config(&self.config) {
            let msg = if self.config.language.is_zh() {
                format!("保存配置失败：{e}")
            } else {
                format!("Failed saving config: {e}")
            };
            self.set_toast(msg, true, cx);
        }
    }

    fn raw_session_infos(&self) -> Vec<SessionInfo> {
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
        let mut leftovers: Vec<SessionInfo> = live_map
            .into_iter()
            .filter(|(id, _)| !seen.contains(id))
            .map(|(_, info)| info)
            .collect();
        leftovers.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        out.extend(leftovers);
        out
    }

    /// Session lookup for an individual task/member (live snapshot or dormant persisted task).
    pub(crate) fn session_info_by_id(&self, session_id: &str) -> Option<SessionInfo> {
        self.sessions
            .get(session_id)
            .map(|s| s.info_snapshot())
            .or_else(|| {
                self.tasks
                    .iter()
                    .find(|t| t.id == session_id)
                    .map(|t| t.to_stopped_session_info())
            })
    }

    /// Synthetic composite-task row for a Team parent (rendered in Sidebar / Mission Control / Waiting).
    pub(crate) fn team_session_info(&self, run: &TeamRun) -> SessionInfo {
        let lang = self.config.language;
        let member_statuses: Vec<SessionStatus> = run
            .members
            .iter()
            .filter_map(|m| self.session_info_by_id(&m.task_id))
            .map(|info| info.status)
            .collect();
        let any_live = run
            .members
            .iter()
            .any(|m| self.sessions.get(&m.task_id).is_some_and(|s| s.is_live()));
        let any_running = member_statuses
            .iter()
            .any(|st| matches!(st, SessionStatus::Starting | SessionStatus::Running));
        let status = if run.pending_question.is_some() && !run.acknowledged {
            SessionStatus::Attention
        } else {
            match run.status {
                team::TeamStatus::Completed => {
                    if run.acknowledged {
                        SessionStatus::Idle
                    } else {
                        SessionStatus::Attention
                    }
                }
                team::TeamStatus::Waiting => {
                    if run.acknowledged {
                        SessionStatus::Idle
                    } else {
                        SessionStatus::Attention
                    }
                }
                team::TeamStatus::Running => {
                    if run.awaiting_confirmation && !any_running && !run.acknowledged {
                        SessionStatus::Attention
                    } else {
                        SessionStatus::Running
                    }
                }
                team::TeamStatus::Failed | team::TeamStatus::Interrupted => SessionStatus::Stopped,
            }
        };
        let workspace = self
            .config
            .projects
            .iter()
            .find(|p| p.id == run.project_id)
            .map(|p| p.path.clone())
            .unwrap_or_default();
        let raw_goal = run.goal.split_whitespace().collect::<Vec<_>>().join(" ");
        let goal_title = if raw_goal.chars().count() > 24 {
            format!("{}…", raw_goal.chars().take(24).collect::<String>())
        } else if raw_goal.is_empty() {
            lang.t("Untitled Team", "未命名 Team").to_string()
        } else {
            raw_goal
        };
        let kind_label = if run.kind == TeamKind::Workflow {
            lang.t("Workflow", "Workflow")
        } else {
            lang.t("Swarm", "Swarm")
        };
        SessionInfo {
            id: run.id.clone(),
            project_id: run.project_id.clone(),
            agent_id: run.kind.agent_id().to_string(),
            agent_name: format!("Team {kind_label}"),
            title: goal_title,
            custom_title: true,
            cwd: workspace,
            target: WorkspaceTarget::Local,
            worktree_path: None,
            worktree_branch: None,
            pinned_cwd: None,
            git_branch: None,
            runtime: RuntimeKind::BuiltinPty,
            status,
            proxy_mode: ProxyMode::InheritShell,
            local_proxy_port: None,
            router_wired: false,
            is_live: any_live || run.status.is_active(),
            created_at: run.created_at,
        }
    }

    /// UI-facing session list: regular tasks plus one synthetic parent row per Team; Team members
    /// are nested under their parent instead of appearing as top-level tasks.
    pub fn all_session_infos(&self) -> Vec<SessionInfo> {
        let member_ids: HashSet<&str> = self
            .team_runs
            .iter()
            .flat_map(|r| {
                r.members
                    .iter()
                    .map(|m| m.task_id.as_str())
                    .chain(r.archived_task_ids.iter().map(String::as_str))
            })
            .collect();
        let mut out: Vec<SessionInfo> = self
            .raw_session_infos()
            .into_iter()
            .filter(|s| !member_ids.contains(s.id.as_str()))
            .collect();
        for run in &self.team_runs {
            out.push(self.team_session_info(run));
        }
        out
    }

    /// Control-plane view: includes member tasks (plus synthetic Team parent rows) so agents can
    /// inspect and drive workers through the Breso CLI.
    pub fn ipc_session_infos(&self) -> Vec<SessionInfo> {
        let mut out = self.raw_session_infos();
        for run in &self.team_runs {
            out.push(self.team_session_info(run));
        }
        out
    }

    pub fn active_session_info(&self) -> Option<SessionInfo> {
        let sid = self.active_session_id.as_deref()?;
        self.session_info_by_id(sid).or_else(|| {
            self.team_runs
                .iter()
                .find(|r| r.id == sid)
                .map(|r| self.team_session_info(r))
        })
    }

    pub fn effective_shell(&self) -> String {
        self.config
            .default_shell_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.env.shell.clone())
    }

    /// Grouped Mission Control / Waiting Inbox board in exact rendered order.
    pub(crate) fn mission_board(&self) -> Vec<crate::ui::mission_control::MissionBoardSection> {
        let waiting_only = self.view_mode == WorkspaceViewMode::WaitingInbox;
        let digests = self.sessions.digests(None);
        let project_order: Vec<String> =
            self.config.projects.iter().map(|p| p.id.clone()).collect();
        let project_names: HashMap<String, String> = self
            .config
            .projects
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        let visible_sessions: Vec<SessionInfo> = self.all_session_infos();
        crate::ui::mission_control::build_mission_board(
            visible_sessions,
            &digests,
            self.mission_filter,
            waiting_only,
            self.mission_sort,
            &project_order,
            &project_names,
        )
    }

    /// Session ids currently visible in Mission Control / Waiting Inbox, in rendered board order.
    pub(crate) fn visible_mission_session_ids(&self) -> Vec<String> {
        self.mission_board()
            .into_iter()
            .flat_map(|section| section.into_sessions())
            .map(|s| s.id)
            .collect()
    }

    /// Explicit session selection (Sidebar click, Quick Switcher, `⌘1..9`, Attention Queue):
    /// shows the saved ANSI snapshot immediately (no black screen) AND auto-resumes if dormant,
    /// matching VS Code / Claude Desktop ergonomics without requiring an extra Resume click.
    pub fn select_session(
        &mut self,
        session_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Hybrid acknowledgement rule: auto-dismiss finished/heuristic notices on open,
        // while keeping Approval prompts and non-completed Team runs sticky until explicit action.
        if self.should_auto_dismiss_on_select(session_id) {
            self.dismiss_session_attention(session_id, cx);
        }
        self.select_session_inner(session_id, true, window, cx);
    }

    pub(crate) fn can_dismiss_session_attention(&self, session_id: &str) -> bool {
        self.team_runs
            .iter()
            .find(|r| r.id == session_id)
            .is_none_or(|r| r.status == team::TeamStatus::Completed)
    }

    fn is_team_owned_session(&self, session_id: &str) -> bool {
        self.team_runs
            .iter()
            .any(|r| r.id == session_id || r.members.iter().any(|m| m.task_id == session_id))
    }

    fn should_auto_dismiss_on_select(&self, session_id: &str) -> bool {
        if self.is_team_owned_session(session_id) {
            return false;
        }
        let Some(sess) = self.sessions.get(session_id) else {
            return false;
        };
        let digest = sess.digest();
        digest.attention_kind != Some(crate::models::AttentionKind::Approval)
    }

    /// True when keyboard focus is on the workspace root or its terminal view (not a text field).
    fn root_or_terminal_focused(&self, window: &Window, cx: &App) -> bool {
        match window.focused(cx) {
            Some(fh) => fh == self.root_focus || fh == self.terminal_view.read(cx).focus_handle(cx),
            None => true,
        }
    }

    /// Switch fleet/terminal view mode, dropping transient overlays and stale return targets.
    /// Moves keyboard focus to the root while a fleet view is active so card shortcuts work.
    pub(crate) fn switch_view_mode(
        &mut self,
        mode: WorkspaceViewMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.peek_session_id = None;
        self.return_view = None;
        self.view_mode = mode;
        if mode != WorkspaceViewMode::Terminal {
            self.mission_focus_id = self.visible_mission_session_ids().first().cloned();
        } else if matches!(self.modal, ActiveModal::None) {
            if let Some(sid) = self.active_session_id.clone() {
                if self.should_auto_dismiss_on_select(&sid) {
                    if let Some(sess) = self.sessions.get(&sid) {
                        if sess.info_snapshot().status == SessionStatus::Attention {
                            sess.acknowledge_attention();
                            self.notified_attention_sessions.remove(&sid);
                            cx.dismiss_system_notification(&sid).detach();
                        }
                    }
                }
            }
        }
        let fh = if mode == WorkspaceViewMode::Terminal {
            self.terminal_view.read(cx).focus_handle(cx)
        } else {
            self.root_focus.clone()
        };
        fh.focus(window, cx);
        cx.notify();
    }

    /// Keep a visible keyboard focus on the wall after filters/hidden cards change.
    pub(crate) fn ensure_mission_focus_visible(&mut self, cx: &mut Context<Self>) {
        if !matches!(
            self.view_mode,
            WorkspaceViewMode::MissionControl | WorkspaceViewMode::WaitingInbox
        ) {
            return;
        }
        let ids = self.visible_mission_session_ids();
        let still_visible = self
            .mission_focus_id
            .as_deref()
            .is_some_and(|id| ids.iter().any(|x| x == id));
        if !still_visible {
            self.mission_focus_id = ids.first().cloned();
            cx.notify();
        }
    }

    /// Toggle a session in the Broadcast multi-selection.
    pub fn toggle_mission_selection(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if self.team_runs.iter().any(|r| r.id == session_id) {
            return;
        }
        if let Some(pos) = self
            .mission_selected_ids
            .iter()
            .position(|id| id == session_id)
        {
            self.mission_selected_ids.remove(pos);
        } else if !self
            .sessions
            .get(session_id)
            .is_some_and(|s| s.info_snapshot().is_live)
        {
            let msg = self
                .t(
                    "Only live agents can be selected for Broadcast",
                    "只有运行中的 Agent 可加入广播",
                )
                .to_string();
            self.set_toast(msg, true, cx);
            return;
        } else if self.mission_selected_ids.len() < crate::core::broadcast::MAX_BROADCAST_TARGETS {
            self.mission_selected_ids.push(session_id.to_string());
        } else {
            let msg = self
                .t(
                    "Broadcast supports up to 32 targets",
                    "广播最多支持 32 个目标",
                )
                .to_string();
            self.set_toast(msg, true, cx);
        }
        cx.notify();
    }

    /// Open the Broadcast modal for the selected live sessions (or the focused/first card).
    pub fn open_broadcast_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let infos = self.all_session_infos();
        let visible_ids = self.visible_mission_session_ids();
        let live_visible_ids: Vec<String> = infos
            .iter()
            .filter(|s| {
                s.is_live
                    && !s.agent_id.starts_with("team-")
                    && visible_ids.iter().any(|v| v == &s.id)
            })
            .map(|s| s.id.clone())
            .collect();
        let had_selection = !self.mission_selected_ids.is_empty();
        self.mission_selected_ids
            .retain(|id| live_visible_ids.iter().any(|live| live == id));
        if had_selection && self.mission_selected_ids.is_empty() {
            let msg = self
                .t(
                    "Selected agents are hidden or offline — select live agents again",
                    "选中的 Agent 已隐藏或不在线，请重新选择运行中的 Agent",
                )
                .to_string();
            self.set_toast(msg, true, cx);
            return;
        }
        if !had_selection && self.mission_selected_ids.is_empty() {
            let focused_live = self
                .mission_focus_id
                .clone()
                .filter(|id| live_visible_ids.iter().any(|live| live == id));
            let fallback = focused_live.or_else(|| live_visible_ids.first().cloned());
            if let Some(id) = fallback {
                self.mission_selected_ids.push(id);
            }
        }
        if self.mission_selected_ids.is_empty() {
            let msg = self
                .t(
                    "Select one or more live agents first (x or Shift-click)",
                    "请先选择一个或多个运行中的 Agent（x 或 Shift+点击）",
                )
                .to_string();
            self.set_toast(msg, true, cx);
            return;
        }
        let targets = self.mission_selected_ids.clone();
        self.peek_session_id = None;
        self.modal = ActiveModal::Broadcast { targets };
        let placeholder = self
            .t(
                "Message to broadcast... (Enter to send)",
                "输入广播消息…（回车发送）",
            )
            .to_string();
        self.broadcast_input.update(cx, |i, cx| {
            i.clear(cx);
            i.set_placeholder(placeholder, cx);
        });
        let fh = self.broadcast_input.read(cx).focus_handle(cx);
        fh.focus(window, cx);
        cx.notify();
    }

    /// Send the Broadcast modal text to its resolved live targets and close the modal.
    pub fn submit_broadcast_modal(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ActiveModal::Broadcast { targets } = self.modal.clone() else {
            return;
        };
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let report =
            crate::core::broadcast::broadcast_resolved(&self.sessions, &targets, &trimmed, true);
        let delivered = report.delivered();
        let total = report.results.len();
        let msg = if self.config.language.is_zh() {
            if delivered == total {
                format!("广播已发送给 {delivered}/{total} 个 Agent")
            } else {
                format!(
                    "广播已发送给 {delivered}/{total} 个 Agent（{} 个跳过）",
                    total - delivered
                )
            }
        } else if delivered == total {
            format!("Broadcast delivered to {delivered}/{total} agents")
        } else {
            format!(
                "Broadcast delivered to {delivered}/{total} agents ({} skipped)",
                total - delivered
            )
        };
        self.set_toast(msg, delivered == 0, cx);
        self.mission_selected_ids.clear();
        self.modal = ActiveModal::None;
        self.root_focus.focus(window, cx);
        cx.notify();
    }

    /// Explicitly acknowledge a waiting session without sending input to the agent.
    pub fn dismiss_session_attention(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if let Some(run) = self.team_runs.iter().find(|r| r.id == session_id) {
            // Only completed Teams may be dismissed directly; active/waiting Teams require
            // answering the pending decision gate or resolving the underlying member prompt.
            if run.status == team::TeamStatus::Completed && !run.acknowledged {
                if let Some(run_mut) = self.team_runs.iter_mut().find(|r| r.id == session_id) {
                    run_mut.acknowledged = true;
                }
                let saved = self.team_runs.clone();
                team::save_runs(&saved);
                cx.notify();
            }
            return;
        }
        let was_attention = self
            .sessions
            .get(session_id)
            .is_some_and(|s| s.info_snapshot().status == SessionStatus::Attention);
        self.sessions.clear_attention(session_id);
        if was_attention {
            self.notified_attention_sessions
                .insert(session_id.to_string());
            cx.dismiss_system_notification(session_id).detach();
        }
        cx.notify();
    }

    /// Lightweight session preview for rapid keyboard cycling (`⌘[` / `⌘]`):
    /// renders the saved ANSI snapshot immediately without mass-spawning background PTYs or SSH
    /// connections; clicking inside the terminal canvas or typing resumes immediately.
    pub fn preview_session(
        &mut self,
        session_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_session_inner(session_id, false, window, cx);
    }

    fn select_session_inner(
        &mut self,
        session_id: &str,
        auto_resume: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_context_menu = None;
        self.proxy_menu_open = false;
        self.external_menu_open = false;
        if matches!(
            self.view_mode,
            WorkspaceViewMode::MissionControl | WorkspaceViewMode::WaitingInbox
        ) {
            self.return_view = Some(self.view_mode);
        }
        self.peek_session_id = None;
        self.view_mode = WorkspaceViewMode::Terminal;
        self.active_session_id = Some(session_id.to_string());
        // Composite Team task: show the Team detail stage (timeline / Board + Members), never a PTY.
        if self.team_runs.iter().any(|r| r.id == session_id) {
            self.terminal_view
                .update(cx, |tv, cx| tv.set_session(None, cx));
            let fh = self.root_focus.clone();
            fh.focus(window, cx);
            if self.right_panel_open {
                self.refresh_git_changes_now(cx);
                self.refresh_active_files_root(cx);
            }
            cx.notify();
            return;
        }
        // Explicit selection already acknowledged Attention in `select_session`; previews still
        // reach here without clearing, and mark genuinely waiting tasks as seen for notifications.
        let viewing_attention = self
            .sessions
            .get(session_id)
            .is_some_and(|s| s.info_snapshot().status == SessionStatus::Attention);
        if viewing_attention {
            self.notified_attention_sessions
                .insert(session_id.to_string());
            cx.dismiss_system_notification(session_id).detach();
        }

        let sess = self.sessions.get(session_id).or_else(|| {
            self.tasks
                .iter()
                .find(|t| t.id == session_id)
                .map(|t| self.sessions.ensure_stopped_session(t))
        });

        let should_resume = auto_resume && sess.as_ref().is_some_and(|s| !s.is_live());
        self.terminal_view
            .update(cx, |tv, cx| tv.set_session(sess, cx));
        self.sync_companion_to_active_with_spawn(auto_resume, cx);
        let fh = self.terminal_view.read(cx).focus_handle(cx);
        fh.focus(window, cx);

        if should_resume {
            self.resume_session(session_id, ResumeMode::WakeOnly, window, cx);
        }
        if self.right_panel_open {
            self.refresh_git_changes_now(cx);
            self.refresh_active_files_root(cx);
        }
        cx.notify();
    }

    pub fn open_add_ssh_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_context_menu = None;
        self.proxy_menu_open = false;
        self.external_menu_open = false;
        self.ssh_host_input.update(cx, |i, cx| i.clear(cx));
        self.ssh_path_input.update(cx, |i, cx| i.clear(cx));
        self.ssh_name_input.update(cx, |i, cx| i.clear(cx));
        self.ssh_identity_input.update(cx, |i, cx| i.clear(cx));
        self.ssh_password_input.update(cx, |i, cx| i.clear(cx));
        self.modal = ActiveModal::AddSshProject {
            editing_project_id: None,
            use_tmux: true,
            forward_proxy: true,
            has_saved_password: false,
        };
        let fh = self.ssh_host_input.read(cx).focus_handle(cx);
        fh.focus(window, cx);
        cx.notify();

        // Discover `~/.ssh/config` host aliases asynchronously (read-only, zero key/credential reads)
        cx.spawn(async move |weak, cx| {
            let hosts = cx
                .background_executor()
                .spawn(async move { remote_ssh::parse_ssh_config_hosts() })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.ssh_config_hosts = hosts;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_edit_ssh_modal(
        &mut self,
        project_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_context_menu = None;
        self.proxy_menu_open = false;
        self.external_menu_open = false;
        let Some(proj) = self
            .config
            .projects
            .iter()
            .find(|p| p.id == project_id)
            .cloned()
        else {
            return;
        };
        let WorkspaceTarget::Ssh {
            host,
            port,
            remote_path,
            identity_file,
            use_keychain_password,
            use_tmux,
            forward_proxy,
        } = proj.target
        else {
            return;
        };

        let host_display = if let Some(p) = port {
            format!("{host}:{p}")
        } else {
            host
        };
        self.ssh_host_input
            .update(cx, |i, cx| i.set_text(host_display, cx));
        self.ssh_path_input
            .update(cx, |i, cx| i.set_text(remote_path, cx));
        self.ssh_name_input
            .update(cx, |i, cx| i.set_text(proj.name, cx));
        self.ssh_identity_input.update(cx, |i, cx| {
            i.set_text(identity_file.unwrap_or_default(), cx)
        });
        self.ssh_password_input.update(cx, |i, cx| i.clear(cx));

        self.modal = ActiveModal::AddSshProject {
            editing_project_id: Some(proj.id),
            use_tmux,
            forward_proxy,
            has_saved_password: use_keychain_password,
        };
        // Focus the top NAME input with text selected so renaming a RemoteHost works on the very first keystroke.
        self.ssh_name_input.update(cx, |i, cx| i.select_all(cx));
        let fh = self.ssh_name_input.read(cx).focus_handle(cx);
        fh.focus(window, cx);
        cx.notify();
    }

    pub fn pick_ssh_identity_file(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select SSH Private Key / Certificate (.pem, id_ed25519)".into()),
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.into_iter().next() {
                    let path_str = path.to_string_lossy().to_string();
                    let _ = weak.update(cx, |this, cx| {
                        this.ssh_identity_input
                            .update(cx, |i, cx| i.set_text(path_str, cx));
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub fn clear_saved_ssh_password(&mut self, cx: &mut Context<Self>) {
        let (editing_id, use_tmux, forward_proxy) = match self.modal.clone() {
            ActiveModal::AddSshProject {
                editing_project_id,
                use_tmux,
                forward_proxy,
                ..
            } => (editing_project_id, use_tmux, forward_proxy),
            _ => return,
        };
        if let Some(ref pid) = editing_id {
            if let Some(proj) = self.config.projects.iter_mut().find(|p| &p.id == pid) {
                if let Some(account) = proj.target.keychain_account() {
                    let _ = platform::delete_secret(&account);
                }
                if let WorkspaceTarget::Ssh {
                    ref mut use_keychain_password,
                    ..
                } = proj.target
                {
                    *use_keychain_password = false;
                }
            }
            for t in &mut self.tasks {
                if t.project_id == *pid {
                    if let WorkspaceTarget::Ssh {
                        ref mut use_keychain_password,
                        ..
                    } = t.target
                    {
                        *use_keychain_password = false;
                    }
                    let _ = task_store::upsert_task(t.clone());
                }
            }
            self.save_config_now(cx);
        }
        self.ssh_password_input.update(cx, |i, cx| i.clear(cx));
        self.modal = ActiveModal::AddSshProject {
            editing_project_id: editing_id,
            use_tmux,
            forward_proxy,
            has_saved_password: false,
        };
        let msg = if self.config.language.is_zh() {
            format!("已从 {} 中移除密码", platform::keychain_display_name())
        } else {
            format!(
                "Removed password from {}",
                platform::keychain_display_name()
            )
        };
        self.set_toast(msg, false, cx);
        cx.notify();
    }

    pub fn submit_add_ssh_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (editing_project_id, use_tmux, forward_proxy, had_saved_pw) = match self.modal.clone() {
            ActiveModal::AddSshProject {
                editing_project_id,
                use_tmux,
                forward_proxy,
                has_saved_password,
            } => (
                editing_project_id,
                use_tmux,
                forward_proxy,
                has_saved_password,
            ),
            _ => (None, true, true, false),
        };
        let raw_host = self.ssh_host_input.read(cx).text().to_string();
        let raw_path = self.ssh_path_input.read(cx).text().to_string();
        let raw_name = self.ssh_name_input.read(cx).text().trim().to_string();
        let raw_identity = self.ssh_identity_input.read(cx).text().trim().to_string();
        let raw_password = self.ssh_password_input.read(cx).text().to_string();

        let parsed = match remote_ssh::parse_ssh_target_input(&raw_host, &raw_path) {
            Ok(p) => p,
            Err(e) => {
                self.set_toast(e, true, cx);
                return;
            }
        };

        let identity_file = if raw_identity.is_empty() {
            None
        } else {
            Some(raw_identity)
        };

        let mut use_keychain_password = had_saved_pw;
        let provisional_target = WorkspaceTarget::Ssh {
            host: parsed.host.clone(),
            port: parsed.port,
            remote_path: parsed.remote_path.clone(),
            identity_file: identity_file.clone(),
            use_keychain_password: true,
            use_tmux,
            forward_proxy,
        };

        if !raw_password.is_empty() {
            if let Some(account) = provisional_target.keychain_account() {
                if let Err(e) = platform::store_secret(&account, &raw_password) {
                    self.set_toast(e, true, cx);
                    return;
                }
                use_keychain_password = true;
            }
            // Immediately scrub password from UI input state once persisted to OS Keychain
            self.ssh_password_input.update(cx, |i, cx| i.clear(cx));
        }

        let target = WorkspaceTarget::Ssh {
            host: parsed.host.clone(),
            port: parsed.port,
            remote_path: parsed.remote_path.clone(),
            identity_file,
            use_keychain_password,
            use_tmux,
            forward_proxy,
        };

        let default_name = {
            let leaf = parsed
                .remote_path
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("")
                .trim();
            if leaf.is_empty() || leaf == "~" {
                parsed.host.clone()
            } else {
                leaf.to_string()
            }
        };
        let name = if raw_name.is_empty() {
            default_name
        } else {
            raw_name.clone()
        };

        if let Some(edit_id) = editing_project_id {
            if let Some(proj) = self.config.projects.iter_mut().find(|p| p.id == edit_id) {
                proj.name = name;
                proj.path = parsed.remote_path.clone();
                proj.target = target.clone();
            }
            for t in &mut self.tasks {
                if t.project_id == edit_id {
                    t.target = target.clone();
                    t.cwd = parsed.remote_path.clone();
                    let _ = task_store::upsert_task(t.clone());
                }
            }
            self.remote_agent_probes.remove(&edit_id);
            self.save_config_now(cx);
            self.close_modal(window, cx);
            let msg = self
                .t("SSH connection updated", "SSH 连接已更新")
                .to_string();
            self.set_toast(msg, false, cx);
            return;
        }

        if let Some(existing) = self
            .config
            .projects
            .iter_mut()
            .find(|p| p.target.same_endpoint(&target))
        {
            if !raw_name.is_empty() {
                existing.name = raw_name;
            }
            existing.target = target;
            let pid = existing.id.clone();
            self.remote_agent_probes.remove(&pid);
            self.save_config_now(cx);
            self.open_new_task_modal(&pid, cx);
            return;
        }

        let id = uuid::Uuid::new_v4().to_string();
        let now = now_secs();
        let project = Project {
            id: id.clone(),
            name,
            path: parsed.remote_path.clone(),
            target,
            default_agent_id: None,
            proxy_override: None,
            created_at: now,
            collapsed: false,
            pinned: false,
            group_id: None,
        };
        self.project_branches.insert(id.clone(), None);
        self.config.projects.push(project);
        self.save_config_now(cx);
        self.open_new_task_modal(&id, cx);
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
            target: WorkspaceTarget::Local,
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

    pub fn request_remove_project(&mut self, project_id: &str, cx: &mut Context<Self>) {
        self.open_context_menu = None;
        let Some(proj) = self.config.projects.iter().find(|p| p.id == project_id) else {
            return;
        };
        let session_count = self
            .tasks
            .iter()
            .filter(|t| t.project_id == project_id)
            .count();
        self.modal = ActiveModal::ConfirmRemoveProject {
            project_id: proj.id.clone(),
            name: proj.name.clone(),
            session_count,
            is_ssh: proj.target.is_ssh(),
        };
        cx.notify();
    }

    pub fn remove_project(&mut self, project_id: &str, cx: &mut Context<Self>) {
        self.open_context_menu = None;
        self.modal = ActiveModal::None;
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
        let removed_keychain_account = self
            .config
            .projects
            .iter()
            .find(|p| p.id == project_id)
            .and_then(|p| match &p.target {
                WorkspaceTarget::Ssh {
                    use_keychain_password: true,
                    ..
                } => p.target.keychain_account(),
                _ => None,
            });
        let _ = task_store::remove_tasks_for_project(project_id);
        self.tasks.retain(|t| t.project_id != project_id);
        self.config.projects.retain(|p| p.id != project_id);
        if let Some(account) = removed_keychain_account {
            let used_by_remote_vps = self.config.remote_control.custom_ssh_use_keychain
                && self
                    .config
                    .remote_control
                    .custom_ssh_host
                    .as_deref()
                    .and_then(|raw| crate::remote_ssh::parse_ssh_target_input(raw, "").ok())
                    .map(|p| format!("ssh:{}:{}", p.host, p.port.unwrap_or(22)))
                    .as_deref()
                    == Some(account.as_str());
            let still_used = used_by_remote_vps
                || self
                    .config
                    .projects
                    .iter()
                    .any(|p| p.target.keychain_account().as_deref() == Some(account.as_str()));
            if !still_used {
                let _ = platform::delete_secret(&account);
            }
        }
        self.project_branches.remove(project_id);
        self.remote_agent_probes.remove(project_id);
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

    pub(crate) fn reset_team_draft_inputs(&mut self, cx: &mut Context<Self>) {
        let available = self.team_available_agent_ids();
        let wf = self.config.workflow_defaults.clone();
        let wf_manual = wf.manual && wf.stages.len() == team::STAGE_COUNT;
        self.workflow_auto_route = !wf_manual;
        self.workflow_stage_agents = if wf_manual {
            wf.stages
                .iter()
                .map(|stage| stage.agent_id.clone())
                .collect()
        } else {
            team::default_stage_agents(&available)
        };

        let sw = self.config.swarm_defaults.clone();
        self.swarm_mode = sw.mode;
        self.swarm_lead_agent = sw.coordinator_agent.clone();
        self.swarm_role_agents = vec![String::new(); team::SWARM_ROLES.len()];
        for (idx, role) in team::SWARM_ROLES.iter().enumerate() {
            if let Some(cfg) = team::swarm_role_config(&sw.role_configs, *role) {
                self.swarm_role_agents[idx] = cfg.agent_id.clone();
            }
        }

        self.workflow_picker_stage = None;
        self.workflow_model_picker = None;
        self.swarm_role_picker = None;
        self.swarm_role_model_picker = None;
        self.swarm_agent_picker = false;
        self.swarm_model_picker = false;

        for (i, input) in self.workflow_model_inputs.iter().enumerate() {
            let model = if wf_manual {
                wf.stages
                    .get(i)
                    .map(|stage| stage.model.clone())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            input.update(cx, |inp, cx| {
                if model.is_empty() {
                    inp.clear(cx);
                } else {
                    inp.set_text(model, cx);
                }
            });
        }
        for (idx, input) in self.swarm_role_models.iter().enumerate() {
            let role = team::SWARM_ROLES[idx];
            let model = team::swarm_role_config(&sw.role_configs, role)
                .map(|cfg| cfg.model.clone())
                .unwrap_or_default();
            input.update(cx, |inp, cx| {
                if model.is_empty() {
                    inp.clear(cx);
                } else {
                    inp.set_text(model, cx);
                }
            });
        }
        let coord_model = sw.coordinator_model.clone();
        self.swarm_model_input.update(cx, |inp, cx| {
            if coord_model.is_empty() {
                inp.clear(cx);
            } else {
                inp.set_text(coord_model, cx);
            }
        });
    }

    pub(crate) fn select_new_task_team_kind(
        &mut self,
        kind: crate::team::TeamKind,
        cx: &mut Context<Self>,
    ) {
        self.new_task_team_kind = Some(kind);
        self.workflow_picker_stage = None;
        self.workflow_model_picker = None;
        self.swarm_role_picker = None;
        self.swarm_role_model_picker = None;
        self.swarm_agent_picker = false;
        self.swarm_model_picker = false;
        cx.notify();
    }

    pub fn open_new_task_modal(&mut self, project_id: &str, cx: &mut Context<Self>) {
        self.open_context_menu = None;
        self.proxy_menu_open = false;
        self.external_menu_open = false;
        self.new_task_title_input.update(cx, |i, cx| i.clear(cx));
        self.new_task_team_kind = None;
        self.reset_team_draft_inputs(cx);
        let proj_opt = self
            .config
            .projects
            .iter()
            .find(|p| p.id == project_id)
            .cloned();
        let mut folder_history = HashMap::new();
        if let Some(ref proj) = proj_opt {
            if !proj.target.is_ssh() {
                for agent in &self.config.agents {
                    let st = probe_agent_folder_history(&agent.id, &proj.path);
                    if st != FolderHistoryState::Unknown {
                        folder_history.insert(agent.id.clone(), st);
                    }
                }
            }
        }
        let is_git_repo = proj_opt.as_ref().is_some_and(|p| {
            !p.target.is_ssh() && git_worktree::is_git_repo(std::path::Path::new(&p.path))
        });
        let use_worktree = is_git_repo && self.config.default_git_worktree;
        // Unified rule for ALL directories (new or existing):
        // if this directory has a prior session for the chosen agent, continue it; otherwise start fresh.
        self.modal = ActiveModal::NewTask {
            project_id: project_id.to_string(),
            launch_mode: LaunchMode::ContinueLast,
            folder_history,
            is_git_repo,
            use_worktree,
        };
        if let Some(proj) = proj_opt {
            if proj.target.is_ssh() {
                self.probe_remote_agents_for_project(&proj.id, false, cx);
            }
        }
        cx.notify();
    }

    pub fn probe_remote_agents_for_project(
        &mut self,
        project_id: &str,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        if !force
            && matches!(
                self.remote_agent_probes.get(project_id),
                Some(RemoteAgentProbeState::Probing | RemoteAgentProbeState::Detected(_))
            )
        {
            return;
        }
        let Some(target) = self
            .config
            .projects
            .iter()
            .find(|p| p.id == project_id && p.target.is_ssh())
            .map(|p| p.target.clone())
        else {
            return;
        };
        let pid = project_id.to_string();
        let agents = self.config.agents.clone();
        self.remote_agent_probes
            .insert(pid.clone(), RemoteAgentProbeState::Probing);
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { remote_ssh::probe_remote_agents(&target, &agents) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                match res {
                    Ok(detected) => {
                        this.remote_agent_probes
                            .insert(pid, RemoteAgentProbeState::Detected(detected));
                    }
                    Err(_) => {
                        this.remote_agent_probes
                            .insert(pid, RemoteAgentProbeState::Unavailable);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn submit_new_task_default_agent(
        &mut self,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.new_task_team_kind.is_some() {
            self.submit_team_modal(window, cx);
            return;
        }
        let (project_id, launch_mode, use_worktree) = match self.modal.clone() {
            ActiveModal::NewTask {
                project_id,
                launch_mode,
                use_worktree,
                ..
            } => (project_id, launch_mode, use_worktree),
            _ => return,
        };
        let is_ssh = self
            .config
            .projects
            .iter()
            .find(|p| p.id == project_id)
            .is_some_and(|p| p.target.is_ssh());
        let detected_list: Option<&[DetectedAgent]> = if is_ssh {
            match self.remote_agent_probes.get(&project_id) {
                Some(RemoteAgentProbeState::Detected(list)) => Some(list.as_slice()),
                _ => None,
            }
        } else {
            Some(self.env.detected_agents.as_slice())
        };
        let default_agent_id = self
            .config
            .agents
            .iter()
            .find(|a| {
                !a.hidden
                    && a.id != "shell"
                    && detected_list
                        .is_none_or(|list| list.iter().any(|d| d.id == a.id && d.available))
            })
            .map(|a| a.id.clone())
            .unwrap_or_else(|| "shell".to_string());
        self.create_task_session(
            &project_id,
            &default_agent_id,
            launch_mode,
            Some(title),
            None,
            use_worktree,
            Vec::new(),
            true,
            window,
            cx,
        );
    }

    /// Inject a prompt into a freshly spawned agent once its TUI has painted and settled
    /// (avoids `initial_command`, which intentionally skips agent launch and hook wiring).
    pub fn schedule_prompt_injection(
        &mut self,
        session_id: String,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        if prompt.trim().is_empty() {
            return;
        }
        let sessions = Arc::clone(&self.sessions);
        cx.spawn(async move |weak, cx| {
            let start = crate::core::session_manager::now_epoch_ms();
            let mut dispatcher = crate::core::launch::PromptDispatcher::new(
                start,
                crate::core::launch::PROMPT_TIMEOUT_MS,
            );
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let Some(sess) = sessions.get(&session_id) else {
                    log::warn!("Prompt injection abandoned: session {session_id} gone");
                    return;
                };
                let info = sess.info_snapshot();
                let digest = sess.digest();
                let now = crate::core::session_manager::now_epoch_ms();
                match dispatcher.on_observe(&info, &digest, now) {
                    crate::core::launch::PromptGate::Wait => continue,
                    crate::core::launch::PromptGate::Send => {
                        let payload = format!("{prompt}\r");
                        if let Err(e) = sess.write_input(
                            payload.as_bytes(),
                            crate::core::session_manager::InputOrigin::Automation,
                        ) {
                            log::warn!("Prompt injection failed for {session_id}: {e}");
                        }
                        let _ = weak.update(cx, |_, cx| cx.notify());
                        return;
                    }
                    crate::core::launch::PromptGate::Timeout => {
                        // Fallback: if the CLI is live but keeps animating (so it never looks
                        // "quiet"), still deliver once instead of dropping the user's prompt.
                        let info = sess.info_snapshot();
                        if sess.is_live() && info.status != crate::models::SessionStatus::Starting {
                            let payload = format!("{prompt}\r");
                            if let Err(e) = sess.write_input(
                                payload.as_bytes(),
                                crate::core::session_manager::InputOrigin::Automation,
                            ) {
                                log::warn!(
                                    "Prompt injection fallback failed for {session_id}: {e}"
                                );
                            }
                            let _ = weak.update(cx, |_, cx| cx.notify());
                        } else {
                            log::warn!("Prompt injection timed out for session {session_id}");
                        }
                        return;
                    }
                    crate::core::launch::PromptGate::AlreadySent => return,
                }
            }
        })
        .detach();
    }

    /// Sends a follow-up prompt to an already-live session without the paste-swallowed-Enter bug:
    /// paste the body, let the TUI's bracketed-paste handling settle, then send Enter separately
    /// and retry until the session actually enters Running (or a fresh Attention). Deliveries to
    /// the same session are serialized, and retries are withheld while an approval/question dialog
    /// owns the input area so Enter can never answer the dialog instead of submitting our prompt.
    pub(crate) fn schedule_followup_prompt(
        &mut self,
        session_id: String,
        text: String,
        team_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let clean = text.trim().replace(['\r', '\n'], " ");
        if clean.is_empty() {
            return;
        }
        let sessions = Arc::clone(&self.sessions);
        let lane = self
            .followup_lanes
            .entry(session_id.clone())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone();
        let prefix: String = clean.chars().take(24).collect();
        cx.spawn(async move |weak, cx| {
            let _lane_guard = lane.lock().await;
            let Some(sess) = sessions.get(&session_id) else {
                return;
            };
            if !sess.is_live() {
                let _ = weak.update(cx, |this, cx| {
                    if let Some(tid) = team_id.as_deref() {
                        if let Some(run) = this.team_runs.iter_mut().find(|r| r.id == tid) {
                            if run.status.is_active() {
                                run.status = crate::team::TeamStatus::Waiting;
                                run.awaiting_confirmation = false;
                            }
                            run.notice = Some("Session is not running — Retry to continue".to_string());
                            team::save_runs(&this.team_runs);
                        }
                    }
                    let msg = this
                        .t(
                            "Session is not running — prompt not sent",
                            "会话未运行：提示未发送",
                        )
                        .to_string();
                    this.set_toast(msg, true, cx);
                    cx.notify();
                });
                return;
            }
            let info = sess.info_snapshot();
            let digest = sess.digest();
            let prior_status = info.status.clone();
            let prior_since = digest.status_since_ms;
            let outcome = if let Some(blocker) = crate::core::launch::prompt_blocker(
                &info.status,
                digest.attention_kind,
                &sess.tail_plain_text(40),
            ) {
                crate::core::launch::FollowUpDeliveryOutcome::blocker(blocker)
            } else if sess
                .write_input(
                    clean.as_bytes(),
                    crate::session_manager::InputOrigin::Automation,
                )
                .is_err()
            {
                log::warn!("Follow-up prompt write failed for {session_id}");
                crate::core::launch::FollowUpDeliveryOutcome::Unconfirmed
            } else {
                // Let the TUI finish bracketed-paste handling before submitting with Enter.
                cx.background_executor()
                    .timer(Duration::from_millis(550))
                    .await;
                let mut result = crate::core::launch::FollowUpDeliveryOutcome::Unconfirmed;
                for attempt in 0..10 {
                    if attempt > 0 {
                        cx.background_executor()
                            .timer(Duration::from_millis(450))
                            .await;
                    }
                    let Some(sess) = sessions.get(&session_id) else {
                        result = crate::core::launch::FollowUpDeliveryOutcome::NotLive;
                        break;
                    };
                    if !sess.is_live() {
                        result = crate::core::launch::FollowUpDeliveryOutcome::NotLive;
                        break;
                    }
                    let info_before = sess.info_snapshot();
                    let digest_before = sess.digest();
                    if matches!(
                        info_before.status,
                        SessionStatus::Stopped | SessionStatus::Exited
                    ) {
                        break;
                    }
                    let tail_before = sess.tail_plain_text(40);
                    if let Some(blocker) = crate::core::launch::prompt_blocker(
                        &info_before.status,
                        digest_before.attention_kind,
                        &tail_before,
                    ) {
                        result = crate::core::launch::FollowUpDeliveryOutcome::blocker(blocker);
                        break;
                    }
                    // Retry only while our own draft is still in the composer. If it vanished
                    // without turn evidence, report unconfirmed instead of blind-Entering into
                    // whatever screen the agent moved on to (Orca/Herder both make this split).
                    if attempt > 0 && !tail_before.contains(&prefix) {
                        break;
                    }
                    if sess
                        .write_input(b"\r", crate::session_manager::InputOrigin::Automation)
                        .is_err()
                    {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(450))
                        .await;
                    let Some(sess) = sessions.get(&session_id) else {
                        result = crate::core::launch::FollowUpDeliveryOutcome::NotLive;
                        break;
                    };
                    let info = sess.info_snapshot();
                    let digest = sess.digest();
                    if crate::core::launch::follow_up_submission_confirmed(
                        &prior_status,
                        prior_since,
                        &info.status,
                        digest.status_since_ms,
                    ) {
                        result = crate::core::launch::FollowUpDeliveryOutcome::Submitted;
                        break;
                    }
                    if matches!(info.status, SessionStatus::Stopped | SessionStatus::Exited) {
                        break;
                    }
                    let tail_after = sess.tail_plain_text(40);
                    if let Some(blocker) = crate::core::launch::prompt_blocker(
                        &info.status,
                        digest.attention_kind,
                        &tail_after,
                    ) {
                        result = crate::core::launch::FollowUpDeliveryOutcome::blocker(blocker);
                        break;
                    }
                    if !tail_after.contains(&prefix) {
                        break;
                    }
                }
                result
            };
            let delivered_at = crate::session_manager::now_epoch_ms();
            let _ = weak.update(cx, |this, cx| {
                if let Some(tid) = team_id.as_deref() {
                    if let Some(run) = this.team_runs.iter_mut().find(|r| r.id == tid) {
                        match outcome {
                            crate::core::launch::FollowUpDeliveryOutcome::Submitted => {
                                if let Some(member) = run.member_by_task_mut(&session_id) {
                                    member.prompted = true;
                                    member.prompted_at_ms = delivered_at;
                                    member.started_after_prompt = false;
                                    member.approval_pending = false;
                                }
                            }
                            crate::core::launch::FollowUpDeliveryOutcome::BlockedApproval
                            | crate::core::launch::FollowUpDeliveryOutcome::BlockedDialog => {
                                if run.status.is_active() {
                                    run.status = crate::team::TeamStatus::Waiting;
                                    run.awaiting_confirmation = false;
                                }
                                let notice = if outcome
                                    == crate::core::launch::FollowUpDeliveryOutcome::BlockedApproval
                                {
                                    "Agent is waiting for approval — open the terminal to respond"
                                } else {
                                    "Agent has an open dialog — open the terminal to respond"
                                };
                                run.notice = Some(notice.to_string());
                                run.record_board(
                                    "Breso",
                                    "system",
                                    format!("Follow-up not sent: {notice}"),
                                    Some(session_id.clone()),
                                    delivered_at / 1000,
                                );
                            }
                            crate::core::launch::FollowUpDeliveryOutcome::NotLive => {
                                if run.status.is_active() {
                                    run.status = crate::team::TeamStatus::Waiting;
                                    run.awaiting_confirmation = false;
                                }
                                run.notice =
                                    Some("Session is not running — Retry to continue".to_string());
                            }
                            crate::core::launch::FollowUpDeliveryOutcome::Unconfirmed => {
                                if run.status.is_active() {
                                    run.status = crate::team::TeamStatus::Waiting;
                                    run.awaiting_confirmation = false;
                                }
                                run.notice = Some(
                                    "Could not confirm prompt delivery — open the terminal and press Enter"
                                        .to_string(),
                                );
                            }
                        }
                    }
                    team::save_runs(&this.team_runs);
                }
                if outcome != crate::core::launch::FollowUpDeliveryOutcome::Submitted {
                    let msg = match outcome {
                        crate::core::launch::FollowUpDeliveryOutcome::BlockedApproval => this.t(
                            "Agent is waiting for approval — open the terminal to respond; prompt not sent",
                            "Agent 正在等待授权：请打开终端处理，提示未发送",
                        ),
                        crate::core::launch::FollowUpDeliveryOutcome::BlockedDialog => this.t(
                            "Agent has an open dialog — open the terminal to respond; prompt not sent",
                            "Agent 当前有弹窗：请打开终端处理，提示未发送",
                        ),
                        crate::core::launch::FollowUpDeliveryOutcome::NotLive => this
                            .t(
                                "Session is not running — prompt not sent",
                                "会话未运行：提示未发送",
                            ),
                        _ => this.t(
                            "Prompt was not submitted — open the terminal and press Enter",
                            "提示未能确认提交：请打开终端并按 Enter",
                        ),
                    }
                    .to_string();
                    this.set_toast(msg, true, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_task_session(
        &mut self,
        project_id: &str,
        agent_id: &str,
        launch_mode: LaunchMode,
        custom_title_raw: Option<String>,
        initial_command: Option<String>,
        use_worktree: bool,
        extra_args: Vec<String>,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        self.create_task_session_inner(
            project_id,
            agent_id,
            launch_mode,
            custom_title_raw,
            initial_command,
            use_worktree,
            None,
            extra_args,
            activate,
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn create_task_session_inner(
        &mut self,
        project_id: &str,
        agent_id: &str,
        launch_mode: LaunchMode,
        custom_title_raw: Option<String>,
        initial_command: Option<String>,
        use_worktree: bool,
        override_cwd: Option<String>,
        extra_args: Vec<String>,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let project = self
            .config
            .projects
            .iter()
            .find(|p| p.id == project_id)
            .cloned()?;
        let mut agent = self
            .config
            .agents
            .iter()
            .find(|a| a.id == agent_id)
            .cloned()?;
        if !extra_args.is_empty() {
            agent.args.extend(extra_args);
        }

        let trimmed_title = custom_title_raw
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let (title, custom_title) = match trimmed_title {
            Some(t) => (t, true),
            None => (agent.name.clone(), false),
        };

        let (effective_cwd, worktree_path, worktree_branch, pinned_cwd) = if let Some(dir) =
            override_cwd.filter(|d| !project.target.is_ssh() && std::path::Path::new(d).is_dir())
        {
            (dir.clone(), None, None, Some(dir))
        } else if use_worktree && !project.target.is_ssh() {
            match git_worktree::create_task_worktree(&project.path, &title) {
                Ok(wt) => (
                    wt.worktree_path.clone(),
                    Some(wt.worktree_path),
                    Some(wt.branch),
                    None,
                ),
                Err(e) => {
                    self.set_toast(e, true, cx);
                    return None;
                }
            }
        } else {
            (project.path.clone(), None, None, None)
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
                return None;
            }
        };

        let has_sibling_live_agy = agent.id == "agy"
            && self.sessions.list_infos().values().any(|other| {
                other.project_id == project.id
                    && other.cwd == effective_cwd
                    && other.agent_id == "agy"
                    && other.is_live
            });

        let override_args = match launch_mode {
            LaunchMode::Fresh => None,
            LaunchMode::ContinueLast => {
                if worktree_path.is_some() {
                    None
                } else if !project.target.is_ssh() {
                    // Unified strict folder-scoped rule across ALL built-in agents:
                    // - Resolve an exact verified session ID for this exact folder whenever supported
                    //   (`agy --conversation <id>`, `codex resume <id>`, `opencode --session <id>`,
                    //   `cursor --resume <id>`, `qwen --resume <id>`, `cline --id <id>`)
                    //   so NO CLI can ever cross-resume another directory's conversation.
                    // - If verified Fresh (or sibling live `agy` tab already occupies this folder): launch fresh.
                    match resolve_agent_folder_resume(&agent.id, &effective_cwd, &agent.resume_args)
                    {
                        FolderResumePlan::Fresh => None,
                        FolderResumePlan::ResumeExact(exact_args) => {
                            if agent.id == "agy" && has_sibling_live_agy {
                                None
                            } else {
                                Some(exact_args)
                            }
                        }
                        FolderResumePlan::FallbackToPreset => {
                            if agent.resume_args.is_empty() {
                                None
                            } else {
                                Some(agent.resume_args.clone())
                            }
                        }
                    }
                } else if agent.resume_args.is_empty() {
                    None
                } else {
                    // Remote SSH projects delegate resume checking to the remote host + 25s fallback wrapper
                    Some(agent.resume_args.clone())
                }
            }
        };

        let (cols, rows) = self.terminal_view.read(cx).grid_dims();
        let hook_endpoint = self.hook_server.as_ref().map(|h| (h.port, h.token.clone()));

        let req = SpawnSessionRequest {
            session_id: session_id.clone(),
            project_id: project.id.clone(),
            cwd: effective_cwd,
            target: project.target.clone(),
            worktree_path: worktree_path.clone(),
            worktree_branch: worktree_branch.clone(),
            pinned_cwd,
            shell: self.effective_shell(),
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
            recreate_tmux: false,
        };

        let proxy_allocated = prepared_proxy.local_port.is_some();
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

                if activate {
                    self.active_session_id = Some(session_id.clone());
                    self.view_mode = WorkspaceViewMode::Terminal;
                    self.return_view = None;
                    self.peek_session_id = None;
                    self.modal = ActiveModal::None;
                    self.terminal_view
                        .update(cx, |tv, cx| tv.set_session(Some(sess), cx));
                    self.sync_companion_to_active(cx);
                    let fh = self.terminal_view.read(cx).focus_handle(cx);
                    fh.focus(window, cx);
                    if let Some(ref br) = worktree_branch {
                        let msg = if self.config.language.is_zh() {
                            format!("已创建隔离 Worktree：{br}")
                        } else {
                            format!("Isolated worktree created: {br}")
                        };
                        self.set_toast(msg, false, cx);
                    }
                    if self.right_panel_open {
                        self.refresh_git_changes_now(cx);
                        self.refresh_active_files_root(cx);
                    }
                }
                cx.notify();
                Some(session_id)
            }
            Err(e) => {
                if proxy_allocated {
                    let pm = Arc::clone(&self.proxy_manager);
                    let sid_drop = session_id;
                    self.runtime
                        .spawn(async move { pm.remove_session(&sid_drop).await });
                }
                self.set_toast(format!("Failed starting session: {e}"), true, cx);
                None
            }
        }
    }

    pub fn resume_session(
        &mut self,
        session_id: &str,
        mode: ResumeMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_context_menu = None;
        let is_live = self.sessions.get(session_id).is_some_and(|s| s.is_live());
        let Some(preserve_history) = resume_action_plan(mode, is_live) else {
            return;
        };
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

        let target = if info.target.is_ssh() {
            info.target.clone()
        } else {
            self.config
                .projects
                .iter()
                .find(|p| p.id == info.project_id)
                .map(|p| p.target.clone())
                .unwrap_or(WorkspaceTarget::Local)
        };

        let project_path_opt = self
            .config
            .projects
            .iter()
            .find(|p| p.id == info.project_id)
            .map(|p| p.path.clone());

        // Anchor waking Agent tasks to their owning worktree/pinned/project folder so a prior shell `cd`
        // (persisted via OSC 7) can never cause a task under Project A to wake up inside Project B.
        let target_cwd = if target.is_ssh() {
            info.cwd.clone()
        } else if let Some(ref wt) = info.worktree_path {
            if std::path::Path::new(wt).is_dir() {
                wt.clone()
            } else {
                project_path_opt.unwrap_or_else(|| info.cwd.clone())
            }
        } else if let Some(ref pinned) = info.pinned_cwd {
            if std::path::Path::new(pinned).is_dir() {
                pinned.clone()
            } else {
                project_path_opt.unwrap_or_else(|| info.cwd.clone())
            }
        } else if agent.id != "shell" {
            if let Some(ref proj_path) = project_path_opt {
                if std::path::Path::new(proj_path).is_dir() {
                    proj_path.clone()
                } else if std::path::Path::new(&info.cwd).is_dir() {
                    info.cwd.clone()
                } else {
                    proj_path.clone()
                }
            } else {
                info.cwd.clone()
            }
        } else if std::path::Path::new(&info.cwd).is_dir() {
            info.cwd.clone()
        } else {
            project_path_opt.unwrap_or_else(|| info.cwd.clone())
        };

        // Unified strict folder-scoped resume across ALL agents on wake:
        // resolve exact verified session IDs (`agy --conversation <id>`, `codex resume <id>`,
        // `opencode --session <id>`) so NO CLI can ever cross-resume another folder's session.
        // Guard against hijacking ANY sibling task (live or stopped, across projects, immune to
        // OSC 7 cwd drift and path aliases) that owns the same canonical physical directory.
        let ssh_root_key = |t: &WorkspaceTarget, fallback: &str| -> String {
            match t {
                WorkspaceTarget::Ssh {
                    host, remote_path, ..
                } => format!("{}:{}", host.trim(), remote_path.trim_end_matches('/')),
                WorkspaceTarget::Local => fallback.trim_end_matches('/').to_string(),
            }
        };
        let target_dir_key = if target.is_ssh() {
            ssh_root_key(&target, &target_cwd)
        } else {
            canonical_folder_key(&target_cwd)
        };
        let sibling_root_key = |other: &SessionInfo| -> String {
            if other.target.is_ssh() {
                return ssh_root_key(&other.target, &other.cwd);
            }
            let owning = other
                .worktree_path
                .as_deref()
                .filter(|p| std::path::Path::new(p).is_dir())
                .or_else(|| {
                    other
                        .pinned_cwd
                        .as_deref()
                        .filter(|p| std::path::Path::new(p).is_dir())
                })
                .or_else(|| {
                    self.config
                        .projects
                        .iter()
                        .find(|p| p.id == other.project_id)
                        .map(|p| p.path.as_str())
                        .filter(|p| std::path::Path::new(p).is_dir())
                })
                .unwrap_or(other.cwd.as_str());
            canonical_folder_key(owning)
        };
        let sibling_collision = agent.id != "shell"
            && (self.sessions.list_infos().values().any(|other| {
                other.id != session_id
                    && other.agent_id == agent.id
                    && other.target.is_ssh() == target.is_ssh()
                    && sibling_root_key(other) == target_dir_key
            }) || self.tasks.iter().any(|t| {
                let other = t.to_stopped_session_info();
                other.id != session_id
                    && other.agent_id == agent.id
                    && other.target.is_ssh() == target.is_ssh()
                    && sibling_root_key(&other) == target_dir_key
            }));

        let mut skipped_resume_due_to_sibling = false;
        let override_args = if !preserve_history {
            None
        } else if target.is_ssh() {
            if sibling_collision {
                skipped_resume_due_to_sibling = true;
                None
            } else if agent.resume_args.is_empty() {
                None
            } else {
                Some(agent.resume_args.clone())
            }
        } else {
            match resolve_agent_folder_resume(&agent.id, &target_cwd, &agent.resume_args) {
                FolderResumePlan::Fresh => None,
                FolderResumePlan::ResumeExact(exact_args) => {
                    if sibling_collision {
                        skipped_resume_due_to_sibling = true;
                        None
                    } else {
                        Some(exact_args)
                    }
                }
                FolderResumePlan::FallbackToPreset => {
                    if sibling_collision {
                        skipped_resume_due_to_sibling = true;
                        None
                    } else if agent.resume_args.is_empty() {
                        None
                    } else {
                        Some(agent.resume_args.clone())
                    }
                }
            }
        };

        let (cols, rows) = self.terminal_view.read(cx).grid_dims();
        let hook_endpoint = self.hook_server.as_ref().map(|h| (h.port, h.token.clone()));

        let req = SpawnSessionRequest {
            session_id: session_id.to_string(),
            project_id: info.project_id.clone(),
            cwd: target_cwd,
            target,
            worktree_path: info.worktree_path.clone(),
            worktree_branch: info.worktree_branch.clone(),
            pinned_cwd: info.pinned_cwd.clone(),
            shell: self.effective_shell(),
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
            recreate_tmux: !matches!(mode, ResumeMode::WakeOnly),
        };

        let proxy_allocated = prepared_proxy.local_port.is_some();
        match self.sessions.spawn_or_restart(req, preserve_history) {
            Ok(sess) => {
                if self.active_session_id.as_deref() == Some(session_id) {
                    self.terminal_view
                        .update(cx, |tv, cx| tv.set_session(Some(sess), cx));
                    let fh = self.terminal_view.read(cx).focus_handle(cx);
                    fh.focus(window, cx);
                }
                if skipped_resume_due_to_sibling {
                    self.set_toast(
                        self.t(
                            "Started fresh to avoid colliding with another live task of this agent in the same folder",
                            "同目录已有同类在线任务，已改为新开会话避免串历史",
                        ),
                        false,
                        cx,
                    );
                }
                cx.notify();
            }
            Err(e) => {
                if proxy_allocated {
                    let pm = Arc::clone(&self.proxy_manager);
                    let sid_drop = session_id.to_string();
                    self.runtime
                        .spawn(async move { pm.remove_session(&sid_drop).await });
                }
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
        let info_opt = self
            .sessions
            .get(session_id)
            .map(|s| s.info_snapshot())
            .or_else(|| {
                self.tasks
                    .iter()
                    .find(|t| t.id == session_id)
                    .map(|t| t.to_stopped_session_info())
            });
        if let Some(info) = info_opt {
            let is_running = info.status == SessionStatus::Running;
            let has_worktree = info
                .worktree_path
                .as_deref()
                .is_some_and(|p| std::path::Path::new(p).exists());
            if is_running || has_worktree {
                let worktree_dirty = info
                    .worktree_path
                    .as_deref()
                    .is_some_and(git_worktree::worktree_is_dirty);
                self.modal = ActiveModal::ConfirmClose {
                    session_id: session_id.to_string(),
                    title: info.title,
                    is_running,
                    worktree_path: if has_worktree {
                        info.worktree_path
                    } else {
                        None
                    },
                    worktree_branch: info.worktree_branch,
                    worktree_dirty,
                };
                cx.notify();
                return;
            }
        }
        self.force_close_session(session_id, false, window, cx);
    }

    pub fn force_close_session(
        &mut self,
        session_id: &str,
        remove_worktree: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wt_cleanup = if remove_worktree {
            self.tasks
                .iter()
                .find(|t| t.id == session_id)
                .and_then(|t| {
                    let wt = t.worktree_path.clone()?;
                    let repo = self
                        .config
                        .projects
                        .iter()
                        .find(|p| p.id == t.project_id)
                        .map(|p| p.path.clone())?;
                    Some((repo, wt))
                })
        } else {
            None
        };

        // Always terminate any companion split shell bound to this task
        self.companion_open_sessions.remove(session_id);
        if let Some(comp) = self.companion_sessions.remove(session_id) {
            comp.terminate_process_async();
        }
        self.notified_attention_sessions.remove(session_id);
        cx.dismiss_system_notification(session_id).detach();

        self.sessions.close_session(session_id);
        let pm = Arc::clone(&self.proxy_manager);
        let sid_owned = session_id.to_string();
        self.runtime
            .spawn(async move { pm.remove_session(&sid_owned).await });
        let _ = task_store::remove_task(session_id);
        self.tasks.retain(|t| t.id != session_id);

        if let Some((repo_root, wt_path)) = wt_cleanup {
            cx.spawn(async move |weak, cx| {
                let res =
                    cx.background_executor()
                        .spawn(async move {
                            git_worktree::remove_task_worktree(&repo_root, &wt_path, true)
                        })
                        .await;
                let _ = weak.update(cx, |this, cx| match res {
                    Ok(()) => {
                        let msg = this
                            .t("Worktree removed cleanly", "已清理任务隔离 Worktree")
                            .to_string();
                        this.set_toast(msg, false, cx);
                    }
                    Err(e) => {
                        this.set_toast(e, true, cx);
                    }
                });
            })
            .detach();
        }

        if self.active_session_id.as_deref() == Some(session_id) {
            self.active_session_id = self.tasks.first().map(|t| t.id.clone());
            let next = self
                .active_session_id
                .as_deref()
                .and_then(|id| self.sessions.get(id));
            self.terminal_view
                .update(cx, |tv, cx| tv.set_session(next, cx));
            self.sync_companion_to_active(cx);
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

        // InheritShell bypasses the loopback router and relies on original shell env vars,
        // so entering or leaving InheritShell requires a session restart rather than a hot swap.
        let involves_inherit_shell = matches!(new_mode, ProxyMode::InheritShell)
            || matches!(info.proxy_mode, ProxyMode::InheritShell);
        if info.router_wired && !involves_inherit_shell {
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
            let msg = self
                .t(
                    "Proxy hot-switched for running session",
                    "已为当前运行会话热切换代理",
                )
                .to_string();
            self.set_toast(msg, false, cx);
        } else {
            self.sessions
                .update_proxy_mode(&sid, new_mode.clone(), None);
            if let Some(t) = self.tasks.iter_mut().find(|t| t.id == sid) {
                t.proxy_mode = new_mode;
                let _ = task_store::upsert_task(t.clone());
            }
            let msg = self
                .t(
                    "Proxy updated — restart session to re-wire Follow Terminal env",
                    "代理已更新 — 请重启会话以重新生效",
                )
                .to_string();
            self.set_toast(msg, false, cx);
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
            target: &info.target,
            agent: &agent,
            proxy_mode: &info.proxy_mode,
            upstream_proxy_url: upstream_url.as_deref(),
            no_proxy_rules: &self.config.no_proxy_rules,
            ca_cert_path: ca_cert_path.as_deref(),
        };

        match open_in_external_terminal(&params) {
            Ok(()) => {
                let lbl = external_kind_label(&kind);
                let msg = if self.config.language.is_zh() {
                    format!("已在 {lbl} 中打开")
                } else {
                    format!("Opened in {lbl}")
                };
                self.set_toast(msg, false, cx);
            }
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
        if let Some(ref gid) = group_id {
            if let Some(g) = self.config.project_groups.iter_mut().find(|g| g.id == *gid) {
                g.collapsed = false;
            }
        }
        if let Some(p) = self.config.projects.iter_mut().find(|p| p.id == project_id) {
            p.group_id = group_id;
            if p.group_id.is_some() {
                p.pinned = false;
            }
        }
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn drop_project_to_bucket(
        &mut self,
        project_id: &str,
        pinned: bool,
        group_id: Option<String>,
        at_end: bool,
        cx: &mut Context<Self>,
    ) {
        self.open_context_menu = None;
        if let Some(ref gid) = group_id {
            if let Some(g) = self.config.project_groups.iter_mut().find(|g| g.id == *gid) {
                g.collapsed = false;
            }
        }
        if move_project_to_bucket_edge_in_vec(
            &mut self.config.projects,
            project_id,
            pinned,
            group_id,
            at_end,
        ) {
            self.save_config_now(cx);
            cx.notify();
        }
    }

    pub fn reorder_project(&mut self, source_id: &str, target_id: &str, cx: &mut Context<Self>) {
        self.open_context_menu = None;
        if reorder_project_in_vec(&mut self.config.projects, source_id, target_id) {
            self.save_config_now(cx);
            cx.notify();
        }
    }

    pub fn move_project_relative(
        &mut self,
        project_id: &str,
        delta: isize,
        cx: &mut Context<Self>,
    ) {
        self.open_context_menu = None;
        if move_project_relative_in_vec(&mut self.config.projects, project_id, delta) {
            self.save_config_now(cx);
            cx.notify();
        }
    }

    pub fn reorder_or_move_session(
        &mut self,
        source_session_id: &str,
        target_project_id: &str,
        target_session_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.open_context_menu = None;
        let Some(changed_project) = reorder_tasks_in_vec(
            &mut self.tasks,
            source_session_id,
            target_project_id,
            target_session_id,
        ) else {
            return;
        };

        if let Some(p) = self
            .config
            .projects
            .iter_mut()
            .find(|p| p.id == target_project_id)
        {
            if p.collapsed {
                p.collapsed = false;
                self.save_config_now(cx);
            }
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

    pub fn chrome(&self) -> ThemeChrome {
        ThemeChrome::from_skin(self.config.app_skin, &self.resolved_theme())
    }

    pub fn set_app_skin(&mut self, skin: AppSkin, cx: &mut Context<Self>) {
        self.config.app_skin = skin;
        crate::ui::palette::set_active_skin(skin);
        self.save_config_now(cx);
        cx.notify();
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
        self.companion_terminal_view
            .update(cx, |tv, cx| tv.set_theme(resolved, cx));
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn set_font_family(&mut self, family: &str, cx: &mut Context<Self>) {
        self.font_family = family.to_string();
        self.config.terminal_font_family = Some(family.to_string());
        self.terminal_view
            .update(cx, |tv, cx| tv.set_font_family(family.to_string(), cx));
        self.companion_terminal_view
            .update(cx, |tv, cx| tv.set_font_family(family.to_string(), cx));
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let clamped = size.clamp(9.0, 26.0);
        self.config.terminal_font_size = Some(clamped);
        self.terminal_view
            .update(cx, |tv, cx| tv.set_font_size_silent(clamped, cx));
        self.companion_terminal_view
            .update(cx, |tv, cx| tv.set_font_size_silent(clamped, cx));
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn set_line_spacing(&mut self, spacing: f32, cx: &mut Context<Self>) {
        let clamped = spacing.clamp(0.9, 1.8);
        self.config.terminal_line_spacing = Some(clamped);
        self.terminal_view
            .update(cx, |tv, cx| tv.set_line_spacing(clamped, cx));
        self.companion_terminal_view
            .update(cx, |tv, cx| tv.set_line_spacing(clamped, cx));
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn set_default_git_worktree(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.default_git_worktree = enabled;
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn set_desktop_notifications(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.desktop_notifications = enabled;
        if enabled {
            // Suppress backfilling banners for sessions that were already waiting before enabling
            for (sid, info) in self.sessions.list_infos() {
                if info.status == SessionStatus::Attention {
                    self.notified_attention_sessions.insert(sid);
                }
            }
        }
        self.save_config_now(cx);
        cx.notify();
    }

    fn check_and_send_attention_notifications(&mut self, cx: &mut Context<Self>) {
        let infos = self.sessions.list_infos();
        // Prune sessions that are no longer Attention so future turns trigger a fresh notification
        self.notified_attention_sessions.retain(|sid| {
            infos
                .get(sid)
                .is_some_and(|i| i.status == SessionStatus::Attention)
        });
        let lang = self.config.language;
        for (sid, info) in infos {
            let is_currently_viewed = self.view_mode == WorkspaceViewMode::Terminal
                && self.window_is_active
                && matches!(self.modal, ActiveModal::None)
                && self.active_session_id.as_deref() == Some(sid.as_str());
            // Auto-acknowledge non-Approval completion/heuristic notices watched live in the
            // foreground (excluding Team member sessions so `tick_team_runs` observes TurnFinished
            // and auto-advances Workflow stages / Swarm coordinators deterministically).
            if is_currently_viewed
                && info.status == SessionStatus::Attention
                && !self.is_team_owned_session(&sid)
            {
                if let Some(sess) = self.sessions.get(&sid) {
                    if sess.digest().attention_kind != Some(crate::models::AttentionKind::Approval)
                    {
                        sess.acknowledge_attention();
                        self.notified_attention_sessions.remove(&sid);
                        continue;
                    }
                }
            }
            let proj_name = self
                .config
                .projects
                .iter()
                .find(|p| p.id == info.project_id)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| "Breso".to_string());

            let already_notified = self.notified_attention_sessions.contains(&sid);
            match notifications::evaluate_attention_notification(
                self.config.desktop_notifications,
                info.status,
                &info.agent_id,
                is_currently_viewed,
                already_notified,
            ) {
                notifications::AttentionNotifyDecision::Skip => continue,
                notifications::AttentionNotifyDecision::MarkSeenOnly => {
                    self.notified_attention_sessions.insert(sid);
                    continue;
                }
                notifications::AttentionNotifyDecision::Notify => {
                    self.notified_attention_sessions.insert(sid.clone());
                }
            }
            let notif = notifications::build_attention_notification(
                &sid,
                &proj_name,
                &info.agent_name,
                &info.title,
                lang.is_zh(),
            );
            cx.show_system_notification(notif);
        }
    }

    // ─── Feature 4: In-Task Collapsible Companion Shell (strictly per-Task) ──────────────

    pub fn is_active_companion_open(&self) -> bool {
        self.active_session_id
            .as_deref()
            .is_some_and(|sid| self.companion_open_sessions.contains(sid))
    }

    pub fn toggle_companion_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.active_session_info() else {
            return;
        };
        if self.companion_open_sessions.remove(&info.id) {
            self.companion_terminal_view
                .update(cx, |tv, cx| tv.set_session(None, cx));
            let fh = self.terminal_view.read(cx).focus_handle(cx);
            fh.focus(window, cx);
            cx.notify();
            return;
        }
        self.companion_open_sessions.insert(info.id.clone());
        if !self.companion_sessions.contains_key(&info.id) {
            self.spawn_companion_for_session(&info, cx);
        }
        self.sync_companion_to_active(cx);
        let fh = self.companion_terminal_view.read(cx).focus_handle(cx);
        fh.focus(window, cx);
        cx.notify();
    }

    pub fn close_companion_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(sid) = self.active_session_id.clone() {
            self.companion_open_sessions.remove(&sid);
            if let Some(comp) = self.companion_sessions.remove(&sid) {
                comp.terminate_process_async();
            }
        }
        self.companion_terminal_view
            .update(cx, |tv, cx| tv.set_session(None, cx));
        let fh = self.terminal_view.read(cx).focus_handle(cx);
        fh.focus(window, cx);
        cx.notify();
    }

    pub fn adjust_companion_height(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.companion_height = (self.companion_height + delta).clamp(130.0, 480.0);
        cx.notify();
    }

    fn spawn_companion_for_session(&mut self, parent: &SessionInfo, cx: &mut Context<Self>) {
        let shell_agent = self
            .config
            .agents
            .iter()
            .find(|a| a.id == "shell")
            .cloned()
            .unwrap_or_else(|| {
                crate::models::default_agent_presets()
                    .into_iter()
                    .find(|a| a.id == "shell")
                    .expect("shell preset exists")
            });
        let comp_id = format!("companion-{}", parent.id);
        let prepared_proxy = self
            .prepare_proxy_for_session(&comp_id, &parent.proxy_mode)
            .unwrap_or(PreparedProxy {
                local_port: None,
                ca_cert_path: None,
                no_proxy_rules: self.config.no_proxy_rules.clone(),
            });
        let (cols, rows) = self.companion_terminal_view.read(cx).grid_dims();
        let req = SpawnSessionRequest {
            session_id: comp_id,
            project_id: parent.project_id.clone(),
            cwd: parent.cwd.clone(),
            target: parent.target.clone(),
            worktree_path: parent.worktree_path.clone(),
            worktree_branch: parent.worktree_branch.clone(),
            pinned_cwd: parent.pinned_cwd.clone(),
            shell: self.effective_shell(),
            agent: shell_agent,
            override_args: None,
            title: "Shell".to_string(),
            custom_title: true,
            initial_command: None,
            proxy_mode: parent.proxy_mode.clone(),
            local_proxy_port: prepared_proxy.local_port,
            no_proxy_rules: prepared_proxy.no_proxy_rules,
            ca_cert_path: prepared_proxy.ca_cert_path,
            cols: cols.max(60),
            rows: rows.max(8),
            all_agents: self.config.agents.clone(),
            hook_endpoint: None,
            recreate_tmux: false,
        };
        match self.sessions.spawn_ephemeral(req) {
            Ok(sess) => {
                self.companion_sessions.insert(parent.id.clone(), sess);
            }
            Err(e) => {
                self.set_toast(e, true, cx);
            }
        }
    }

    pub(crate) fn sync_companion_to_active(&mut self, cx: &mut Context<Self>) {
        self.sync_companion_to_active_with_spawn(true, cx);
    }

    fn sync_companion_to_active_with_spawn(&mut self, allow_spawn: bool, cx: &mut Context<Self>) {
        let Some(info) = self.active_session_info() else {
            self.companion_terminal_view
                .update(cx, |tv, cx| tv.set_session(None, cx));
            return;
        };
        if !self.companion_open_sessions.contains(&info.id) {
            self.companion_terminal_view
                .update(cx, |tv, cx| tv.set_session(None, cx));
            return;
        }
        if allow_spawn && !self.companion_sessions.contains_key(&info.id) {
            self.spawn_companion_for_session(&info, cx);
        }
        let sess = self.companion_sessions.get(&info.id).cloned();
        self.companion_terminal_view
            .update(cx, |tv, cx| tv.set_session(sess, cx));
    }

    pub fn open_companion_shell_with_command(
        &mut self,
        cmd_opt: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(info) = self.active_session_info() else {
            return;
        };
        let was_spawned = !self.companion_sessions.contains_key(&info.id);
        self.companion_open_sessions.insert(info.id.clone());
        if was_spawned {
            self.spawn_companion_for_session(&info, cx);
        }
        self.sync_companion_to_active(cx);
        let fh = self.companion_terminal_view.read(cx).focus_handle(cx);
        fh.focus(window, cx);
        if let Some(cmd) = cmd_opt {
            let sid = info.id.clone();
            if was_spawned {
                // Brief grace period so newly spawned zsh finishes prompt setup before receiving command
                cx.spawn(async move |weak, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(240))
                        .await;
                    let _ = weak.update(cx, |this, _cx| {
                        if let Some(sess) = this.companion_sessions.get(&sid) {
                            sess.write_bytes(format!("{cmd}\r").as_bytes());
                        }
                    });
                })
                .detach();
            } else if let Some(sess) = self.companion_sessions.get(&sid) {
                sess.write_bytes(format!("{cmd}\r").as_bytes());
            }
        }
        cx.notify();
    }

    pub fn clear_active_session_links(&mut self, cx: &mut Context<Self>) {
        if let Some(sid) = self.active_session_id.clone() {
            if let Some(sess) = self.sessions.get(&sid) {
                sess.clear_captured_links();
                cx.notify();
            }
        }
    }

    pub fn toggle_pin_link(&mut self, url: &str, cx: &mut Context<Self>) {
        if self.pinned_links.contains(url) {
            self.pinned_links.remove(url);
        } else {
            self.pinned_links.insert(url.to_string());
        }
        cx.notify();
    }

    // ─── Feature 3: Right Panel Git Workflow (Commit / Pull / Push / PR / Discard / Stash / Branch / Worktree) ──

    pub fn sync_commit_selection_for_cwd(&mut self, cwd: &str) {
        let live_rels: HashSet<&str> = self
            .workspace_activity
            .git_changes
            .iter()
            .map(|c| c.rel_path.as_str())
            .collect();

        if self.commit_selection_cwd != cwd {
            self.commit_selection_cwd = cwd.to_string();
            self.selected_commit_paths.clear();
            self.last_git_op = None;
            self.git_log_expanded = false;
            self.pending_discard = None;
            self.git_branch_menu_open = false;
            self.git_more_menu_open = false;
            self.commit_amend = false;

            // Mirror any files already staged in Git index
            for p in &self.git_repo_status.staged_paths {
                if live_rels.contains(p.as_str()) {
                    self.selected_commit_paths.insert(p.clone());
                }
            }
            // Also default-select files modified in THIS session (never blind `git add -A`)
            for f in &self.workspace_activity.session_fs_files {
                if live_rels.contains(f.rel_path.as_str()) {
                    self.selected_commit_paths.insert(f.rel_path.clone());
                }
            }
            if self.selected_commit_paths.is_empty() {
                for f in &self.workspace_activity.git_changes {
                    self.selected_commit_paths.insert(f.rel_path.clone());
                }
            }
        } else {
            // Keep selection aligned with currently existing git changes
            self.selected_commit_paths
                .retain(|p| live_rels.contains(p.as_str()));
            // Sync newly externally-staged files from terminal `git add`
            for p in &self.git_repo_status.staged_paths {
                if live_rels.contains(p.as_str()) {
                    self.selected_commit_paths.insert(p.clone());
                }
            }
            if self.selected_commit_paths.is_empty()
                && !self.workspace_activity.session_fs_files.is_empty()
            {
                for f in &self.workspace_activity.session_fs_files {
                    if live_rels.contains(f.rel_path.as_str()) {
                        self.selected_commit_paths.insert(f.rel_path.clone());
                    }
                }
            }
        }
    }

    pub fn toggle_commit_file_path(&mut self, rel_path: &str, cx: &mut Context<Self>) {
        if self.selected_commit_paths.contains(rel_path) {
            self.selected_commit_paths.remove(rel_path);
        } else {
            self.selected_commit_paths.insert(rel_path.to_string());
        }
        cx.notify();
    }

    pub fn set_commit_paths_selected(
        &mut self,
        rel_paths: &[String],
        selected: bool,
        cx: &mut Context<Self>,
    ) {
        for p in rel_paths {
            if selected {
                self.selected_commit_paths.insert(p.clone());
            } else {
                self.selected_commit_paths.remove(p);
            }
        }
        cx.notify();
    }

    pub fn run_git_commit(&mut self, cx: &mut Context<Self>) {
        if self.git_op_running {
            return;
        }
        let Some(info) = self.active_session_info() else {
            return;
        };
        if info.target.is_ssh() || !self.workspace_activity.is_git_repo {
            return;
        }
        let message = self.commit_msg_input.read(cx).text().trim().to_string();
        let amend = self.commit_amend;
        let mut paths: Vec<String> = self.selected_commit_paths.iter().cloned().collect();
        paths.sort();
        if !amend && paths.is_empty() {
            let msg = self
                .t(
                    "Select at least one file to commit",
                    "请至少勾选一个要提交的文件",
                )
                .to_string();
            self.set_toast(msg, true, cx);
            return;
        }
        if !amend && message.is_empty() {
            let msg = self
                .t("Enter a commit message first", "请先填写提交信息")
                .to_string();
            self.set_toast(msg, true, cx);
            return;
        }

        let cwd = info.cwd.clone();
        self.git_op_running = true;
        self.pending_discard = None;
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let out = cx
                .background_executor()
                .spawn(async move { git_ops::git_commit_selected(&cwd, &paths, &message, amend) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.git_op_running = false;
                let ok = out.success;
                this.git_log_expanded = !ok;
                this.last_git_op = Some(out);
                if ok {
                    this.commit_msg_input.update(cx, |i, cx| i.clear(cx));
                    this.commit_amend = false;
                    this.selected_commit_paths.clear();
                    this.refresh_git_changes_now(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn run_git_pull(&mut self, cx: &mut Context<Self>) {
        if self.git_op_running {
            return;
        }
        let Some(info) = self.active_session_info() else {
            return;
        };
        if info.target.is_ssh() || !self.workspace_activity.is_git_repo {
            return;
        }
        let cwd = info.cwd.clone();
        self.git_op_running = true;
        self.git_more_menu_open = false;
        self.git_branch_menu_open = false;
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let out = cx
                .background_executor()
                .spawn(async move { git_ops::git_pull_rebase(&cwd) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.git_op_running = false;
                this.git_log_expanded = !out.success;
                this.last_git_op = Some(out);
                this.refresh_git_changes_now(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn run_git_push(&mut self, cx: &mut Context<Self>) {
        if self.git_op_running {
            return;
        }
        let Some(info) = self.active_session_info() else {
            return;
        };
        if info.target.is_ssh() || !self.workspace_activity.is_git_repo {
            return;
        }
        let cwd = info.cwd.clone();
        self.git_op_running = true;
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let out = cx
                .background_executor()
                .spawn(async move { git_ops::git_push_current(&cwd) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.git_op_running = false;
                this.git_log_expanded = !out.success;
                this.last_git_op = Some(out);
                this.refresh_git_changes_now(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn run_git_stash_push(&mut self, cx: &mut Context<Self>) {
        if self.git_op_running {
            return;
        }
        let Some(info) = self.active_session_info() else {
            return;
        };
        if info.target.is_ssh() || !self.workspace_activity.is_git_repo {
            return;
        }
        let cwd = info.cwd.clone();
        let msg = self.commit_msg_input.read(cx).text().trim().to_string();
        let msg_opt = (!msg.is_empty()).then_some(msg);
        self.git_op_running = true;
        self.git_more_menu_open = false;
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let out = cx
                .background_executor()
                .spawn(async move { git_ops::git_stash_push(&cwd, msg_opt.as_deref()) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.git_op_running = false;
                this.git_log_expanded = !out.success;
                this.last_git_op = Some(out);
                this.refresh_git_changes_now(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn run_git_stash_pop(&mut self, cx: &mut Context<Self>) {
        if self.git_op_running {
            return;
        }
        let Some(info) = self.active_session_info() else {
            return;
        };
        if info.target.is_ssh() || !self.workspace_activity.is_git_repo {
            return;
        }
        let cwd = info.cwd.clone();
        self.git_op_running = true;
        self.git_more_menu_open = false;
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let out = cx
                .background_executor()
                .spawn(async move { git_ops::git_stash_pop(&cwd) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.git_op_running = false;
                this.git_log_expanded = !out.success;
                this.last_git_op = Some(out);
                this.refresh_git_changes_now(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn request_git_discard(
        &mut self,
        label: String,
        items: Vec<(String, ChangeKind)>,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() {
            return;
        }
        self.git_more_menu_open = false;
        self.git_branch_menu_open = false;
        self.pending_discard = Some(DiscardConfirmTarget { label, items });
        cx.notify();
    }

    pub fn confirm_git_discard(&mut self, cx: &mut Context<Self>) {
        if self.git_op_running {
            return;
        }
        let Some(target) = self.pending_discard.take() else {
            return;
        };
        let Some(info) = self.active_session_info() else {
            return;
        };
        if info.target.is_ssh() || !self.workspace_activity.is_git_repo {
            return;
        }
        let cwd = info.cwd.clone();
        self.git_op_running = true;
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let out = cx
                .background_executor()
                .spawn(async move { git_ops::git_discard_paths(&cwd, &target.items) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.git_op_running = false;
                this.git_log_expanded = !out.success;
                this.last_git_op = Some(out);
                this.refresh_git_changes_now(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn run_git_switch_branch(&mut self, branch: &str, cx: &mut Context<Self>) {
        if self.git_op_running {
            return;
        }
        let Some(info) = self.active_session_info() else {
            return;
        };
        if info.target.is_ssh() || !self.workspace_activity.is_git_repo {
            return;
        }
        let cwd = info.cwd.clone();
        let sid = info.id.clone();
        let branch_owned = branch.to_string();
        self.git_op_running = true;
        self.git_branch_menu_open = false;
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let b_bg = branch_owned.clone();
            let out = cx
                .background_executor()
                .spawn(async move { git_ops::git_switch_branch(&cwd, &b_bg) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.git_op_running = false;
                let ok = out.success;
                this.git_log_expanded = !ok;
                this.last_git_op = Some(out);
                if ok {
                    this.sessions
                        .update_git_branch(&sid, Some(branch_owned.clone()));
                    this.refresh_git_changes_now(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn run_git_create_branch(&mut self, cx: &mut Context<Self>) {
        if self.git_op_running {
            return;
        }
        let branch = self.new_branch_input.read(cx).text().trim().to_string();
        if branch.is_empty() {
            return;
        }
        let Some(info) = self.active_session_info() else {
            return;
        };
        if info.target.is_ssh() || !self.workspace_activity.is_git_repo {
            return;
        }
        let cwd = info.cwd.clone();
        let sid = info.id.clone();
        self.git_op_running = true;
        self.git_branch_menu_open = false;
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let b_bg = branch.clone();
            let out = cx
                .background_executor()
                .spawn(async move { git_ops::git_create_branch(&cwd, &b_bg) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.git_op_running = false;
                let ok = out.success;
                this.git_log_expanded = !ok;
                this.last_git_op = Some(out);
                if ok {
                    this.new_branch_input.update(cx, |i, cx| i.clear(cx));
                    this.sessions.update_git_branch(&sid, Some(branch.clone()));
                    this.refresh_git_changes_now(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn run_git_merge_worktree(&mut self, cx: &mut Context<Self>) {
        if self.git_op_running {
            return;
        }
        let Some(info) = self.active_session_info() else {
            return;
        };
        let Some(wt_branch) = info.worktree_branch.clone() else {
            return;
        };
        let Some(repo_root) = self
            .config
            .projects
            .iter()
            .find(|p| p.id == info.project_id)
            .map(|p| p.path.clone())
        else {
            return;
        };
        self.git_op_running = true;
        self.git_more_menu_open = false;
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let out = cx
                .background_executor()
                .spawn(async move { git_ops::git_merge_worktree_to_main(&repo_root, &wt_branch) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.git_op_running = false;
                this.git_log_expanded = !out.success;
                this.last_git_op = Some(out);
                this.refresh_git_changes_now(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn run_gh_pr(&mut self, cx: &mut Context<Self>) {
        if self.git_op_running {
            return;
        }
        let Some(info) = self.active_session_info() else {
            return;
        };
        if info.target.is_ssh() || !self.workspace_activity.is_git_repo {
            return;
        }
        let cwd = info.cwd.clone();
        let title_hint = self.commit_msg_input.read(cx).text().trim().to_string();
        let title_opt = if title_hint.is_empty() {
            None
        } else {
            Some(title_hint)
        };
        self.git_op_running = true;
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let out = cx
                .background_executor()
                .spawn(async move { git_ops::gh_create_pr(&cwd, title_opt.as_deref()) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.git_op_running = false;
                this.git_log_expanded = !out.success;
                this.last_git_op = Some(out);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn send_git_error_to_active_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ref op) = self.last_git_op else {
            return;
        };
        let log = op.combined_log();
        let prompt = if self.config.language.is_zh() {
            format!(
                "执行 `{}` 失败，请帮我排查并修复以下报错：\n{}\r",
                op.command_display, log
            )
        } else {
            format!(
                "Running `{}` failed. Please fix this error:\n{}\r",
                op.command_display, log
            )
        };
        if let Some(sid) = self.active_session_id.clone() {
            if let Some(sess) = self.sessions.get(&sid) {
                if sess.is_live() {
                    sess.write_bytes(prompt.as_bytes());
                    let fh = self.terminal_view.read(cx).focus_handle(cx);
                    fh.focus(window, cx);
                    let msg = self
                        .t(
                            "Sent error to active agent",
                            "已将报错发送给当前 Agent 修复",
                        )
                        .to_string();
                    self.set_toast(msg, false, cx);
                }
            }
        }
    }

    // ─── Feature 5: Local CLI Control Plane (`Breso list|new|send|tail|focus`) ──────────

    fn resolve_ipc_session_id(&self, target: &str) -> Option<String> {
        let q = target.trim();
        if q.is_empty() {
            return self.active_session_id.clone();
        }
        // A Team id/title address resolves to its Coordinator/stage runner for send/tail/events.
        if let Some(run) = self
            .team_runs
            .iter()
            .find(|r| r.id == q || r.id.starts_with(q) || r.goal.eq_ignore_ascii_case(q))
        {
            if let Some(coord) = run.coordinator() {
                return Some(coord.task_id.clone());
            }
        }
        let all = self.ipc_session_infos();
        all.iter()
            .find(|s| s.id == q)
            .or_else(|| all.iter().find(|s| s.id.starts_with(q)))
            .or_else(|| all.iter().find(|s| s.title.eq_ignore_ascii_case(q)))
            .or_else(|| {
                let ql = q.to_lowercase();
                all.iter().find(|s| s.title.to_lowercase().contains(&ql))
            })
            .map(|s| s.id.clone())
    }

    pub fn open_remote_control_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_context_menu = None;
        self.proxy_menu_open = false;
        self.external_menu_open = false;
        self.modal = ActiveModal::RemoteControl;
        // Always FullControl + keep-awake; preserve the user's chosen channel from Settings → Remote
        // (defaults to Auto Zero-Config; legacy LanDirect normalizes to Auto).
        if self.config.remote_control.preferred_transport == RemoteTransportKind::LanDirect {
            self.config.remote_control.preferred_transport = RemoteTransportKind::CloudflareTunnel;
        }
        self.config.remote_control.default_access_mode = RemoteAccessMode::FullControl;
        self.config.remote_control.prevent_sleep_while_active = true;
        if self.remote_control.is_none() {
            self.start_remote_control(window, cx);
        }
        cx.notify();
    }

    pub fn open_remote_settings(&mut self, cx: &mut Context<Self>) {
        self.open_context_menu = None;
        self.proxy_menu_open = false;
        self.external_menu_open = false;
        self.modal = ActiveModal::Settings {
            tab: SettingsTab::Remote,
        };
        self.probe_tailscale_async(cx);
        cx.notify();
    }

    pub fn probe_tailscale_async(&mut self, cx: &mut Context<Self>) {
        if self.remote_tailscale_probing {
            return;
        }
        self.remote_tailscale_probing = true;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { probe_tailscale_status() })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.remote_tailscale_probing = false;
                this.remote_tailscale_probe = Some(res);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn set_remote_transport(&mut self, transport: RemoteTransportKind, cx: &mut Context<Self>) {
        self.config.remote_control.preferred_transport = transport;
        if transport == RemoteTransportKind::Tailscale {
            self.probe_tailscale_async(cx);
        }
        self.save_config_now(cx);
        cx.notify();
    }

    fn sync_remote_inputs_to_config(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let custom_txt = self
            .remote_custom_url_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        self.config.remote_control.custom_public_url = if custom_txt.is_empty() {
            None
        } else {
            Some(custom_txt)
        };

        let token_txt = self
            .remote_cf_token_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        self.config.remote_control.cloudflare_tunnel_token = if token_txt.is_empty() {
            None
        } else {
            Some(token_txt)
        };

        let port_txt = self
            .remote_local_port_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        if port_txt.is_empty() {
            self.config.remote_control.custom_local_port = None;
        } else {
            let port = port_txt.parse::<u16>().map_err(|_| {
                self.t(
                    "Local port must be a number between 1024 and 65535",
                    "本地固定端口必须是 1024–65535 之间的数字",
                )
                .to_string()
            })?;
            if port < 1024 {
                return Err(self
                    .t(
                        "Local port must be between 1024 and 65535",
                        "本地固定端口必须在 1024–65535 之间",
                    )
                    .to_string());
            }
            self.config.remote_control.custom_local_port = Some(port);
        }

        let ssh_host_txt = self
            .remote_ssh_host_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        if ssh_host_txt.is_empty() {
            self.config.remote_control.custom_ssh_host = None;
            self.config.remote_control.custom_ssh_identity = None;
            self.config.remote_control.custom_ssh_use_keychain = false;
        } else {
            let parsed = remote_ssh::parse_ssh_target_input(&ssh_host_txt, "")?;
            self.config.remote_control.custom_ssh_host = Some(ssh_host_txt.clone());
            let id_txt = self
                .remote_ssh_identity_input
                .read(cx)
                .text()
                .trim()
                .to_string();
            self.config.remote_control.custom_ssh_identity = if id_txt.is_empty() {
                None
            } else {
                Some(id_txt)
            };
            let pw_txt = self.remote_ssh_password_input.read(cx).text().to_string();
            if !pw_txt.is_empty() {
                let account = format!("ssh:{}:{}", parsed.host, parsed.port.unwrap_or(22));
                platform::store_secret(&account, &pw_txt)?;
                self.remote_ssh_use_keychain = true;
                self.remote_ssh_password_input
                    .update(cx, |ti, cx| ti.clear(cx));
            }
            self.config.remote_control.custom_ssh_use_keychain = self.remote_ssh_use_keychain;
        }
        Ok(())
    }

    pub fn save_remote_settings_and_apply(
        &mut self,
        open_qr: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(err) = self.sync_remote_inputs_to_config(cx) {
            self.set_toast(err, true, cx);
            cx.notify();
            return;
        }
        self.save_config_now(cx);
        let was_active = self.remote_control.is_some();
        if was_active || open_qr {
            if was_active {
                self.stop_remote_control(cx);
            }
            if open_qr {
                self.modal = ActiveModal::RemoteControl;
            }
            self.start_remote_control(window, cx);
        } else {
            let msg = self
                .t("Remote channel settings saved", "手机远程通道设置已保存")
                .to_string();
            self.set_toast(msg, false, cx);
        }
        cx.notify();
    }

    pub fn start_remote_control(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote_control.is_some() {
            return;
        }
        if let Err(err) = self.sync_remote_inputs_to_config(cx) {
            self.set_toast(err, true, cx);
            cx.notify();
            return;
        }
        self.save_config_now(cx);

        match RemoteControlHandle::start(
            &self.runtime,
            &self.config.remote_control,
            self.config.language,
            Arc::clone(&self.sessions),
            Arc::clone(&self.sessions.ui_version),
        ) {
            Ok((handle, action_rx)) => {
                let stop_token = handle.stop_token();
                self.last_remote_devices_gen = 0;
                self.last_remote_was_running = false;
                self.remote_control = Some(handle);
                let weak_rc = cx.weak_entity();
                window
                    .spawn(cx, async move |cx| loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(35))
                            .await;
                        let mut batch = Vec::new();
                        let mut disconnected = false;
                        loop {
                            match action_rx.try_recv() {
                                Ok(env) => batch.push(env),
                                Err(mpsc::TryRecvError::Empty) => break,
                                Err(mpsc::TryRecvError::Disconnected) => {
                                    disconnected = true;
                                    break;
                                }
                            }
                        }
                        for env in batch {
                            if stop_token.is_stopped() {
                                let _ = env.reply.send(
                                    serde_json::json!({ "ok": false, "error": "Remote control stopped" }),
                                );
                                continue;
                            }
                            let _ = cx.update(|window, app| {
                                let resp = weak_rc
                                    .update(app, |this, cx| {
                                        this.handle_remote_action(env.action, window, cx)
                                    })
                                    .unwrap_or_else(|_| {
                                        serde_json::json!({ "ok": false, "error": "Workspace closed" })
                                    });
                                let _ = env.reply.send(resp);
                            });
                        }
                        if disconnected {
                            break;
                        }
                    })
                    .detach();
                let msg = self
                    .t("Starting Mobile Remote Control...", "正在启动手机远程控制…")
                    .to_string();
                self.set_toast(msg, false, cx);
                cx.notify();
            }
            Err(e) => {
                self.set_toast(e, true, cx);
                cx.notify();
            }
        }
    }

    pub fn stop_remote_control(&mut self, cx: &mut Context<Self>) {
        if let Some(rc) = self.remote_control.take() {
            rc.shutdown();
            let msg = self
                .t("Mobile Remote Control stopped", "手机远程控制已停止")
                .to_string();
            self.set_toast(msg, false, cx);
            cx.notify();
        }
    }

    pub fn revoke_paired_device(&mut self, device_id: &str, cx: &mut Context<Self>) {
        if let Some(ref rc) = self.remote_control {
            rc.revoke_device(device_id);
        }
        self.config
            .remote_control
            .paired_devices
            .retain(|d| d.id != device_id);
        self.save_config_now(cx);
        let msg = self
            .t("Device revoked & disconnected", "已吊销并断开该设备")
            .to_string();
        self.set_toast(msg, false, cx);
        cx.notify();
    }

    pub fn revoke_all_paired_devices(&mut self, cx: &mut Context<Self>) {
        if let Some(ref rc) = self.remote_control {
            rc.revoke_all_devices();
        }
        self.config.remote_control.paired_devices.clear();
        self.save_config_now(cx);
        let msg = self
            .t("All mobile devices revoked", "已断开并吊销所有手机设备")
            .to_string();
        self.set_toast(msg, false, cx);
        cx.notify();
    }

    fn handle_remote_action(
        &mut self,
        action: RemoteAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> serde_json::Value {
        match action {
            RemoteAction::GetState {
                device_name,
                access_mode,
            } => {
                let proj_names: HashMap<&str, &str> = self
                    .config
                    .projects
                    .iter()
                    .map(|p| (p.id.as_str(), p.name.as_str()))
                    .collect();
                let projects: Vec<serde_json::Value> = self
                    .config
                    .projects
                    .iter()
                    .map(|p| {
                        serde_json::json!({
                            "id": p.id,
                            "name": p.name,
                            "path": p.path,
                            "is_ssh": p.target.is_ssh(),
                            "default_agent_id": p.default_agent_id,
                        })
                    })
                    .collect();
                let agents: Vec<serde_json::Value> = self
                    .config
                    .agents
                    .iter()
                    .map(|a| serde_json::json!({ "id": a.id, "name": a.name }))
                    .collect();
                let sessions: Vec<serde_json::Value> = self
                    .all_session_infos()
                    .into_iter()
                    .map(|s| {
                        let status_str = match s.status {
                            SessionStatus::Starting => "starting",
                            SessionStatus::Running => "running",
                            SessionStatus::Idle => "idle",
                            SessionStatus::Attention => "attention",
                            SessionStatus::Stopped => "stopped",
                            SessionStatus::Exited => "exited",
                        };
                        let (tail_preview, artifacts_count, started_at) = self
                            .sessions
                            .get(&s.id)
                            .map(|live| {
                                (
                                    live.tail_plain_text(4),
                                    live.artifacts_count(),
                                    live.started_at_secs(),
                                )
                            })
                            .unwrap_or_default();
                        serde_json::json!({
                            "id": s.id,
                            "project_id": s.project_id,
                            "project_name": proj_names.get(s.project_id.as_str()).copied().unwrap_or("Workspace"),
                            "title": s.title,
                            "agent_id": s.agent_id,
                            "agent_name": s.agent_name,
                            "status": status_str,
                            "cwd": s.cwd,
                            "git_branch": s.git_branch,
                            "worktree_branch": s.worktree_branch,
                            "is_live": s.is_live,
                            "is_ssh": s.target.is_ssh(),
                            "is_active": self.active_session_id.as_deref() == Some(s.id.as_str()),
                            "tail_preview": tail_preview,
                            "artifacts_count": artifacts_count,
                            "last_active_at": started_at,
                        })
                    })
                    .collect();
                let lang_str = if self.config.language.is_zh() {
                    "zh-CN"
                } else {
                    "en"
                };
                serde_json::json!({
                    "ok": true,
                    "language": lang_str,
                    "device_name": device_name,
                    "access_mode": access_mode,
                    "projects": projects,
                    "agents": agents,
                    "sessions": sessions,
                })
            }
            RemoteAction::GetSessionArtifacts { session_id } => {
                let Some(sess) = self.sessions.get(&session_id) else {
                    return serde_json::json!({ "ok": false, "error": "Session not found" });
                };
                let info = sess.info_snapshot();
                let snap = sess.artifacts_snapshot();
                let git_changes: Vec<serde_json::Value> = if !info.target.is_ssh() {
                    let act = read_workspace_file_activity(&info.cwd, sess.started_at_secs());
                    act.git_changes
                        .into_iter()
                        .map(|c| {
                            let kind_code = match c.kind {
                                ChangeKind::Added => "A",
                                ChangeKind::Modified => "M",
                                ChangeKind::Deleted => "D",
                                ChangeKind::Renamed => "R",
                            };
                            serde_json::json!({
                                "filename": c.filename,
                                "rel_path": c.rel_path,
                                "abs_path": c.abs_path,
                                "status": c.status,
                                "kind_code": kind_code,
                            })
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let links: Vec<serde_json::Value> = snap
                    .links
                    .into_iter()
                    .take(80)
                    .map(|l| {
                        serde_json::json!({
                            "url": l.url,
                            "host": l.host,
                            "path_summary": l.path_summary,
                        })
                    })
                    .collect();
                let files: Vec<serde_json::Value> = snap
                    .mentioned_files
                    .into_iter()
                    .take(80)
                    .map(|f| {
                        serde_json::json!({
                            "path": f.path,
                            "filename": f.filename,
                            "display": f.display,
                        })
                    })
                    .collect();
                serde_json::json!({
                    "ok": true,
                    "git_changes": git_changes,
                    "links": links,
                    "files": files,
                })
            }
            RemoteAction::GetSessionDiff {
                session_id,
                rel_path,
                abs_path,
                kind_code,
            } => {
                let Some(sess) = self.sessions.get(&session_id) else {
                    return serde_json::json!({ "ok": false, "error": "Session not found" });
                };
                let info = sess.info_snapshot();
                let kind = match kind_code.as_str() {
                    "A" => ChangeKind::Added,
                    "D" => ChangeKind::Deleted,
                    "R" => ChangeKind::Renamed,
                    _ => ChangeKind::Modified,
                };
                let project_root = self
                    .config
                    .projects
                    .iter()
                    .find(|p| p.id == info.project_id)
                    .map(|p| p.path.as_str())
                    .unwrap_or(info.cwd.as_str());
                let res = if info.target.is_ssh() {
                    remote_ssh::read_remote_git_file_diff(&info.target, &rel_path, &abs_path, kind)
                } else {
                    // Derive local diff target from project root (not untrusted client `abs_path` or OSC7 cwd).
                    let derived_abs = if !rel_path.is_empty() {
                        PathBuf::from(project_root)
                            .join(&rel_path)
                            .to_string_lossy()
                            .into_owned()
                    } else {
                        String::new()
                    };
                    read_git_file_diff(project_root, &rel_path, &derived_abs, kind)
                };
                match res {
                    Ok(diff) => {
                        let lines: Vec<serde_json::Value> = diff
                            .lines
                            .into_iter()
                            .take(600)
                            .map(|l| {
                                let k = match l.kind {
                                    crate::artifacts::DiffLineKind::Added => "added",
                                    crate::artifacts::DiffLineKind::Removed => "removed",
                                    crate::artifacts::DiffLineKind::Hunk => "hunk",
                                    crate::artifacts::DiffLineKind::Header => "header",
                                    crate::artifacts::DiffLineKind::Context => "context",
                                };
                                serde_json::json!({ "kind": k, "text": l.text })
                            })
                            .collect();
                        serde_json::json!({
                            "ok": true,
                            "name": diff.name,
                            "rel_path": diff.rel_path,
                            "additions": diff.additions,
                            "deletions": diff.deletions,
                            "lines": lines,
                        })
                    }
                    Err(e) => serde_json::json!({ "ok": false, "error": e }),
                }
            }
            RemoteAction::GetSessionFile { session_id, path } => {
                let Some(sess) = self.sessions.get(&session_id) else {
                    return serde_json::json!({ "ok": false, "error": "Session not found" });
                };
                let info = sess.info_snapshot();
                let project_root = self
                    .config
                    .projects
                    .iter()
                    .find(|p| p.id == info.project_id)
                    .map(|p| p.path.as_str())
                    .unwrap_or(info.cwd.as_str());
                let res = if info.target.is_ssh() {
                    remote_ssh::read_remote_file_preview_scoped(&info.target, &path)
                } else {
                    // Anchor scope guard to the configured project root rather than live OSC 7 cwd.
                    let canon_root =
                        platform::canonicalize_clean(std::path::Path::new(project_root))
                            .unwrap_or_else(|_| PathBuf::from(project_root));
                    let canon_target = platform::canonicalize_clean(std::path::Path::new(&path))
                        .unwrap_or_else(|_| PathBuf::from(&path));
                    let in_artifacts = sess
                        .artifacts_snapshot()
                        .mentioned_files
                        .iter()
                        .any(|f| f.path == path);
                    if !canon_target.starts_with(&canon_root) && !in_artifacts {
                        Err("Access restricted to workspace files".to_string())
                    } else {
                        read_file_preview(&canon_target)
                    }
                };
                match res {
                    Ok(preview) => serde_json::json!({
                        "ok": true,
                        "name": preview.name,
                        "path": preview.path,
                        "content": preview.content,
                        "truncated": preview.truncated,
                    }),
                    Err(e) => serde_json::json!({ "ok": false, "error": e }),
                }
            }
            RemoteAction::ResumeSession { session_id } => {
                self.resume_session(&session_id, ResumeMode::WakeOnly, window, cx);
                serde_json::json!({ "ok": true })
            }
            RemoteAction::FocusSession { session_id } => {
                self.select_session(&session_id, window, cx);
                serde_json::json!({ "ok": true })
            }
            RemoteAction::PreviewSession { session_id } => {
                self.preview_session(&session_id, window, cx);
                serde_json::json!({ "ok": true })
            }
            RemoteAction::NewTask {
                project_id,
                agent_id,
                use_worktree,
                prompt,
            } => {
                let Some(proj) = self
                    .config
                    .projects
                    .iter()
                    .find(|p| p.id == project_id)
                    .cloned()
                else {
                    return serde_json::json!({ "ok": false, "error": "Project not found" });
                };
                let wt = use_worktree
                    && !proj.target.is_ssh()
                    && git_worktree::is_git_repo(std::path::Path::new(&proj.path));
                match self.create_task_session(
                    &proj.id,
                    &agent_id,
                    LaunchMode::Fresh,
                    None,
                    prompt,
                    wt,
                    Vec::new(),
                    true,
                    window,
                    cx,
                ) {
                    Some(sid) => serde_json::json!({ "ok": true, "session_id": sid }),
                    None => serde_json::json!({ "ok": false, "error": "Failed starting task" }),
                }
            }
        }
    }

    fn handle_ipc_command(
        &mut self,
        cmd: IpcCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> IpcResponse {
        match cmd {
            IpcCommand::Events(req) => {
                let session_id = match req.session.as_deref() {
                    None => None,
                    Some(target) => match self.resolve_ipc_session_id(target) {
                        Some(sid) => Some(sid),
                        None => {
                            return IpcResponse::err(format!("Session not found: {target}"));
                        }
                    },
                };
                let limit = req.limit.clamp(1, 512);
                let (events, latest_seq) =
                    self.sessions
                        .events_since(req.since, session_id.as_deref(), limit);
                IpcResponse::ok(serde_json::json!({
                    "events": events,
                    "latest_seq": latest_seq,
                }))
            }
            IpcCommand::List => {
                let projects: Vec<IpcProjectSummary> = self
                    .config
                    .projects
                    .iter()
                    .map(|p| IpcProjectSummary {
                        id: p.id.clone(),
                        name: p.name.clone(),
                        path: p.path.clone(),
                        is_ssh: p.target.is_ssh(),
                    })
                    .collect();
                let proj_names: HashMap<&str, &str> = self
                    .config
                    .projects
                    .iter()
                    .map(|p| (p.id.as_str(), p.name.as_str()))
                    .collect();
                let sessions: Vec<IpcSessionSummary> = self
                    .ipc_session_infos()
                    .into_iter()
                    .map(|s| {
                        let status_str = match s.status {
                            SessionStatus::Starting => "starting",
                            SessionStatus::Running => "running",
                            SessionStatus::Idle => "idle",
                            SessionStatus::Attention => "attention",
                            SessionStatus::Stopped => "stopped",
                            SessionStatus::Exited => "exited",
                        };
                        let (team_id, team_role, team_handle) = if let Some(run) =
                            self.team_runs.iter().find(|r| r.id == s.id)
                        {
                            (
                                Some(run.id.clone()),
                                Some("Team".to_string()),
                                Some(run.kind.label().to_string()),
                            )
                        } else if let Some((run, member)) = self.team_runs.iter().find_map(|r| {
                            r.members.iter().find(|m| m.task_id == s.id).map(|m| (r, m))
                        }) {
                            (
                                Some(run.id.clone()),
                                Some(member.role.clone()),
                                (!member.handle.trim().is_empty()).then(|| member.handle.clone()),
                            )
                        } else {
                            (None, None, None)
                        };
                        IpcSessionSummary {
                            is_active: self.active_session_id.as_deref() == Some(s.id.as_str()),
                            project_name: proj_names
                                .get(s.project_id.as_str())
                                .copied()
                                .unwrap_or("Workspace")
                                .to_string(),
                            id: s.id,
                            project_id: s.project_id,
                            title: s.title,
                            agent_id: s.agent_id,
                            status: status_str.to_string(),
                            cwd: s.cwd,
                            is_live: s.is_live,
                            is_ssh: s.target.is_ssh(),
                            worktree_branch: s.worktree_branch,
                            team_id,
                            team_role,
                            team_handle,
                        }
                    })
                    .collect();
                IpcResponse::ok(IpcListResponse { projects, sessions })
            }
            IpcCommand::New(req) => {
                let q = req.project.trim();
                let proj = self
                    .config
                    .projects
                    .iter()
                    .find(|p| p.id == q || p.name.eq_ignore_ascii_case(q) || p.path == q)
                    .or_else(|| {
                        let ql = q.to_lowercase();
                        self.config
                            .projects
                            .iter()
                            .find(|p| p.name.to_lowercase().contains(&ql))
                    })
                    .cloned();
                let Some(proj) = proj else {
                    return IpcResponse::err(format!("Project not found: {q}"));
                };
                let mut team_id = req.team_id.clone();
                let mut team_member_role: Option<String> = None;
                let mut team_member_handle: Option<String> = None;
                let mut effective_model = String::new();
                let mut effective_agent = req.agent.clone();
                if let Some(ref tid) = team_id.clone() {
                    let matches: Vec<_> = self
                        .team_runs
                        .iter()
                        .filter(|r| r.id == *tid || r.id.starts_with(tid.as_str()))
                        .cloned()
                        .collect();
                    let run = match matches.as_slice() {
                        [] => return IpcResponse::err(format!("Team not found: {tid}")),
                        [single] => single.clone(),
                        _ => {
                            if let Some(exact) = matches.iter().find(|r| r.id == *tid) {
                                exact.clone()
                            } else {
                                return IpcResponse::err(format!(
                                    "Ambiguous team id prefix: {tid} — pass the full id"
                                ));
                            }
                        }
                    };
                    // Normalize to canonical run id so member registration and prompt injection never drift.
                    team_id = Some(run.id.clone());
                    if run.kind != TeamKind::Swarm {
                        return IpcResponse::err("Only Swarm teams accept dynamic members");
                    }
                    if !run.status.is_active() {
                        return IpcResponse::err("Swarm is no longer running");
                    }
                    if run.worker_members().len() >= run.max_workers.max(1) {
                        return IpcResponse::err("Swarm worker limit reached");
                    }
                    if proj.id != run.project_id {
                        return IpcResponse::err(format!(
                            "Swarm members must run in the Swarm project ({}), not {}",
                            run.project_id, proj.id
                        ));
                    }
                    let raw_role = req
                        .role
                        .as_deref()
                        .map(str::trim)
                        .filter(|r| !r.is_empty())
                        .unwrap_or("Implementer");
                    if raw_role.eq_ignore_ascii_case("Coordinator") {
                        return IpcResponse::err(
                            "Coordinator already exists; create Planner/Implementer/Tester/Reviewer/Verifier/Researcher/Docs members",
                        );
                    }
                    let canonical_role = team::normalize_swarm_role(raw_role);
                    let role = canonical_role.label().to_string();
                    // Manual Swarm mapping is authoritative: ignore any Coordinator-supplied
                    // --agent/--model (including old prompts) and use the user's role config.
                    let Some(role_cfg) =
                        team::swarm_role_config(&run.role_configs, canonical_role).cloned()
                    else {
                        return IpcResponse::err(format!(
                            "No harness is configured for Swarm role {} — update the Swarm role mapping",
                            canonical_role.label()
                        ));
                    };
                    let assigned_agent = role_cfg.agent_id.trim().to_string();
                    if assigned_agent.is_empty() || assigned_agent.eq_ignore_ascii_case("shell") {
                        return IpcResponse::err(format!(
                            "Swarm role {} has no valid harness configured",
                            canonical_role.label()
                        ));
                    }
                    let available = self.team_available_agent_ids();
                    if !available
                        .iter()
                        .any(|id| id.eq_ignore_ascii_case(&assigned_agent))
                    {
                        return IpcResponse::err(format!(
                            "Configured harness '{assigned_agent}' for Swarm role {} is not installed",
                            canonical_role.label()
                        ));
                    }
                    let mut handle = req
                        .handle
                        .as_deref()
                        .map(str::trim)
                        .filter(|h| !h.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| {
                            format!(
                                "@{}-{}",
                                canonical_role.slug(),
                                run.worker_members().len() + 1
                            )
                        });
                    if !handle.starts_with('@') {
                        handle.insert(0, '@');
                    }
                    handle.retain(|c| !c.is_whitespace() && !c.is_control());
                    if handle.len() <= 1 {
                        handle = format!(
                            "@{}-{}",
                            canonical_role.slug(),
                            run.worker_members().len() + 1
                        );
                    }
                    let base_handle = handle.clone();
                    let mut suffix = 2usize;
                    while run
                        .members
                        .iter()
                        .any(|m| m.handle.eq_ignore_ascii_case(&handle))
                    {
                        handle = format!("{base_handle}-{suffix}");
                        suffix += 1;
                    }
                    effective_model = role_cfg.model.trim().to_string();
                    effective_agent = Some(assigned_agent);
                    team_member_role = Some(role);
                    team_member_handle = Some(handle);
                }
                let agent_id = effective_agent.unwrap_or_else(|| {
                    proj.default_agent_id
                        .clone()
                        .unwrap_or_else(|| "shell".to_string())
                });
                if !effective_model.is_empty()
                    && team::model_args(&agent_id, &effective_model).is_empty()
                {
                    return IpcResponse::err("Model name cannot contain spaces or start with '-'");
                }
                let use_wt = req.worktree || self.config.default_git_worktree;
                let prompt_for_inject = req.prompt;
                let title = req.title.or_else(|| {
                    team_member_handle.as_ref().map(|h| {
                        let role = team_member_role.as_deref().unwrap_or("Worker");
                        format!("Swarm · {h} · {role}")
                    })
                });
                let extra_args = team::model_args(&agent_id, &effective_model);
                let activate = team_id.is_none();
                match self.create_task_session(
                    &proj.id,
                    &agent_id,
                    LaunchMode::Fresh,
                    title,
                    None,
                    use_wt
                        && !proj.target.is_ssh()
                        && git_worktree::is_git_repo(std::path::Path::new(&proj.path)),
                    extra_args,
                    activate,
                    window,
                    cx,
                ) {
                    Some(sid) => {
                        let spawned_info = self.sessions.get(&sid).map(|s| s.info_snapshot());
                        let branch = spawned_info
                            .as_ref()
                            .and_then(|i| i.worktree_branch.clone());
                        if let Some(ref tid) = team_id {
                            if let Some(run) = self.team_runs.iter_mut().find(|r| r.id == *tid) {
                                let role = team_member_role
                                    .clone()
                                    .unwrap_or_else(|| "Worker".to_string());
                                let handle = team_member_handle
                                    .clone()
                                    .unwrap_or_else(|| "@worker".to_string());
                                let member_prompted = prompt_for_inject.is_none();
                                run.members.push(crate::team::TeamMember {
                                    task_id: sid.clone(),
                                    role: role.clone(),
                                    handle: handle.clone(),
                                    agent_id: agent_id.clone(),
                                    model: effective_model.clone(),
                                    stage: None,
                                    prompted: member_prompted,
                                    prompted_at_ms: if member_prompted {
                                        crate::session_manager::now_epoch_ms()
                                    } else {
                                        0
                                    },
                                    started_after_prompt: false,
                                    handoff_written: false,
                                    worktree_branch: branch.clone(),
                                    approval_pending: false,
                                    approval_output_ms: 0,
                                    branch_merged: false,
                                });
                                // Do not clobber a pending blocking decision gate when spawning a member.
                                if run.pending_question.is_none() {
                                    run.notice = None;
                                    run.acknowledged = false;
                                    run.awaiting_confirmation = false;
                                    if run.status != team::TeamStatus::Running {
                                        run.status = team::TeamStatus::Running;
                                    }
                                }
                                run.record_board(
                                    "Breso",
                                    "system",
                                    format!(
                                        "Spawned {handle} ({role}, {agent_id}){}",
                                        branch
                                            .as_deref()
                                            .map(|b| format!(" branch {b}"))
                                            .unwrap_or_default()
                                    ),
                                    Some(sid.clone()),
                                    crate::session_manager::now_epoch_ms() / 1000,
                                );
                                team::save_runs(&self.team_runs);
                                cx.notify();
                            }
                        }
                        if let Some(p) = prompt_for_inject {
                            if let Some(tid) = team_id.clone() {
                                self.schedule_team_prompt_injection(tid, sid.clone(), p, cx);
                            } else {
                                self.schedule_prompt_injection(sid.clone(), p, cx);
                            }
                        }
                        let info = self.sessions.get(&sid).map(|s| s.info_snapshot());
                        IpcResponse::ok(serde_json::json!({
                            "session_id": sid,
                            "cwd": info.as_ref().map(|i| i.cwd.clone()),
                            "worktree_branch": info.and_then(|i| i.worktree_branch),
                            "team_id": team_id,
                            "role": team_member_role,
                            "handle": team_member_handle,
                            "agent_id": agent_id,
                            "model": effective_model,
                        }))
                    }
                    None => IpcResponse::err("Failed creating session"),
                }
            }
            IpcCommand::Send(req) => {
                let Some(sid) = self.resolve_ipc_session_id(&req.target) else {
                    return IpcResponse::err(format!("Session not found: {}", req.target));
                };
                let Some(sess) = self.sessions.get(&sid) else {
                    return IpcResponse::err("Session is not loaded");
                };
                if !sess.is_live() {
                    return IpcResponse::err(
                        "Session is dormant/stopped — focus or resume it first",
                    );
                }
                if req.no_enter {
                    sess.write_bytes(req.text.as_bytes());
                } else {
                    let info = sess.info_snapshot();
                    let digest = sess.digest();
                    if let Some(blocker) = crate::core::launch::prompt_blocker(
                        &info.status,
                        digest.attention_kind,
                        &sess.tail_plain_text(40),
                    ) {
                        let message = match blocker {
                            crate::core::launch::PromptBlocker::Approval => {
                                "Agent is waiting for approval — open the terminal to respond; prompt not sent"
                            }
                            crate::core::launch::PromptBlocker::Dialog => {
                                "Agent has an open dialog — open the terminal to respond; prompt not sent"
                            }
                        };
                        return IpcResponse::err(message);
                    }
                    let team_id = self
                        .team_runs
                        .iter()
                        .find(|r| r.members.iter().any(|m| m.task_id == sid))
                        .map(|r| r.id.clone());
                    self.schedule_followup_prompt(sid.clone(), req.text, team_id, cx);
                }
                IpcResponse::ok(serde_json::json!({ "session_id": sid }))
            }
            IpcCommand::Broadcast(req) => {
                let normalized = crate::core::broadcast::normalize_targets(&req.targets);
                let mut resolved: Vec<String> = Vec::with_capacity(normalized.len());
                for t in &normalized {
                    if self.sessions.get(t).is_some() || self.tasks.iter().any(|task| task.id == *t)
                    {
                        resolved.push(t.clone());
                    } else if let Some(sid) = self.resolve_ipc_session_id(t) {
                        resolved.push(sid);
                    } else {
                        resolved.push(t.clone());
                    }
                }
                let report = crate::core::broadcast::broadcast_resolved(
                    &self.sessions,
                    &resolved,
                    &req.text,
                    !req.no_enter,
                );
                let results: Vec<serde_json::Value> = report
                    .results
                    .iter()
                    .map(|r| {
                        serde_json::json!({
                            "target": r.target,
                            "session_id": r.session_id,
                            "title": r.title,
                            "outcome": r.outcome.label(),
                        })
                    })
                    .collect();
                IpcResponse::ok(serde_json::json!({
                    "delivered": report.delivered(),
                    "total": report.results.len(),
                    "results": results,
                }))
            }
            IpcCommand::Ack(req) => {
                let Some(sid) = self.resolve_ipc_session_id(&req.target) else {
                    return IpcResponse::err(format!("Session not found: {}", req.target));
                };
                self.dismiss_session_attention(&sid, cx);
                IpcResponse::ok(serde_json::json!({ "session_id": sid }))
            }
            IpcCommand::Tail(req) => {
                let Some(sid) = self.resolve_ipc_session_id(&req.target) else {
                    return IpcResponse::err(format!("Session not found: {}", req.target));
                };
                let sess = self.sessions.get(&sid).or_else(|| {
                    self.tasks
                        .iter()
                        .find(|t| t.id == sid)
                        .map(|t| self.sessions.ensure_stopped_session(t))
                });
                let Some(sess) = sess else {
                    return IpcResponse::err("Session not found");
                };
                let output = sess.tail_plain_text(req.lines);
                IpcResponse::ok(serde_json::json!({
                    "session_id": sid,
                    "output": output,
                }))
            }
            IpcCommand::Focus(req) => {
                let q = req.target.trim();
                if let Some(run) = self
                    .team_runs
                    .iter()
                    .find(|r| r.id == q || r.id.starts_with(q) || r.goal.eq_ignore_ascii_case(q))
                {
                    let tid = run.id.clone();
                    cx.activate(true);
                    window.activate_window();
                    self.select_session(&tid, window, cx);
                    return IpcResponse::ok(
                        serde_json::json!({ "session_id": tid, "team_id": tid }),
                    );
                }
                let Some(sid) = self.resolve_ipc_session_id(&req.target) else {
                    return IpcResponse::err(format!("Session not found: {}", req.target));
                };
                cx.activate(true);
                window.activate_window();
                self.select_session(&sid, window, cx);
                IpcResponse::ok(serde_json::json!({ "session_id": sid }))
            }
            IpcCommand::TeamPost(req) => {
                let q = req.team.trim();
                let Some(tid) = self
                    .team_runs
                    .iter()
                    .find(|r| r.id == q || r.id.starts_with(q))
                    .map(|r| r.id.clone())
                else {
                    return IpcResponse::err(format!("Team not found: {}", req.team));
                };
                let text = team::sanitize_board_text(&req.text);
                if text.is_empty() {
                    return IpcResponse::err("Board post is empty after sanitization");
                }
                let author: String = req
                    .author
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(48)
                    .collect();
                let kind: String = req
                    .kind
                    .unwrap_or_else(|| "note".to_string())
                    .trim()
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .take(24)
                    .collect();
                let now = crate::session_manager::now_epoch_ms() / 1000;
                if let Some(run) = self.team_runs.iter_mut().find(|r| r.id == tid) {
                    run.record_board(
                        if author.is_empty() {
                            "Agent".to_string()
                        } else {
                            author
                        },
                        if kind.is_empty() {
                            "note".to_string()
                        } else {
                            kind
                        },
                        text,
                        req.task_id,
                        now,
                    );
                    team::save_runs(&self.team_runs);
                    cx.notify();
                    return IpcResponse::ok(serde_json::json!({ "team_id": tid, "ok": true }));
                }
                IpcResponse::err("Team vanished")
            }
            IpcCommand::TeamAsk(req) => {
                let q = req.team.trim();
                let Some(tid) = self
                    .team_runs
                    .iter()
                    .find(|r| r.id == q || r.id.starts_with(q))
                    .map(|r| r.id.clone())
                else {
                    return IpcResponse::err(format!("Team not found: {}", req.team));
                };
                let question = team::sanitize_board_text(&req.question);
                let question: String = question.chars().take(500).collect();
                if question.trim().is_empty() {
                    return IpcResponse::err("Question is empty after sanitization");
                }
                let mut choices: Vec<String> = Vec::new();
                for raw in &req.choices {
                    let clean: String = team::sanitize_board_text(raw)
                        .replace(['\r', '\n'], " ")
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    let clean: String = clean.chars().take(80).collect();
                    if !clean.is_empty() && !choices.iter().any(|c| c == &clean) {
                        choices.push(clean);
                    }
                    if choices.len() >= 6 {
                        break;
                    }
                }
                if choices.is_empty() {
                    return IpcResponse::err("At least one decision choice is required");
                }
                let author: String = req
                    .author
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(48)
                    .collect();
                let author = if author.is_empty() {
                    "Agent".to_string()
                } else {
                    author
                };
                let Some(run) = self.team_runs.iter_mut().find(|r| r.id == tid) else {
                    return IpcResponse::err("Team vanished");
                };
                if !run.status.is_active() {
                    return IpcResponse::err(
                        "Team is not active; cannot create a decision question for a finished or stopped Team",
                    );
                }
                if run.pending_question.is_some() {
                    return IpcResponse::err(
                        "Team already has a pending decision question; wait for the user to answer it",
                    );
                }
                let now = crate::session_manager::now_epoch_ms() / 1000;
                let qid = uuid::Uuid::new_v4().to_string();
                let gate = team::TeamQuestion {
                    id: qid.clone(),
                    question: question.clone(),
                    choices: choices.clone(),
                    author: author.clone(),
                    task_id: req.task_id.clone(),
                    created_at: now,
                };
                run.pending_question = Some(gate.clone());
                run.status = team::TeamStatus::Waiting;
                run.awaiting_confirmation = false;
                run.acknowledged = false;
                run.notice = Some(team::question_notice(&gate));
                run.record_board(author, "question", question.clone(), req.task_id, now);
                team::save_runs(&self.team_runs);
                cx.notify();
                IpcResponse::ok(serde_json::json!({
                    "team_id": tid,
                    "question_id": qid,
                    "question": question,
                    "choices": choices,
                    "status": "waiting",
                    "next": "End your turn and wait; Breso will wake the target session with the user's answer."
                }))
            }
            IpcCommand::TeamAnswer(req) => {
                let q = req.team.trim();
                let Some(tid) = self
                    .team_runs
                    .iter()
                    .find(|r| r.id == q || r.id.starts_with(q))
                    .map(|r| r.id.clone())
                else {
                    return IpcResponse::err(format!("Team not found: {}", req.team));
                };
                let question_id = match req.question_id {
                    Some(qid) if !qid.trim().is_empty() => qid,
                    _ => match self
                        .team_runs
                        .iter()
                        .find(|r| r.id == tid)
                        .and_then(|r| r.pending_question.as_ref())
                        .map(|pending| pending.id.clone())
                    {
                        Some(qid) => qid,
                        None => {
                            return IpcResponse::err("Team has no pending decision question");
                        }
                    },
                };
                match self.answer_team_question_inner(&tid, &question_id, &req.answer, window, cx) {
                    Ok(()) => IpcResponse::ok(serde_json::json!({
                        "team_id": tid,
                        "question_id": question_id,
                        "answer": req.answer.trim(),
                        "status": "running",
                    })),
                    Err(e) => IpcResponse::err(e),
                }
            }
        }
    }

    pub fn set_sidebar_density(&mut self, density: &str, cx: &mut Context<Self>) {
        self.config.sidebar_density = density.to_string();
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn set_default_shell_override(&mut self, shell: Option<String>, cx: &mut Context<Self>) {
        self.config.default_shell_override = shell
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        self.save_config_now(cx);
        let msg = self
            .t(
                "Default shell updated for new tasks",
                "新任务默认 Shell 已更新",
            )
            .to_string();
        self.set_toast(msg, false, cx);
        cx.notify();
    }

    pub fn reprobe_environment(&mut self, cx: &mut Context<Self>) {
        let agents_for_probe = self.config.agents.clone();
        cx.spawn(async move |weak, cx| {
            let detected = cx
                .background_executor()
                .spawn(async move { env_probe::probe_environment(&agents_for_probe) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.env = detected;
                this.env_probe_done = true;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn add_custom_agent(&mut self, cx: &mut Context<Self>) {
        let name = self.agent_name_input.read(cx).text().trim().to_string();
        let command = self.agent_cmd_input.read(cx).text().trim().to_string();
        let args_raw = self.agent_args_input.read(cx).text().trim().to_string();
        let resume_raw = self.agent_resume_input.read(cx).text().trim().to_string();

        if name.is_empty() || command.is_empty() {
            let msg = self
                .t(
                    "Custom agent requires both a display name and command binary",
                    "自定义 Agent 需要填写名称与命令名",
                )
                .to_string();
            self.set_toast(msg, true, cx);
            return;
        }

        let base_slug: String = name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .trim_matches('-')
            .to_string();
        let base_slug = if base_slug.is_empty() {
            "custom-agent".to_string()
        } else {
            base_slug
        };
        let mut id = base_slug.clone();
        let mut suffix = 2usize;
        while self.config.agents.iter().any(|a| a.id == id) {
            id = format!("{base_slug}-{suffix}");
            suffix += 1;
        }

        let args: Vec<String> = args_raw.split_whitespace().map(str::to_string).collect();
        let resume_args: Vec<String> = resume_raw.split_whitespace().map(str::to_string).collect();

        let badge = Some(
            command
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(&command)
                .trim_end_matches(".exe")
                .to_string(),
        );

        let preset = AgentPreset {
            id,
            name: name.clone(),
            command,
            args,
            resume_args,
            popularity_rank: 50,
            default_proxy_mode: None,
            install_command: None,
            docs_url: None,
            custom_env: HashMap::new(),
            badge,
            accent_color: Some("#38bdf8".to_string()),
            hook_kind: self.agent_hook_kind.clone(),
            hidden: false,
            builtin: false,
        };

        // Insert before "shell" so interactive shell stays last
        if let Some(pos) = self.config.agents.iter().position(|a| a.id == "shell") {
            self.config.agents.insert(pos, preset);
        } else {
            self.config.agents.push(preset);
        }

        self.agent_name_input.update(cx, |i, cx| i.clear(cx));
        self.agent_cmd_input.update(cx, |i, cx| i.clear(cx));
        self.agent_args_input.update(cx, |i, cx| i.clear(cx));
        self.agent_resume_input.update(cx, |i, cx| i.clear(cx));
        self.agent_hook_kind = AgentHookKind::None;
        self.save_config_now(cx);
        self.reprobe_environment(cx);
        let msg = if self.config.language.is_zh() {
            format!("已添加自定义 Agent “{name}”")
        } else {
            format!("Added custom agent “{name}”")
        };
        self.set_toast(msg, false, cx);
        cx.notify();
    }

    pub fn toggle_agent_hidden(&mut self, agent_id: &str, cx: &mut Context<Self>) {
        if agent_id == "shell" {
            return;
        }
        if let Some(a) = self.config.agents.iter_mut().find(|a| a.id == agent_id) {
            a.hidden = !a.hidden;
        }
        self.save_config_now(cx);
        cx.notify();
    }

    pub fn delete_custom_agent(&mut self, agent_id: &str, cx: &mut Context<Self>) {
        let before = self.config.agents.len();
        self.config.agents.retain(|a| a.builtin || a.id != agent_id);
        if self.config.agents.len() != before {
            self.save_config_now(cx);
            self.reprobe_environment(cx);
            cx.notify();
        }
    }

    pub fn cycle_agent_hook_kind(&mut self, cx: &mut Context<Self>) {
        self.agent_hook_kind = match self.agent_hook_kind {
            AgentHookKind::None => AgentHookKind::ClaudeSettings,
            AgentHookKind::ClaudeSettings => AgentHookKind::CodexNotify,
            AgentHookKind::CodexNotify => AgentHookKind::OscOnly,
            AgentHookKind::OscOnly | AgentHookKind::Unknown => AgentHookKind::None,
        };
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
            tv.set_font_family(fam.clone(), cx);
            tv.set_font_size_silent(sz, cx);
            tv.set_line_spacing(ls, cx);
        });
        self.companion_terminal_view.update(cx, |tv, cx| {
            tv.set_theme(resolved, cx);
            tv.set_font_family(fam, cx);
            tv.set_font_size_silent(sz, cx);
            tv.set_line_spacing(ls, cx);
        });
        self.save_config_now(cx);
        let msg = self
            .t(
                "Synced appearance with local iTerm2 default profile",
                "已同步本机 iTerm2 默认外观配置",
            )
            .to_string();
        self.set_toast(msg, false, cx);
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
        let Some(info) = self.active_session_info() else {
            self.workspace_activity = WorkspaceFileActivity::default();
            self.workspace_activity_cwd.clear();
            self.remote_activity_notice = None;
            return;
        };
        let cwd = info.cwd.clone();
        let target = info.target.clone();
        let sid = info.id.clone();
        let pid = info.project_id.clone();
        let activity_key = target.display_location(&cwd);

        // Immediately clear stale activity from any previous project before async scan runs
        if self.workspace_activity_cwd != activity_key {
            self.workspace_activity = WorkspaceFileActivity::default();
            self.workspace_activity_cwd = activity_key.clone();
            self.remote_activity_notice = None;
        }

        if target.is_ssh() {
            let target_bg = target.clone();
            cx.spawn(async move |weak, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move { remote_ssh::read_remote_workspace_activity(&target_bg) })
                    .await;
                let _ = weak.update(cx, |this, cx| {
                    if this.active_session_id.as_deref() != Some(sid.as_str()) {
                        return;
                    }
                    match res {
                        Ok((branch, fresh)) => {
                            this.remote_activity_notice = None;
                            this.workspace_activity = fresh;
                            this.workspace_activity_cwd = activity_key;
                            if branch.is_some() {
                                this.project_branches.insert(pid.clone(), branch.clone());
                                this.sessions.update_git_branch(&sid, branch);
                            }
                        }
                        Err(_) => {
                            this.remote_activity_notice = Some(
                                this.t(
                                    "Remote SSH · Connect terminal first (or enable SSH key auth), then click ↻.",
                                    "远程 SSH · 请先连接终端（或配置 SSH 免密），再点击 ↻ 刷新。",
                                )
                                .to_string(),
                            );
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }

        let since = self.active_session_started_at();
        let cwd_bg = cwd.clone();
        cx.spawn(async move |weak, cx| {
            let (fresh, repo_status) = cx
                .background_executor()
                .spawn(async move {
                    let act = read_workspace_file_activity(&cwd_bg, since);
                    let st = if act.is_git_repo {
                        git_ops::read_git_repo_status(&cwd_bg)
                    } else {
                        GitRepoStatus::default()
                    };
                    (act, st)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.active_session_info().map(|s| s.cwd).as_deref() == Some(cwd.as_str()) {
                    this.remote_activity_notice = None;
                    this.workspace_activity = fresh;
                    if !repo_status.branch.is_empty() {
                        this.sessions
                            .update_git_branch(&sid, Some(repo_status.branch.clone()));
                    }
                    this.git_repo_status = repo_status;
                    this.workspace_activity_cwd = activity_key;
                    this.sync_commit_selection_for_cwd(&cwd);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn refresh_active_files_root(&mut self, cx: &mut Context<Self>) {
        if let Some(info) = self.active_session_info() {
            if info.target.is_ssh() {
                let target = info.target.clone();
                let root = info.cwd.clone();
                let root_bg = root.clone();
                cx.spawn(async move |weak, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { remote_ssh::list_remote_directory(&target, &root_bg) })
                        .await;
                    if let Ok(entries) = res {
                        let _ = weak.update(cx, |this, cx| {
                            this.dir_cache.insert(root, entries);
                            cx.notify();
                        });
                    }
                })
                .detach();
                return;
            }
        }

        let root = self.active_session_info().map(|s| s.cwd).or_else(|| {
            self.config
                .projects
                .iter()
                .find(|p| !p.target.is_ssh())
                .map(|p| p.path.clone())
        });
        if let Some(r) = root {
            let entries = list_directory(std::path::Path::new(&r));
            self.dir_cache.insert(r, entries);
            cx.notify();
        }
    }

    pub fn toggle_dir_expanded(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.expanded_dirs.contains(path) {
            self.expanded_dirs.remove(path);
            cx.notify();
            return;
        }
        self.expanded_dirs.insert(path.to_string());
        if !self.dir_cache.contains_key(path) {
            if let Some(target) = self
                .active_session_info()
                .map(|s| s.target)
                .filter(|t| t.is_ssh())
            {
                let path_owned = path.to_string();
                let path_bg = path_owned.clone();
                cx.spawn(async move |weak, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { remote_ssh::list_remote_directory(&target, &path_bg) })
                        .await;
                    if let Ok(entries) = res {
                        let _ = weak.update(cx, |this, cx| {
                            this.dir_cache.insert(path_owned, entries);
                            cx.notify();
                        });
                    }
                })
                .detach();
            } else {
                let entries = list_directory(std::path::Path::new(path));
                self.dir_cache.insert(path.to_string(), entries);
            }
        }
        cx.notify();
    }

    pub fn open_file_preview(&mut self, path: &str, cx: &mut Context<Self>) {
        self.open_file_preview_with_mode(path, true, cx);
    }

    pub fn open_file_preview_with_mode(
        &mut self,
        path: &str,
        initial_pretty: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self
            .active_session_info()
            .map(|s| s.target)
            .filter(|t| t.is_ssh())
        {
            let path_bg = path.to_string();
            cx.spawn(async move |weak, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move { remote_ssh::read_remote_file_preview(&target, &path_bg) })
                    .await;
                let _ = weak.update(cx, |this, cx| match res {
                    Ok(preview) => {
                        this.modal = ActiveModal::FilePreview {
                            preview,
                            pretty_mode: initial_pretty,
                        };
                        cx.notify();
                    }
                    Err(e) => {
                        this.set_toast(format!("Remote preview unavailable: {e}"), true, cx);
                    }
                });
            })
            .detach();
            return;
        }

        let target_path = std::path::Path::new(path);
        if !target_path.exists() {
            let msg = if self.config.language.is_zh() {
                format!("文件不存在: {path}")
            } else {
                format!("File not found: {path}")
            };
            self.set_toast(msg, true, cx);
            return;
        }
        if target_path.is_dir() {
            crate::artifacts::open_path_in_system(path);
            let name = target_path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path.to_string());
            let msg = if self.config.language.is_zh() {
                format!("已在系统中打开目录 {name}")
            } else {
                format!("Opened folder {name} in system")
            };
            self.set_toast(msg, false, cx);
            return;
        }

        match read_file_preview(target_path) {
            Ok(preview) => {
                self.modal = ActiveModal::FilePreview {
                    preview,
                    pretty_mode: initial_pretty,
                };
                cx.notify();
            }
            Err(e) if e.contains("Binary file") => {
                crate::artifacts::open_path_in_system(path);
                let name = target_path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.to_string());
                let msg = if self.config.language.is_zh() {
                    format!("已在系统默认应用中打开 {name}")
                } else {
                    format!("Opened {name} in default app")
                };
                self.set_toast(msg, false, cx);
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
        let Some(info) = self.active_session_info() else {
            return;
        };
        if info.target.is_ssh() {
            let target = info.target.clone();
            let rel = rel_path.to_string();
            let abs = abs_path.to_string();
            cx.spawn(async move |weak, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move {
                        remote_ssh::read_remote_git_file_diff(&target, &rel, &abs, kind)
                    })
                    .await;
                let _ = weak.update(cx, |this, cx| match res {
                    Ok(diff) => {
                        this.modal = ActiveModal::FileDiff(diff);
                        cx.notify();
                    }
                    Err(e) => {
                        this.set_toast(format!("Remote diff unavailable: {e}"), true, cx);
                    }
                });
            })
            .detach();
            return;
        }

        match read_git_file_diff(&info.cwd, rel_path, abs_path, kind) {
            Ok(diff) => {
                self.modal = ActiveModal::FileDiff(diff);
                cx.notify();
            }
            Err(e) if e.contains("Binary file") && std::path::Path::new(abs_path).exists() => {
                crate::artifacts::open_path_in_system(abs_path);
                let name = std::path::Path::new(abs_path)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| rel_path.to_string());
                let msg = if self.config.language.is_zh() {
                    format!("二进制文件已在系统默认应用中打开: {name}")
                } else {
                    format!("Opened binary file {name} in default app")
                };
                self.set_toast(msg, false, cx);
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
            let msg = self
                .t(
                    "Proxy profile requires both a name and upstream URL",
                    "代理配置需要填写名称与上游地址",
                )
                .to_string();
            self.set_toast(msg, true, cx);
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
        let msg = self.t("Proxy profile saved", "代理配置已保存").to_string();
        self.set_toast(msg, false, cx);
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
            let msg = self
                .t(
                    "Could not resolve proxy policy for probe",
                    "无法解析用于连通性测试的代理策略",
                )
                .to_string();
            self.set_toast(msg, true, cx);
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

    pub(crate) fn dismiss_team_pickers(&mut self, cx: &mut Context<Self>) -> bool {
        let any_open = self.workflow_picker_stage.is_some()
            || self.workflow_model_picker.is_some()
            || self.swarm_agent_picker
            || self.swarm_model_picker
            || self.swarm_role_picker.is_some()
            || self.swarm_role_model_picker.is_some();
        if any_open {
            self.workflow_picker_stage = None;
            self.workflow_model_picker = None;
            self.swarm_agent_picker = false;
            self.swarm_model_picker = false;
            self.swarm_role_picker = None;
            self.swarm_role_model_picker = None;
            cx.notify();
        }
        any_open
    }

    pub fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = ActiveModal::None;
        self.workflow_picker_stage = None;
        self.workflow_model_picker = None;
        self.swarm_agent_picker = false;
        self.swarm_model_picker = false;
        self.swarm_role_picker = None;
        self.swarm_role_model_picker = None;
        self.open_context_menu = None;
        self.proxy_menu_open = false;
        self.external_menu_open = false;
        self.git_branch_menu_open = false;
        self.git_more_menu_open = false;
        self.pending_discard = None;
        self.renaming_session_id = None;
        self.adding_group = false;
        let fh = if self.view_mode == WorkspaceViewMode::Terminal {
            self.terminal_view.read(cx).focus_handle(cx)
        } else {
            self.root_focus.clone()
        };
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

        let mut sessions: Vec<SessionInfo> = self.all_session_infos();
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
                    session: Box::new(s),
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
        let lang = self.config.language;
        match mode {
            ProxyMode::InheritShell => lang.t("Follow Terminal", "跟随终端").to_string(),
            ProxyMode::SyncSystem => {
                if let Some(u) = self.env.system_proxy.primary_upstream() {
                    format!("{} ({})", lang.t("System", "系统"), short_host(&u))
                } else {
                    lang.t("System Proxy", "系统代理").to_string()
                }
            }
            ProxyMode::Direct => lang.t("Direct", "直连").to_string(),
            ProxyMode::Custom { profile_id } => self
                .config
                .proxy_profiles
                .iter()
                .find(|p| &p.id == profile_id)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| lang.t("Custom Proxy", "自定义代理").to_string()),
        }
    }

    /// Returns session IDs ordered exactly as rendered top-to-bottom in the Sidebar
    /// (Pinned projects -> Ungrouped projects -> Grouped projects).
    pub fn visible_sidebar_session_ids(&self) -> Vec<String> {
        let all: Vec<SessionInfo> = self.all_session_infos();
        let mut by_project: HashMap<&str, Vec<&str>> = HashMap::new();
        for s in &all {
            by_project
                .entry(s.project_id.as_str())
                .or_default()
                .push(s.id.as_str());
        }

        let mut ordered = Vec::with_capacity(all.len());
        let mut seen: HashSet<&str> = HashSet::new();

        let mut push_project = |pid: &str| {
            if let Some(sids) = by_project.get(pid) {
                for sid in sids {
                    if seen.insert(*sid) {
                        ordered.push((*sid).to_string());
                    }
                }
            }
        };

        for p in self.config.projects.iter().filter(|p| p.pinned) {
            push_project(&p.id);
        }
        for p in self
            .config
            .projects
            .iter()
            .filter(|p| !p.pinned && p.group_id.is_none())
        {
            push_project(&p.id);
        }
        for g in &self.config.project_groups {
            for p in self
                .config
                .projects
                .iter()
                .filter(|p| !p.pinned && p.group_id.as_deref() == Some(g.id.as_str()))
            {
                push_project(&p.id);
            }
        }
        for s in &all {
            if seen.insert(s.id.as_str()) {
                ordered.push(s.id.clone());
            }
        }
        ordered
    }

    fn nav_session_status(&self, session_id: &str) -> Option<SessionStatus> {
        self.session_info_by_id(session_id)
            .map(|i| i.status)
            .or_else(|| {
                self.team_runs
                    .iter()
                    .find(|r| r.id == session_id)
                    .map(|r| self.team_session_info(r).status)
            })
    }

    pub fn jump_to_next_attention(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ordered = self.visible_sidebar_session_ids();
        let waiting: Vec<String> = ordered
            .into_iter()
            .filter(|id| self.nav_session_status(id) == Some(SessionStatus::Attention))
            .collect();
        if waiting.is_empty() {
            let msg = self
                .t("No tasks waiting for attention", "当前没有待处理的任务")
                .to_string();
            self.set_toast(msg, false, cx);
            return;
        }
        let target = if let Some(active_id) = self.active_session_id.as_deref() {
            if let Some(pos) = waiting.iter().position(|id| id == active_id) {
                waiting[(pos + 1) % waiting.len()].clone()
            } else {
                waiting[0].clone()
            }
        } else {
            waiting[0].clone()
        };
        self.select_session(&target, window, cx);
    }

    fn cycle_session(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let ordered = self.visible_sidebar_session_ids();
        if ordered.is_empty() {
            return;
        }
        let cur = self
            .active_session_id
            .as_deref()
            .and_then(|id| ordered.iter().position(|t| t == id))
            .unwrap_or(0);
        let len = ordered.len() as isize;
        let next = ((cur as isize + delta).rem_euclid(len)) as usize;
        let sid = ordered[next].clone();
        // Rapid keyboard cycling (`⌘[` / `⌘]`) previews dormant snapshots without mass-spawning PTYs;
        // clicking in the sidebar, clicking the terminal canvas, or typing resumes immediately.
        self.preview_session(&sid, window, cx);
    }

    fn handle_global_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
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
                || self.external_menu_open
                || self.git_branch_menu_open
                || self.git_more_menu_open
                || self.pending_discard.is_some()
                || self.renaming_session_id.is_some()
                || self.adding_group)
        {
            if !self.dismiss_team_pickers(cx) {
                self.close_modal(window, cx);
            }
            cx.stop_propagation();
            return;
        }

        // Cross-platform workspace modifier:
        // - macOS: Cmd (never collides with Ctrl terminal signals)
        // - Windows/Linux: Ctrl+Shift (plus Ctrl+, for Settings and Alt+1..9 for task jump),
        //   preserving naked Ctrl+C/W/P/F/B/T for the shell and CLI agents.
        let mac_cmd = platform::IS_MACOS
            && ks.modifiers.platform
            && !ks.modifiers.control
            && !ks.modifiers.alt;
        let non_mac_ws = !platform::IS_MACOS
            && ks.modifiers.control
            && ks.modifiers.shift
            && !ks.modifiers.alt
            && !ks.modifiers.platform;
        let non_mac_settings = !platform::IS_MACOS
            && ks.modifiers.control
            && !ks.modifiers.shift
            && !ks.modifiers.alt
            && !ks.modifiers.platform
            && key == ",";
        let non_mac_alt_digit = !platform::IS_MACOS
            && ks.modifiers.alt
            && !ks.modifiers.control
            && !ks.modifiers.shift
            && !ks.modifiers.platform
            && matches!(key, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9");

        // Fleet keyboard navigation (Mission Control / Waiting Inbox): plain keys without modifiers,
        // only while focus is on the workspace/terminal (never while typing in a text field).
        if matches!(self.modal, ActiveModal::None)
            && self.view_mode != WorkspaceViewMode::Terminal
            && self.root_or_terminal_focused(window, cx)
            && !ks.modifiers.platform
            && !ks.modifiers.control
            && !ks.modifiers.alt
            && !ks.modifiers.shift
        {
            let is_nav_key = matches!(
                key,
                "down" | "j" | "right" | "l" | "up" | "k" | "left" | "h"
            );
            if self.peek_session_id.is_some() {
                match key {
                    "escape" | "space" | "p" => {
                        self.peek_session_id = None;
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                    "enter" => {
                        if let Some(id) = self.peek_session_id.clone() {
                            self.select_session(&id, window, cx);
                        }
                        cx.stop_propagation();
                        return;
                    }
                    "d" => {
                        if let Some(id) = self.peek_session_id.clone() {
                            self.peek_session_id = None;
                            self.dismiss_session_attention(&id, cx);
                        }
                        cx.stop_propagation();
                        return;
                    }
                    _ if is_nav_key => {
                        let ids = self.visible_mission_session_ids();
                        if !ids.is_empty() {
                            let forward = matches!(key, "down" | "j" | "right" | "l");
                            let cur = self
                                .peek_session_id
                                .as_deref()
                                .and_then(|id| ids.iter().position(|x| x == id));
                            let next = match cur {
                                Some(i) if forward => (i + 1) % ids.len(),
                                Some(i) => (i + ids.len() - 1) % ids.len(),
                                None if forward => 0,
                                None => ids.len() - 1,
                            };
                            self.peek_session_id = Some(ids[next].clone());
                            self.mission_focus_id = Some(ids[next].clone());
                            cx.notify();
                        }
                        cx.stop_propagation();
                        return;
                    }
                    _ => {}
                }
            }
            if is_nav_key {
                let ids = self.visible_mission_session_ids();
                if !ids.is_empty() {
                    let forward = matches!(key, "down" | "j" | "right" | "l");
                    let cur = self
                        .mission_focus_id
                        .as_deref()
                        .and_then(|id| ids.iter().position(|x| x == id));
                    let next = match cur {
                        Some(i) if forward => (i + 1) % ids.len(),
                        Some(i) => (i + ids.len() - 1) % ids.len(),
                        None if forward => 0,
                        None => ids.len() - 1,
                    };
                    self.mission_focus_id = Some(ids[next].clone());
                    cx.notify();
                }
                cx.stop_propagation();
                return;
            }
            let focused_id = {
                let ids = self.visible_mission_session_ids();
                match self
                    .mission_focus_id
                    .clone()
                    .filter(|id| ids.iter().any(|x| x == id))
                {
                    Some(id) => Some(id),
                    None => {
                        let first = ids.first().cloned();
                        if let Some(ref id) = first {
                            self.mission_focus_id = Some(id.clone());
                            cx.notify();
                        }
                        first
                    }
                }
            };
            match key {
                "enter" | "space" => {
                    if let Some(id) = focused_id {
                        if key == "enter" {
                            self.select_session(&id, window, cx);
                        } else {
                            self.mission_focus_id = Some(id.clone());
                            self.peek_session_id = Some(id);
                            cx.notify();
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                "x" => {
                    if let Some(id) = focused_id {
                        self.toggle_mission_selection(&id, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "b" => {
                    self.open_broadcast_modal(window, cx);
                    cx.stop_propagation();
                    return;
                }
                "d" => {
                    if let Some(id) = focused_id {
                        self.dismiss_session_attention(&id, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "s" if self.view_mode == WorkspaceViewMode::MissionControl => {
                    self.mission_sort = match self.mission_sort {
                        MissionSort::Status => MissionSort::Project,
                        MissionSort::Project => MissionSort::Status,
                    };
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "escape" if !self.mission_selected_ids.is_empty() => {
                    self.mission_selected_ids.clear();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        // Escape returns from Mission Control / Waiting Inbox back to Terminal
        if matches!(self.modal, ActiveModal::None)
            && self.view_mode != WorkspaceViewMode::Terminal
            && key == "escape"
            && self.root_or_terminal_focused(window, cx)
        {
            self.switch_view_mode(WorkspaceViewMode::Terminal, window, cx);
            cx.stop_propagation();
            return;
        }

        if !mac_cmd && !non_mac_ws && !non_mac_settings && !non_mac_alt_digit {
            return;
        }

        // While a modal is open, only allow W (Cmd+W / Ctrl+Shift+W) to dismiss it
        if !matches!(self.modal, ActiveModal::None) {
            if key == "w" && ((mac_cmd && !ks.modifiers.shift) || non_mac_ws) {
                self.close_modal(window, cx);
                cx.stop_propagation();
            }
            return;
        }

        if non_mac_settings {
            self.modal = ActiveModal::Settings {
                tab: SettingsTab::Appearance,
            };
            cx.notify();
            cx.stop_propagation();
            return;
        }

        if non_mac_alt_digit {
            if let Ok(n) = key.parse::<usize>() {
                let ordered = self.visible_sidebar_session_ids();
                if let Some(sid) = ordered.get(n - 1).cloned() {
                    self.select_session(&sid, window, cx);
                }
            }
            cx.stop_propagation();
            return;
        }

        // Cmd+Shift+M (macOS) / Ctrl+Shift+M (Windows/Linux): Toggle Mission Control Bento Grid.
        // From a terminal opened via the wall/inbox, returns to that previous fleet view.
        if key == "m" && ks.modifiers.shift {
            if self.view_mode == WorkspaceViewMode::Terminal {
                self.view_mode = self
                    .return_view
                    .take()
                    .unwrap_or(WorkspaceViewMode::MissionControl);
                self.peek_session_id = None;
                self.ensure_mission_focus_visible(cx);
                let fh = self.root_focus.clone();
                fh.focus(window, cx);
                cx.notify();
            } else {
                self.switch_view_mode(WorkspaceViewMode::Terminal, window, cx);
            }
            cx.stop_propagation();
            return;
        }

        // Cmd+Shift+A (macOS) / Ctrl+Shift+A (Windows/Linux): Jump to next waiting task
        if key == "a" && ks.modifiers.shift {
            self.jump_to_next_attention(window, cx);
            cx.stop_propagation();
            return;
        }

        // Cmd+Shift+G (macOS) / Ctrl+Shift+G (Windows/Linux): Previous terminal search match
        if key == "g" && ks.modifiers.shift {
            self.terminal_view
                .update(cx, |tv, cx| tv.search_step(false, cx));
            cx.stop_propagation();
            return;
        }

        // Cmd+Shift+\ (macOS) / Ctrl+Shift+J (Windows/Linux): Toggle in-task companion shell split
        if (mac_cmd && ks.modifiers.shift && key == "\\") || (non_mac_ws && key == "j") {
            self.toggle_companion_shell(window, cx);
            cx.stop_propagation();
            return;
        }

        // On macOS, ignore Cmd+Shift+<letter> for single-key Cmd shortcuts unless matched above
        if mac_cmd && ks.modifiers.shift {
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
            "g" => {
                self.terminal_view
                    .update(cx, |tv, cx| tv.search_step(true, cx));
                cx.stop_propagation();
            }
            "d" if mac_cmd => {
                self.toggle_companion_shell(window, cx);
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
                if let Some(sid) = self.active_session_id.clone() {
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
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" if mac_cmd => {
                if let Ok(n) = key.parse::<usize>() {
                    let ordered = self.visible_sidebar_session_ids();
                    if let Some(sid) = ordered.get(n - 1).cloned() {
                        self.select_session(&sid, window, cx);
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
        session: Box<SessionInfo>,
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
        self.window_is_active = window.is_window_active();
        let lang = self.config.language;
        let chrome = self.chrome();
        let mut root = div()
            .relative()
            .flex()
            .flex_row()
            .size_full()
            .bg(chrome.app_bg)
            .text_color(chrome.text_primary)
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
                cx.listener(|this, _, window, cx| {
                    if this.renaming_session_id.is_some() {
                        let val = this.rename_input.read(cx).text().to_string();
                        this.commit_rename(&val, window, cx);
                    }
                    if this.open_context_menu.is_some()
                        || this.proxy_menu_open
                        || this.external_menu_open
                        || this.git_branch_menu_open
                        || this.git_more_menu_open
                        || this.adding_group
                    {
                        this.open_context_menu = None;
                        this.proxy_menu_open = false;
                        this.external_menu_open = false;
                        this.git_branch_menu_open = false;
                        this.git_more_menu_open = false;
                        this.adding_group = false;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                if this.right_panel_resizing {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.right_panel_resizing = false;
                        cx.notify();
                        return;
                    }
                    let win_w: f32 = window.viewport_size().width.into();
                    let cur_x: f32 = ev.position.x.into();
                    let next_w = (win_w - cur_x).clamp(260.0, 560.0);
                    if (this.right_panel_width - next_w).abs() >= 1.0 {
                        this.right_panel_width = next_w;
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _w, cx| {
                    if this.right_panel_resizing {
                        this.right_panel_resizing = false;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _w, cx| {
                    if this.open_context_menu.is_some()
                        || this.proxy_menu_open
                        || this.external_menu_open
                        || this.git_branch_menu_open
                        || this.git_more_menu_open
                    {
                        this.open_context_menu = None;
                        this.proxy_menu_open = false;
                        this.external_menu_open = false;
                        this.git_branch_menu_open = false;
                        this.git_more_menu_open = false;
                        cx.notify();
                    }
                }),
            );

        // Far-left 48px Icon Rail (Workspace / Mission Control / Waiting Inbox / Utilities)
        root = root.child(self.render_left_rail(chrome, cx));

        if self.sidebar_open {
            root = root.child(self.render_sidebar(window, cx));
        }

        // Main center workspace pane (Topbar + Floating Rounded Stage with Terminal / Mission Control / Welcome + Companion Shell)
        let active_stage_status = self.active_session_info().map(|s| s.status);
        let tokens = chrome.status_tokens();
        let stage_top_glow = match (self.view_mode, active_stage_status.as_ref()) {
            (WorkspaceViewMode::Terminal, Some(SessionStatus::Attention)) => Some(tokens.attention),
            (WorkspaceViewMode::Terminal, Some(SessionStatus::Running)) => Some(tokens.running),
            _ => None,
        };
        let stage_border = match (self.view_mode, active_stage_status.as_ref()) {
            (WorkspaceViewMode::Terminal, Some(SessionStatus::Attention)) => {
                tokens.attention_border
            }
            _ => chrome.rim_light,
        };

        let mut stage = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .mx(px(6.0))
            .mb(px(6.0))
            .rounded(px(12.0))
            .bg(chrome.stage_bg)
            .border_1()
            .border_color(stage_border)
            .shadow_md()
            .flex()
            .flex_col()
            .overflow_hidden();

        if let Some(glow_col) = stage_top_glow {
            stage = stage.child(div().flex_shrink_0().h(px(1.5)).w_full().bg(glow_col));
        }

        let viewport_w: f32 = window.viewport_size().width.into();
        let stage_width = (viewport_w
            - 48.0
            - if self.sidebar_open { 262.0 } else { 0.0 }
            - if self.right_panel_open {
                self.right_panel_width
            } else {
                0.0
            }
            - 12.0)
            .max(0.0);
        match self.view_mode {
            WorkspaceViewMode::MissionControl => {
                stage = stage.child(self.render_mission_control(false, stage_width, chrome, cx));
            }
            WorkspaceViewMode::WaitingInbox => {
                stage = stage.child(self.render_mission_control(true, stage_width, chrome, cx));
            }
            WorkspaceViewMode::Terminal => {
                let active_team = self
                    .active_session_id
                    .as_deref()
                    .and_then(|sid| self.team_runs.iter().find(|r| r.id == sid).cloned());
                if let Some(run) = active_team {
                    stage = stage.child(self.render_team_detail(&run, stage_width, chrome, cx));
                } else if self.active_session_id.is_some() {
                    stage = stage.child(self.terminal_view.clone());
                } else {
                    stage = stage.child(self.render_welcome_bento(chrome, cx));
                }
            }
        }

        if self.view_mode == WorkspaceViewMode::Terminal && self.is_active_companion_open() {
            let active_info = self.active_session_info();
            let comp_loc = active_info
                .as_ref()
                .map(|s| {
                    if let Some(ref br) = s.worktree_branch {
                        format!("⑂ {br}")
                    } else {
                        s.target.display_location(&s.cwd)
                    }
                })
                .unwrap_or_default();
            let comp_header = div()
                .flex_shrink_0()
                .h(px(28.0))
                .px_3()
                .bg(chrome.surface)
                .border_t_1()
                .border_b_1()
                .border_color(chrome.border)
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .min_w_0()
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette::accent())
                                .child(lang.t("Companion Shell", "伴随终端")),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(palette::text_muted())
                                .truncate()
                                .child(comp_loc),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .px_1p5()
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .text_color(palette::text_muted())
                                .hover(|s| s.bg(palette::surface_hover()))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _w, cx| {
                                        this.adjust_companion_height(-50.0, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child("−"),
                        )
                        .child(
                            div()
                                .px_1p5()
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .text_color(palette::text_muted())
                                .hover(|s| s.bg(palette::surface_hover()))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _w, cx| {
                                        this.adjust_companion_height(50.0, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child("+"),
                        )
                        .child(
                            div()
                                .px_1p5()
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .text_size(px(10.5))
                                .text_color(palette::text_muted())
                                .hover(|s| s.bg(palette::surface_hover()))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.toggle_companion_shell(window, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child("▾"),
                        )
                        .child(
                            div()
                                .px_1p5()
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .text_size(px(10.5))
                                .text_color(palette::status_danger())
                                .hover(|s| s.bg(palette::surface_hover()))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.close_companion_shell(window, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child("✕"),
                        ),
                );
            stage = stage.child(
                div()
                    .flex_shrink_0()
                    .h(px(self.companion_height))
                    .w_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(comp_header)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(self.companion_terminal_view.clone()),
                    ),
            );
        }

        let center_col = div()
            .flex_1()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .bg(chrome.app_bg)
            .overflow_hidden()
            .child(self.render_topbar(window, cx))
            .child(stage);

        root = root.child(center_col);

        // Optional right-hand structured Artifacts & Files drawer (⌘\)
        if self.right_panel_open {
            root = root.child(self.render_right_panel(window, cx));
        }

        // Sleek bottom-center floating pill Toast (click to dismiss)
        if let Some((ref msg, is_err, _)) = self.toast {
            let dot = if is_err {
                palette::status_danger()
            } else {
                chrome.accent
            };
            let border = if is_err {
                palette::status_danger()
            } else {
                chrome.border_strong
            };
            root = root.child(
                div()
                    .absolute()
                    .bottom(px(58.0))
                    .left(px(0.0))
                    .right(px(0.0))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .max_w(px(460.0))
                            .px_3p5()
                            .py(px(7.0))
                            .rounded(px(99.0))
                            .bg(chrome.surface_raised)
                            .border_1()
                            .border_color(border)
                            .shadow_lg()
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_2()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _w, cx| {
                                    this.toast = None;
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child(div().w(px(7.0)).h(px(7.0)).rounded(px(99.0)).bg(dot))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(chrome.text_primary)
                                    .truncate()
                                    .child(msg.clone()),
                            ),
                    ),
            );
        }

        // Root-level floating sidebar context menu (outside sidebar scroll & clip masks)
        if let Some(menu_el) = self.render_floating_context_menu(window, cx) {
            root = root.child(deferred(menu_el).with_priority(5));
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
        ExternalTerminalKind::WindowsTerminal => "Windows Terminal",
        ExternalTerminalKind::PowerShell => "PowerShell",
        ExternalTerminalKind::Wsl => "WSL",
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

pub(crate) fn reorder_project_in_vec(
    projects: &mut Vec<Project>,
    source_id: &str,
    target_id: &str,
) -> bool {
    if source_id == target_id {
        return false;
    }
    let Some(src_idx) = projects.iter().position(|p| p.id == source_id) else {
        return false;
    };
    let Some(orig_dst_idx) = projects.iter().position(|p| p.id == target_id) else {
        return false;
    };
    let target_pinned = projects[orig_dst_idx].pinned;
    let target_group = if target_pinned {
        None
    } else {
        projects[orig_dst_idx].group_id.clone()
    };
    let same_bucket =
        projects[src_idx].pinned == target_pinned && projects[src_idx].group_id == target_group;

    let mut item = projects.remove(src_idx);
    let Some(dst_idx) = projects.iter().position(|p| p.id == target_id) else {
        projects.push(item);
        return false;
    };
    item.pinned = target_pinned;
    item.group_id = target_group;

    // Moving downward within the same visual bucket inserts AFTER the target so dragging
    // item i onto item i+1 actually swaps them and dragging onto the last item moves to end.
    let insert_idx = if same_bucket && src_idx < orig_dst_idx {
        dst_idx + 1
    } else {
        dst_idx
    };
    projects.insert(insert_idx, item);
    true
}

pub(crate) fn move_project_to_bucket_edge_in_vec(
    projects: &mut Vec<Project>,
    source_id: &str,
    pinned: bool,
    group_id: Option<String>,
    at_end: bool,
) -> bool {
    let Some(src_idx) = projects.iter().position(|p| p.id == source_id) else {
        return false;
    };
    let mut item = projects.remove(src_idx);
    item.pinned = pinned;
    item.group_id = if pinned { None } else { group_id };
    if at_end {
        projects.push(item);
    } else {
        projects.insert(0, item);
    }
    true
}

pub(crate) fn move_project_relative_in_vec(
    projects: &mut Vec<Project>,
    project_id: &str,
    delta: isize,
) -> bool {
    let Some(idx) = projects.iter().position(|p| p.id == project_id) else {
        return false;
    };
    let pinned = projects[idx].pinned;
    let group_id = projects[idx].group_id.clone();
    let bucket_indices: Vec<usize> = projects
        .iter()
        .enumerate()
        .filter(|(_, p)| p.pinned == pinned && p.group_id == group_id)
        .map(|(i, _)| i)
        .collect();
    let Some(pos) = bucket_indices.iter().position(|&i| i == idx) else {
        return false;
    };
    let next_pos = if delta < 0 {
        pos.saturating_sub(delta.unsigned_abs())
    } else {
        (pos + delta as usize).min(bucket_indices.len().saturating_sub(1))
    };
    if next_pos == pos {
        return false;
    }
    let target_id = projects[bucket_indices[next_pos]].id.clone();
    reorder_project_in_vec(projects, project_id, &target_id)
}

pub(crate) fn reorder_tasks_in_vec(
    tasks: &mut Vec<PersistedTask>,
    source_session_id: &str,
    target_project_id: &str,
    target_session_id: Option<&str>,
) -> Option<bool> {
    if target_session_id == Some(source_session_id) {
        return None;
    }
    let src_idx = tasks.iter().position(|t| t.id == source_session_id)?;
    let orig_dst_idx = target_session_id.and_then(|tid| tasks.iter().position(|t| t.id == tid));
    let changed_project = tasks[src_idx].project_id != target_project_id;
    let same_project = !changed_project;

    let mut task = tasks.remove(src_idx);
    task.project_id = target_project_id.to_string();

    if let Some(tid) = target_session_id {
        if let Some(dst_idx) = tasks.iter().position(|t| t.id == tid) {
            let insert_idx = if same_project && orig_dst_idx.is_some_and(|orig| src_idx < orig) {
                dst_idx + 1
            } else {
                dst_idx
            };
            tasks.insert(insert_idx, task);
        } else {
            tasks.insert(0, task);
        }
    } else {
        tasks.insert(0, task);
    }
    Some(changed_project)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_proj(id: &str, pinned: bool, group_id: Option<&str>) -> Project {
        Project {
            id: id.to_string(),
            name: id.to_string(),
            path: format!("/tmp/{id}"),
            target: WorkspaceTarget::Local,
            default_agent_id: None,
            proxy_override: None,
            created_at: 0,
            pinned,
            group_id: group_id.map(str::to_string),
            collapsed: false,
        }
    }

    fn mk_task(id: &str, project_id: &str) -> PersistedTask {
        PersistedTask {
            id: id.to_string(),
            project_id: project_id.to_string(),
            agent_id: "agy".to_string(),
            agent_name: "Antigravity".to_string(),
            title: id.to_string(),
            custom_title: false,
            cwd: format!("/tmp/{project_id}"),
            target: WorkspaceTarget::Local,
            worktree_path: None,
            worktree_branch: None,
            pinned_cwd: None,
            proxy_mode: ProxyMode::default(),
            created_at: 0,
            last_active_at: 0,
        }
    }

    #[test]
    fn reorder_project_handles_downward_and_upward_adjacent_swaps() {
        let mut projects = vec![
            mk_proj("a", false, None),
            mk_proj("b", false, None),
            mk_proj("c", false, None),
        ];

        assert!(reorder_project_in_vec(&mut projects, "a", "b"));
        let ids: Vec<&str> = projects.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["b", "a", "c"]);

        assert!(reorder_project_in_vec(&mut projects, "b", "c"));
        let ids: Vec<&str> = projects.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "c", "b"]);

        assert!(reorder_project_in_vec(&mut projects, "b", "a"));
        let ids: Vec<&str> = projects.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["b", "a", "c"]);
    }

    #[test]
    fn reorder_project_adopts_target_bucket_and_relative_move_stays_in_bucket() {
        let mut projects = vec![
            mk_proj("p1", true, None),
            mk_proj("u1", false, None),
            mk_proj("g1", false, Some("grp")),
            mk_proj("u2", false, None),
        ];

        assert!(move_project_relative_in_vec(&mut projects, "u1", 1));
        let ungrouped: Vec<&str> = projects
            .iter()
            .filter(|p| !p.pinned && p.group_id.is_none())
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(ungrouped, vec!["u2", "u1"]);

        assert!(reorder_project_in_vec(&mut projects, "u1", "p1"));
        let u1 = projects.iter().find(|p| p.id == "u1").unwrap();
        assert!(u1.pinned);
        assert!(u1.group_id.is_none());
    }

    #[test]
    fn reorder_tasks_handles_two_item_swap_downward_and_cross_project_move() {
        let mut tasks = vec![
            mk_task("t1", "p1"),
            mk_task("t2", "p1"),
            mk_task("t3", "p2"),
        ];

        // Dragging t1 onto adjacent t2 below it must swap them
        assert_eq!(
            reorder_tasks_in_vec(&mut tasks, "t1", "p1", Some("t2")),
            Some(false)
        );
        let p1_ids: Vec<&str> = tasks
            .iter()
            .filter(|t| t.project_id == "p1")
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(p1_ids, vec!["t2", "t1"]);

        // Dragging t1 upward onto t2 swaps back
        assert_eq!(
            reorder_tasks_in_vec(&mut tasks, "t1", "p1", Some("t2")),
            Some(false)
        );
        let p1_ids: Vec<&str> = tasks
            .iter()
            .filter(|t| t.project_id == "p1")
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(p1_ids, vec!["t1", "t2"]);

        // Cross-project drag onto another project's task moves and inserts before it
        assert_eq!(
            reorder_tasks_in_vec(&mut tasks, "t1", "p2", Some("t3")),
            Some(true)
        );
        let p2_ids: Vec<&str> = tasks
            .iter()
            .filter(|t| t.project_id == "p2")
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(p2_ids, vec!["t1", "t3"]);
    }

    #[test]
    fn ui_language_defaults_to_english_and_roundtrips_zh_cn() {
        let cfg: AppConfig = serde_json::from_str("{}").expect("empty json parses");
        assert_eq!(cfg.language, UiLanguage::En);
        assert_eq!(cfg.language.t("Settings", "设置"), "Settings");

        let zh_cfg: AppConfig =
            serde_json::from_str(r#"{"language":"zh-CN"}"#).expect("zh-CN parses");
        assert_eq!(zh_cfg.language, UiLanguage::ZhCn);
        assert_eq!(zh_cfg.language.t("Settings", "设置"), "设置");

        let alias_cfg: AppConfig =
            serde_json::from_str(r#"{"language":"zh"}"#).expect("zh alias parses");
        assert_eq!(alias_cfg.language, UiLanguage::ZhCn);
    }

    #[test]
    fn resume_action_plan_preserves_history_for_route_restart() {
        assert_eq!(resume_action_plan(ResumeMode::WakeOnly, true), None);
        assert_eq!(resume_action_plan(ResumeMode::WakeOnly, false), Some(true));
        assert_eq!(
            resume_action_plan(ResumeMode::RestartResume, true),
            Some(true)
        );
        assert_eq!(
            resume_action_plan(ResumeMode::RestartResume, false),
            Some(true)
        );
        assert_eq!(
            resume_action_plan(ResumeMode::RestartFresh, true),
            Some(false)
        );
        assert_eq!(
            resume_action_plan(ResumeMode::RestartFresh, false),
            Some(false)
        );
    }
}
