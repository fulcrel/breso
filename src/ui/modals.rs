use crate::artifacts::{
    is_safe_http_url, open_path_in_system, open_url_in_browser, parse_file_uri, reveal_in_finder,
    ChangeKind, DiffLineKind, FileDiffPreview, FilePreview,
};
use crate::local_preview::{is_browser_previewable_path, open_local_html_preview};
use crate::models::{
    AgentHookKind, AppSkin, ExternalTerminalKind, LaunchMode, ProxyMode, RemoteTransportKind,
    SessionStatus, UiLanguage,
};
use crate::platform;
use crate::pty_shell::FolderHistoryState;
use crate::remote_control::RemoteServerPhase;
use crate::themes;
use crate::ui::code_highlight::{
    format_json_pretty, highlight_code_line, parse_markdown_blocks, CodeLanguage, MdBlock, MdInline,
};
use crate::ui::icons::{icon, IconKind};
use crate::ui::workspace::{
    external_kind_label, ActiveModal, BresoWorkspace, QuickSwitchItem, RemoteAgentProbeState,
    SettingsTab,
};
use crate::ui::{agent_badge_colors_with_accent, file_type_color, palette, ThemeChrome};
use gpui::{
    div, prelude::*, px, AnyElement, ClipboardItem, Context, Focusable, FontWeight, IntoElement,
    MouseButton, Pixels, Window,
};
use std::collections::HashMap;

impl BresoWorkspace {
    pub(crate) fn render_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let vp = window.viewport_size();
        let max_w = (vp.width - px(36.0)).max(px(320.0));
        let max_h = (vp.height - px(36.0)).max(px(260.0));

        let card: AnyElement = match self.modal.clone() {
            ActiveModal::None => return None,
            ActiveModal::NewTask {
                project_id,
                launch_mode,
                folder_history,
                is_git_repo,
                use_worktree,
            } => self
                .render_new_task_modal(
                    &project_id,
                    launch_mode,
                    &folder_history,
                    is_git_repo,
                    use_worktree,
                    max_w,
                    max_h,
                    window,
                    cx,
                )
                .into_any_element(),
            ActiveModal::AddSshProject {
                editing_project_id,
                use_tmux,
                forward_proxy,
                has_saved_password,
            } => self
                .render_add_ssh_modal(
                    editing_project_id.as_deref(),
                    use_tmux,
                    forward_proxy,
                    has_saved_password,
                    max_w,
                    max_h,
                    cx,
                )
                .into_any_element(),
            ActiveModal::QuickSwitcher { selected_idx } => self
                .render_quick_switcher_modal(selected_idx, max_w, max_h, window, cx)
                .into_any_element(),
            ActiveModal::Settings { tab } => self
                .render_settings_modal(tab, max_w, max_h, window, cx)
                .into_any_element(),
            ActiveModal::ConfirmClose {
                session_id,
                title,
                is_running,
                worktree_path,
                worktree_branch,
                worktree_dirty,
            } => self
                .render_confirm_close_modal(
                    &session_id,
                    &title,
                    is_running,
                    worktree_path.as_deref(),
                    worktree_branch.as_deref(),
                    worktree_dirty,
                    max_w,
                    max_h,
                    cx,
                )
                .into_any_element(),
            ActiveModal::ConfirmRemoveProject {
                project_id,
                name,
                session_count,
                is_ssh,
            } => self
                .render_confirm_remove_project_modal(
                    &project_id,
                    &name,
                    session_count,
                    is_ssh,
                    max_w,
                    max_h,
                    cx,
                )
                .into_any_element(),
            ActiveModal::FilePreview {
                preview,
                pretty_mode,
            } => self
                .render_file_preview_modal(&preview, pretty_mode, max_w, max_h, cx)
                .into_any_element(),
            ActiveModal::FileDiff(diff) => self
                .render_file_diff_modal(&diff, max_w, max_h, cx)
                .into_any_element(),
            ActiveModal::RemoteControl => self
                .render_remote_control_modal(max_w, max_h, cx)
                .into_any_element(),
            ActiveModal::Broadcast { targets } => self
                .render_broadcast_modal(&targets, max_w, max_h, cx)
                .into_any_element(),
        };

        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .bg(palette::modal_backdrop())
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.close_modal(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(card)
                .into_any_element(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_new_task_modal(
        &self,
        project_id: &str,
        launch_mode: LaunchMode,
        folder_history: &HashMap<String, FolderHistoryState>,
        is_git_repo: bool,
        use_worktree: bool,
        max_w: Pixels,
        max_h: Pixels,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let chrome = self.chrome();
        let project_opt = self.config.projects.iter().find(|p| p.id == project_id);
        let project_name = project_opt
            .map(|p| p.name.clone())
            .unwrap_or_else(|| lang.t("Project", "项目").to_string());
        let is_ssh_project = project_opt.is_some_and(|p| p.target.is_ssh());
        let ssh_location = project_opt
            .filter(|p| p.target.is_ssh())
            .map(|p| p.target.display_location(&p.path));

        let remote_probe = if is_ssh_project {
            self.remote_agent_probes.get(project_id)
        } else {
            None
        };
        let detected_for_project = if is_ssh_project {
            match remote_probe {
                Some(RemoteAgentProbeState::Detected(list)) => Some(list.as_slice()),
                _ => None,
            }
        } else {
            Some(self.env.detected_agents.as_slice())
        };

        let mut installed = Vec::new();
        let mut missing = Vec::new();
        for agent in &self.config.agents {
            if agent.hidden {
                continue;
            }
            let avail = agent.id == "shell"
                || detected_for_project.is_none_or(|list| {
                    list.iter()
                        .find(|d| d.id == agent.id)
                        .map(|d| d.available)
                        .unwrap_or(false)
                });
            if avail {
                installed.push(agent.clone());
            } else {
                missing.push(agent.clone());
            }
        }

        let team_kind = if is_ssh_project {
            None
        } else {
            self.new_task_team_kind
        };

        let pid_m1 = project_id.to_string();
        let pid_m3 = project_id.to_string();
        let pid_wt = project_id.to_string();
        let mode_wt = launch_mode.clone();
        let fh_m1 = folder_history.clone();
        let fh_m3 = folder_history.clone();
        let fh_wt = folder_history.clone();

        let mut card = div()
            .w(px(580.0))
            .max_w(max_w)
            .max_h(max_h.min(px(700.0)))
            .p_4()
            .rounded(px(12.0))
            .bg(palette::modal_bg())
            .border_1()
            .border_color(palette::border_strong())
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _w, cx| {
                    this.dismiss_team_pickers(cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::text_primary())
                                    .child(lang.t("New Task", "新建任务")),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .bg(palette::surface())
                                    .border_1()
                                    .border_color(palette::border())
                                    .text_size(px(10.5))
                                    .text_color(palette::text_secondary())
                                    .child(project_name),
                            )
                            .when_some(ssh_location, |d, loc| {
                                d.child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(palette::ssh_cyan_soft())
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(palette::ssh_cyan())
                                        .max_w(px(180.0))
                                        .truncate()
                                        .child(format!("SSH · {loc}")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(palette::text_muted())
                            .hover(|s| s.bg(palette::surface_hover()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.close_modal(window, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child("✕"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .flex_shrink_0()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::text_muted())
                            .child(if team_kind.is_some() {
                                lang.t("GOAL", "任务目标")
                            } else {
                                lang.t("TITLE / GOAL", "标题 / 目标")
                            }),
                    )
                    .child(self.new_task_title_input.clone()),
            );

        // Type selector: Agent | Workflow | Swarm. Team templates live inside New Task instead of
        // opening a second nested modal.
        if !is_ssh_project {
            let mut tabs = div()
                .flex()
                .items_stretch()
                .gap_2()
                .w_full()
                .flex_shrink_0();
            let agent_active = team_kind.is_none();
            tabs = tabs.child(
                div()
                    .flex_1()
                    .px_3()
                    .py_2()
                    .rounded(px(8.0))
                    .bg(if agent_active {
                        palette::accent_soft()
                    } else {
                        palette::surface()
                    })
                    .border_1()
                    .border_color(if agent_active {
                        palette::accent_border()
                    } else {
                        palette::border()
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(palette::surface_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.select_new_task_team_kind(crate::team::TeamKind::Workflow, cx);
                            this.new_task_team_kind = None;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if agent_active {
                                        palette::accent()
                                    } else {
                                        palette::text_primary()
                                    })
                                    .child(lang.t("Agent", "单 Agent")),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(palette::text_muted())
                                    .child(lang.t("One CLI session", "一个 CLI 会话")),
                            ),
                    ),
            );
            for (kind, title, subtitle) in [
                (
                    crate::team::TeamKind::Workflow,
                    lang.t("Workflow", "Workflow"),
                    lang.t("Plan → Run → Review", "Plan → Run → Review"),
                ),
                (
                    crate::team::TeamKind::Swarm,
                    lang.t("Swarm", "Swarm"),
                    lang.t("Coordinator + Workers", "Coordinator + Workers"),
                ),
            ] {
                let active = team_kind == Some(kind);
                tabs = tabs.child(
                    div()
                        .flex_1()
                        .px_3()
                        .py_2()
                        .rounded(px(8.0))
                        .bg(if active {
                            palette::accent_soft()
                        } else {
                            palette::surface()
                        })
                        .border_1()
                        .border_color(if active {
                            palette::accent_border()
                        } else {
                            palette::border()
                        })
                        .cursor_pointer()
                        .hover(|s| s.bg(palette::surface_hover()))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.select_new_task_team_kind(kind, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if active {
                                            palette::accent()
                                        } else {
                                            palette::text_primary()
                                        })
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(palette::text_muted())
                                        .child(subtitle),
                                ),
                        ),
                );
            }
            card = card.child(tabs);
        }

        let body_max_h = (max_h - px(245.0)).clamp(px(180.0), px(450.0));
        let mut body = div()
            .id("new-task-modal-body")
            .flex_shrink_0()
            .max_h(body_max_h)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .w_full()
            .pr(px(2.0));

        if let Some(kind) = team_kind {
            let config = self.render_new_task_team_config(kind, chrome, cx);
            body = body.child(config);
        } else {
            // A fresh Git worktree always starts a new CLI session; keep the row visible so
            // toggling Worktree never shifts the form, but lock the selector to New Session.
            let uses_fresh_worktree = is_git_repo && use_worktree && !is_ssh_project;
            let mode_hint = if uses_fresh_worktree {
                lang.t(
                    "Worktree isolation always starts a new session.",
                    "Worktree 隔离始终以全新会话启动。",
                )
            } else {
                match launch_mode {
                    LaunchMode::ContinueLast => lang.t(
                        "Resumes this folder's last session when available; otherwise starts fresh.",
                        "有历史时恢复本目录上次会话，否则新建。",
                    ),
                    LaunchMode::Fresh => lang.t(
                        "Always starts fresh, ignoring folder history.",
                        "始终开启全新对话，不读取历史。",
                    ),
                }
            };
            let modes_row = if uses_fresh_worktree {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(mode_pill_static(lang.t("New Session", "全新会话"), true))
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(mode_pill(
                        lang.t("Resume / New", "继续 / 新建"),
                        launch_mode == LaunchMode::ContinueLast,
                        cx.listener(move |this, _, _w, cx| {
                            this.modal = ActiveModal::NewTask {
                                project_id: pid_m1.clone(),
                                launch_mode: LaunchMode::ContinueLast,
                                folder_history: fh_m1.clone(),
                                is_git_repo,
                                use_worktree,
                            };
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
                    .child(mode_pill(
                        lang.t("New Session", "全新会话"),
                        launch_mode == LaunchMode::Fresh,
                        cx.listener(move |this, _, _w, cx| {
                            this.modal = ActiveModal::NewTask {
                                project_id: pid_m3.clone(),
                                launch_mode: LaunchMode::Fresh,
                                folder_history: fh_m3.clone(),
                                is_git_repo,
                                use_worktree,
                            };
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
            };
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(72.0))
                                    .flex_shrink_0()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::text_muted())
                                    .child(lang.t("SESSION", "会话方式")),
                            )
                            .child(modes_row),
                    )
                    .child(
                        div()
                            .pl(px(80.0))
                            .text_size(px(10.0))
                            .text_color(palette::text_muted())
                            .child(mode_hint),
                    ),
            );

            if is_git_repo && !is_ssh_project {
                let worktree_hint = if use_worktree {
                    lang.t(
                        "Isolated worktree branch; your main folder stays clean.",
                        "独立 worktree 分支，不影响主目录。",
                    )
                } else {
                    lang.t(
                        "Runs in your project folder on the current branch.",
                        "直接在项目当前分支运行。",
                    )
                };
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(72.0))
                                        .flex_shrink_0()
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette::text_muted())
                                        .child(lang.t("WORKTREE", "隔离方式")),
                                )
                                .child(mode_pill(
                                    if use_worktree {
                                        lang.t("Worktree: ON", "Worktree：开")
                                    } else {
                                        lang.t("Worktree: OFF", "Worktree：关")
                                    },
                                    use_worktree,
                                    cx.listener(move |this, _, _w, cx| {
                                        this.modal = ActiveModal::NewTask {
                                            project_id: pid_wt.clone(),
                                            launch_mode: mode_wt.clone(),
                                            folder_history: fh_wt.clone(),
                                            is_git_repo,
                                            use_worktree: !use_worktree,
                                        };
                                        cx.notify();
                                        cx.stop_propagation();
                                    }),
                                )),
                        )
                        .child(
                            div()
                                .pl(px(80.0))
                                .text_size(px(10.0))
                                .text_color(palette::text_muted())
                                .child(worktree_hint),
                        ),
                );
            } else if !is_ssh_project && !is_git_repo {
                body = body.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(palette::text_muted())
                        .child(lang.t(
                            "Not a Git repository — runs in the project folder.",
                            "非 Git 仓库：直接在项目目录运行。",
                        )),
                );
            }

            let pid_rescan = project_id.to_string();
            let installed_header_text = if is_ssh_project {
                match remote_probe {
                    Some(RemoteAgentProbeState::Probing) => lang.t(
                        "AGENTS (SCANNING REMOTE HOST…)",
                        "AGENT（正在扫描远端主机…）",
                    ),
                    Some(RemoteAgentProbeState::Detected(_)) => {
                        lang.t("AGENTS (REMOTE)", "AGENT（远端）")
                    }
                    _ => lang.t(
                        "AGENTS (CONNECT ONCE TO AUTO-DETECT)",
                        "AGENT（首次连接后自动探测）",
                    ),
                }
            } else {
                lang.t("AGENTS — CLICK TO START", "AGENT — 点击开始")
            };
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::text_muted())
                            .child(installed_header_text),
                    )
                    .when(is_ssh_project, |d| {
                        d.child(
                            div()
                                .px_1p5()
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .text_size(px(10.0))
                                .text_color(palette::accent())
                                .hover(|s| s.bg(palette::surface_hover()))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _w, cx| {
                                        this.probe_remote_agents_for_project(&pid_rescan, true, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(lang.t("↻ Re-scan", "↻ 重新扫描")),
                        )
                    }),
            );

            let mut agents_list = div().flex().flex_col().gap_1p5();
            for agent in installed {
                let pid = project_id.to_string();
                let aid = agent.id.clone();
                let mode = launch_mode.clone();
                let (agent_fg, _) =
                    agent_badge_colors_with_accent(&agent.id, agent.accent_color.as_deref());
                let resume_note = (launch_mode == LaunchMode::ContinueLast
                    && !is_ssh_project
                    && agent.id != "shell"
                    && (!agent.resume_args.is_empty()
                        || folder_history.get(&agent.id).copied()
                            == Some(FolderHistoryState::HasHistory)))
                .then(|| {
                    match folder_history
                        .get(&agent.id)
                        .copied()
                        .unwrap_or(FolderHistoryState::Unknown)
                    {
                        FolderHistoryState::HasHistory => {
                            lang.t("resumes folder session", "恢复本目录会话")
                        }
                        FolderHistoryState::NoHistory => {
                            lang.t("no history · new", "无历史 · 新建")
                        }
                        FolderHistoryState::Unknown => lang.t("resume or new", "恢复或新建"),
                    }
                });
                agents_list = agents_list.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .rounded(px(8.0))
                        .bg(palette::surface())
                        .border_1()
                        .border_color(palette::border())
                        .cursor_pointer()
                        .hover(|s| {
                            s.bg(palette::surface_hover())
                                .border_color(palette::accent_border())
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                let title = this.new_task_title_input.read(cx).text().to_string();
                                this.create_task_session(
                                    &pid,
                                    &aid,
                                    mode.clone(),
                                    Some(title),
                                    None,
                                    use_worktree,
                                    Vec::new(),
                                    true,
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w(px(0.0))
                                .child(div().w(px(7.5)).h(px(7.5)).rounded(px(99.0)).bg(agent_fg))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(palette::text_primary())
                                        .child(agent.name.clone()),
                                )
                                .when_some(resume_note, |d, note| {
                                    d.child(
                                        div()
                                            .text_size(px(9.5))
                                            .text_color(palette::text_muted())
                                            .child(note),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(10.5))
                                .text_color(palette::text_muted())
                                .child("→"),
                        ),
                );
            }
            body = body.child(agents_list);

            if !missing.is_empty() {
                body = body.child(
                    div()
                        .mt_1()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette::text_muted())
                        .child(lang.t("NOT INSTALLED", "未安装")),
                );
                for agent in missing {
                    let pid = project_id.to_string();
                    let install_cmd = agent.install_command.clone();
                    let agent_name = agent.name.clone();
                    body = body.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_3()
                            .py_1p5()
                            .rounded(px(7.0))
                            .bg(palette::app_bg())
                            .border_1()
                            .border_color(palette::border())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .min_w(px(0.0))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(11.5))
                                            .text_color(palette::text_secondary())
                                            .child(agent.name.clone()),
                                    )
                                    .when_some(install_cmd.clone(), |d, cmd| {
                                        d.child(
                                            div()
                                                .text_size(px(9.5))
                                                .text_color(palette::text_muted())
                                                .truncate()
                                                .child(cmd),
                                        )
                                    }),
                            )
                            .when_some(install_cmd, |d, cmd| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_2()
                                        .py_1()
                                        .rounded(px(5.0))
                                        .bg(palette::accent_soft())
                                        .border_1()
                                        .border_color(palette::accent_border())
                                        .cursor_pointer()
                                        .text_size(px(10.0))
                                        .text_color(palette::accent())
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, window, cx| {
                                                this.create_task_session(
                                                    &pid,
                                                    "shell",
                                                    LaunchMode::Fresh,
                                                    Some(format!("Install {agent_name}")),
                                                    Some(cmd.clone()),
                                                    false,
                                                    Vec::new(),
                                                    true,
                                                    window,
                                                    cx,
                                                );
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .child(lang.t("Install", "安装")),
                                )
                            }),
                    );
                }
            }
        }

        card = card.child(body);

        // Footer: explicit primary action so it is obvious Team templates start immediately.
        let mut footer = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .pt_1()
            .border_t_1()
            .border_color(palette::border())
            .flex_shrink_0();
        if let Some(kind) = team_kind {
            footer = footer.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(icon(IconKind::Users, 12.0, palette::accent()))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(palette::text_muted())
                            .child(lang.t("Auto-starts after creation", "创建后自动启动")),
                    ),
            );
            footer = footer
                .child(
                    div()
                        .px_3()
                        .py_1p5()
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(palette::border())
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .text_color(palette::text_primary())
                        .hover(|s| s.bg(palette::surface_hover()))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.close_modal(window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(lang.t("Cancel", "取消")),
                )
                .child(
                    div()
                        .px_3()
                        .py_1p5()
                        .rounded(px(6.0))
                        .bg(palette::accent())
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette::app_bg())
                        .hover(|s| s.opacity(0.88))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                let _ = kind;
                                this.submit_team_modal(window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(match kind {
                            crate::team::TeamKind::Workflow => {
                                lang.t("Start Workflow", "启动 Workflow")
                            }
                            crate::team::TeamKind::Swarm => lang.t("Start Swarm", "启动 Swarm"),
                        }),
                );
        } else {
            footer = footer.child(
                div()
                    .text_size(px(10.0))
                    .text_color(palette::text_muted())
                    .child(lang.t(
                        "Enter starts with the first installed agent",
                        "回车使用第一个已安装 Agent 开始",
                    )),
            );
            footer = footer
                .child(
                    div()
                        .px_3()
                        .py_1p5()
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(palette::border())
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .text_color(palette::text_primary())
                        .hover(|s| s.bg(palette::surface_hover()))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.close_modal(window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(lang.t("Cancel", "取消")),
                )
                .child(
                    div()
                        .px_3()
                        .py_1p5()
                        .rounded(px(6.0))
                        .bg(palette::accent())
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette::app_bg())
                        .hover(|s| s.opacity(0.88))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                let title = this.new_task_title_input.read(cx).text().to_string();
                                this.submit_new_task_default_agent(title, window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(lang.t("Start", "开始")),
                );
        }
        card = card.child(footer);
        card
    }

    #[allow(clippy::too_many_arguments)]
    fn render_add_ssh_modal(
        &self,
        editing_project_id: Option<&str>,
        use_tmux: bool,
        forward_proxy: bool,
        has_saved_password: bool,
        max_w: Pixels,
        max_h: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let is_editing = editing_project_id.is_some();
        let edit_id_tmux = editing_project_id.map(str::to_string);
        let edit_id_proxy = editing_project_id.map(str::to_string);

        let mut hosts_section = div().flex().flex_wrap().gap_1p5();
        for host in self.ssh_config_hosts.iter().take(12).cloned() {
            let alias = host.alias.clone();
            let sub = host.subtitle();
            let label = if sub.is_empty() {
                alias.clone()
            } else {
                format!("{alias} ({sub})")
            };
            hosts_section = hosts_section.child(mode_pill_owned(
                label,
                false,
                cx.listener(move |this, _, window, cx| {
                    this.ssh_host_input
                        .update(cx, |i, cx| i.set_text(alias.clone(), cx));
                    let fh = this.ssh_path_input.read(cx).focus_handle(cx);
                    fh.focus(window, cx);
                    cx.notify();
                    cx.stop_propagation();
                }),
            ));
        }

        let card = div()
            .w(px(520.0))
            .max_w(max_w)
            .max_h(max_h)
            .p_4()
            .rounded(px(12.0))
            .bg(palette::modal_bg())
            .border_1()
            .border_color(palette::border_strong())
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _w, cx| {
                    this.dismiss_team_pickers(cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div().flex().flex_col().gap(px(2.0)).child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette::text_primary())
                                .child(if is_editing {
                                    lang.t("Edit Remote SSH Connection", "编辑远程 SSH 连接")
                                } else {
                                    lang.t("Connect Remote SSH Project", "连接远程 SSH 项目")
                                }),
                        ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(palette::text_muted())
                            .hover(|s| s.bg(palette::surface_hover()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.close_modal(window, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child("✕"),
                    ),
            );

        let body_max_h = (max_h - px(140.0)).max(px(180.0));
        let mut form_body = div()
            .id("add-ssh-scroll")
            .max_h(body_max_h)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3();

        if !is_editing && !self.ssh_config_hosts.is_empty() {
            form_body = form_body
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette::text_muted())
                        .child(lang.t(
                            "FROM ~/.ssh/config (CLICK TO FILL)",
                            "来自 ~/.ssh/config（点击自动填入）",
                        )),
                )
                .child(hosts_section);
        }

        form_body = form_body
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::text_muted())
                                    .child(lang.t(
                                        "NAME (OPTIONAL)",
                                        "名称（可选）",
                                    )),
                            )
                            .child(self.ssh_name_input.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::text_muted())
                                    .child(lang.t("SSH HOST", "SSH 主机")),
                            )
                            .child(self.ssh_host_input.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::text_muted())
                                    .child(lang.t("REMOTE DIRECTORY", "远端目录")),
                            )
                            .child(self.ssh_path_input.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .pt_0p5()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::text_muted())
                            .child(lang.t(
                                "AUTHENTICATION (OPTIONAL)",
                                "认证方式（可选）",
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(div().flex_1().min_w_0().child(self.ssh_identity_input.clone()))
                            .child(mode_pill(
                                lang.t("Browse…", "选择文件…"),
                                false,
                                cx.listener(|this, _, _w, cx| {
                                    this.pick_ssh_identity_file(cx);
                                    cx.stop_propagation();
                                }),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(div().flex_1().min_w_0().child(self.ssh_password_input.clone()))
                            .when(has_saved_password, |d| {
                                d.child(mode_pill(
                                    lang.t("Clear Saved", "清除已存密码"),
                                    false,
                                    cx.listener(|this, _, _w, cx| {
                                        this.clear_saved_ssh_password(cx);
                                        cx.stop_propagation();
                                    }),
                                ))
                            }),
                    )
                    .when(has_saved_password, |d| {
                        d.child(
                            div()
                                .text_size(px(10.0))
                                .text_color(palette::status_running())
                                .child(if lang.is_zh() {
                                    format!(
                                        "✓ 密码已安全保存在 {} 中（留空则保持不变）",
                                        platform::keychain_display_name()
                                    )
                                } else {
                                    format!(
                                        "✓ Password saved securely in {} (leave blank to keep unchanged)",
                                        platform::keychain_display_name()
                                    )
                                }),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .child(mode_pill(
                        if use_tmux {
                            lang.t("✓ tmux keep-alive (auto)", "✓ tmux 断线保活（自动）")
                        } else {
                            lang.t("tmux keep-alive: off", "tmux 断线保活：关")
                        },
                        use_tmux,
                        cx.listener(move |this, _, _w, cx| {
                            this.modal = ActiveModal::AddSshProject {
                                editing_project_id: edit_id_tmux.clone(),
                                use_tmux: !use_tmux,
                                forward_proxy,
                                has_saved_password,
                            };
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
                    .child(mode_pill(
                        if forward_proxy {
                            lang.t("✓ Reverse proxy tunnel (-R)", "✓ 反向代理隧道 (-R)")
                        } else {
                            lang.t("Reverse proxy tunnel: off", "反向代理隧道：关")
                        },
                        forward_proxy,
                        cx.listener(move |this, _, _w, cx| {
                            this.modal = ActiveModal::AddSshProject {
                                editing_project_id: edit_id_proxy.clone(),
                                use_tmux,
                                forward_proxy: !forward_proxy,
                                has_saved_password,
                            };
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )),
            );

        card.child(form_body).child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_end()
                .gap_2()
                .pt_1()
                .child(
                    div()
                        .px_3()
                        .py_1p5()
                        .rounded(px(6.0))
                        .bg(palette::surface())
                        .border_1()
                        .border_color(palette::border())
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .text_color(palette::text_primary())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.close_modal(window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(lang.t("Cancel", "取消")),
                )
                .child(
                    div()
                        .px_3()
                        .py_1p5()
                        .rounded(px(6.0))
                        .bg(palette::accent())
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette::app_bg())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.submit_add_ssh_project(window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(if is_editing {
                            lang.t("Save SSH Settings", "保存 SSH 设置")
                        } else {
                            lang.t("Next: Choose Agent →", "下一步：选择 Agent →")
                        }),
                ),
        )
    }

    fn render_quick_switcher_modal(
        &self,
        selected_idx: usize,
        max_w: Pixels,
        max_h: Pixels,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let items = self.quick_switcher_items();
        let qs_max_h = (max_h - px(90.0)).clamp(px(140.0), px(360.0));
        let mut list = div()
            .id("qs-scroll")
            .max_h(qs_max_h)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.0));

        if items.is_empty() {
            list = list.child(
                div()
                    .py_6()
                    .flex()
                    .justify_center()
                    .text_size(px(12.0))
                    .text_color(palette::text_muted())
                    .child(lang.t("No matching tasks or projects", "未找到匹配的任务或项目")),
            );
        } else {
            for (idx, item) in items.into_iter().enumerate() {
                let selected = idx == selected_idx;
                match item {
                    QuickSwitchItem::Session {
                        session,
                        project_name,
                    } => {
                        let sid = session.id.clone();
                        let dot = match session.status {
                            SessionStatus::Running => palette::status_running(),
                            SessionStatus::Attention => palette::status_attention(),
                            _ => palette::status_idle(),
                        };
                        list = list.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px_3()
                                .py_2()
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .bg(if selected {
                                    palette::surface_active()
                                } else {
                                    gpui::rgba(0x00000000)
                                })
                                .hover(|s| s.bg(palette::surface_hover()))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        this.modal = ActiveModal::None;
                                        this.select_session(&sid, window, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .min_w_0()
                                        .flex_1()
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .w(px(7.0))
                                                .h(px(7.0))
                                                .rounded(px(99.0))
                                                .bg(dot),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(palette::text_primary())
                                                .truncate()
                                                .child(session.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(palette::text_muted())
                                                .truncate()
                                                .child(project_name),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(10.5))
                                        .text_color(palette::accent())
                                        .child(session.agent_name.clone()),
                                ),
                        );
                    }
                    QuickSwitchItem::NewTaskInProject {
                        project_id,
                        project_name,
                        path,
                    } => {
                        let pid = project_id.clone();
                        list = list.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px_3()
                                .py_2()
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .bg(if selected {
                                    palette::surface_active()
                                } else {
                                    gpui::rgba(0x00000000)
                                })
                                .hover(|s| s.bg(palette::surface_hover()))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _w, cx| {
                                        this.open_new_task_modal(&pid, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(palette::accent())
                                                .child("+"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .text_color(palette::text_primary())
                                                .child(if lang.is_zh() {
                                                    format!("在 {project_name} 中新建任务")
                                                } else {
                                                    format!("New task in {project_name}")
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(palette::text_muted())
                                        .max_w(px(180.0))
                                        .overflow_hidden()
                                        .child(path),
                                ),
                        );
                    }
                }
            }
        }

        div()
            .w(px(540.0))
            .max_w(max_w)
            .max_h(max_h)
            .p_3()
            .rounded(px(12.0))
            .bg(palette::modal_bg())
            .border_1()
            .border_color(palette::border_strong())
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_2p5()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _w, cx| {
                    this.dismiss_team_pickers(cx);
                    cx.stop_propagation();
                }),
            )
            .child(self.quick_switcher_input.clone())
            .child(list)
    }

    fn render_settings_modal(
        &self,
        tab: SettingsTab,
        max_w: Pixels,
        max_h: Pixels,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let nav_rail = div()
            .flex_shrink_0()
            .w(px(164.0))
            .h_full()
            .pr_3()
            .border_r_1()
            .border_color(palette::border())
            .flex()
            .flex_col()
            .gap_1()
            .child(settings_nav_item(
                lang.t("Appearance", "外观与语言"),
                tab == SettingsTab::Appearance,
                cx.listener(|this, _, _w, cx| {
                    this.modal = ActiveModal::Settings {
                        tab: SettingsTab::Appearance,
                    };
                    cx.notify();
                    cx.stop_propagation();
                }),
            ))
            .child(settings_nav_item(
                lang.t("Agents", "Agent 配置"),
                tab == SettingsTab::Agents,
                cx.listener(|this, _, _w, cx| {
                    this.modal = ActiveModal::Settings {
                        tab: SettingsTab::Agents,
                    };
                    cx.notify();
                    cx.stop_propagation();
                }),
            ))
            .child(settings_nav_item(
                lang.t("Proxy & Network", "代理与网络"),
                tab == SettingsTab::Proxy,
                cx.listener(|this, _, _w, cx| {
                    this.modal = ActiveModal::Settings {
                        tab: SettingsTab::Proxy,
                    };
                    cx.notify();
                    cx.stop_propagation();
                }),
            ))
            .child(settings_nav_item(
                lang.t("Mobile Remote", "手机远程"),
                tab == SettingsTab::Remote,
                cx.listener(|this, _, _w, cx| {
                    this.open_remote_settings(cx);
                    cx.stop_propagation();
                }),
            ))
            .child(settings_nav_item(
                lang.t("Terminal & Shell", "终端与 Shell"),
                tab == SettingsTab::ExternalTerminal,
                cx.listener(|this, _, _w, cx| {
                    this.modal = ActiveModal::Settings {
                        tab: SettingsTab::ExternalTerminal,
                    };
                    cx.notify();
                    cx.stop_propagation();
                }),
            ))
            .child(settings_nav_item(
                lang.t("Shortcuts & About", "快捷键与关于"),
                tab == SettingsTab::Shortcuts,
                cx.listener(|this, _, _w, cx| {
                    this.modal = ActiveModal::Settings {
                        tab: SettingsTab::Shortcuts,
                    };
                    cx.notify();
                    cx.stop_propagation();
                }),
            ));

        let body: AnyElement = match tab {
            SettingsTab::Appearance => self.render_settings_appearance(cx).into_any_element(),
            SettingsTab::Agents => self.render_settings_agents(cx).into_any_element(),
            SettingsTab::Proxy => self.render_settings_proxy(cx).into_any_element(),
            SettingsTab::Remote => self.render_settings_remote(cx).into_any_element(),
            SettingsTab::ExternalTerminal => self.render_settings_external(cx).into_any_element(),
            SettingsTab::Shortcuts => self.render_settings_shortcuts().into_any_element(),
        };

        div()
            .w(px(740.0))
            .max_w(max_w)
            .h(px(580.0))
            .max_h(max_h)
            .p_4()
            .rounded(px(12.0))
            .bg(palette::modal_bg())
            .border_1()
            .border_color(palette::border_strong())
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _w, cx| {
                    this.dismiss_team_pickers(cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pb_2()
                    .border_b_1()
                    .border_color(palette::border())
                    .child(
                        div()
                            .text_size(px(14.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::text_primary())
                            .child(lang.t("Breso Settings", "Breso 设置")),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(palette::text_muted())
                            .hover(|s| s.bg(palette::surface_hover()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.close_modal(window, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child("✕"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .gap_4()
                    .child(nav_rail)
                    .child(
                        div()
                            .id("settings-body-scroll")
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_y_scroll()
                            .pr_1()
                            .child(body),
                    ),
            )
    }

    fn render_settings_appearance(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.config.language;
        let iterm_banner_text = if let Some(ref p) = self.iterm_profile {
            if lang.is_zh() {
                format!(
                    "已检测到 iTerm2 配置：“{}” ({} {:.0}px)",
                    p.profile_name, p.font_family, p.font_size
                )
            } else {
                format!(
                    "iTerm2 profile detected: “{}” ({} {:.0}px)",
                    p.profile_name, p.font_family, p.font_size
                )
            }
        } else {
            lang.t(
                "No local iTerm2 profile detected",
                "未检测到本机 iTerm2 配置",
            )
            .to_string()
        };

        let language_row = div()
            .flex()
            .items_center()
            .gap_1p5()
            .child(mode_pill(
                "English (Default)",
                lang == UiLanguage::En,
                cx.listener(|this, _, _w, cx| {
                    this.set_language(UiLanguage::En, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(mode_pill(
                "简体中文",
                lang == UiLanguage::ZhCn,
                cx.listener(|this, _, _w, cx| {
                    this.set_language(UiLanguage::ZhCn, cx);
                    cx.stop_propagation();
                }),
            ));

        let mut all_themes = Vec::with_capacity(themes::THEMES.len() + 1);
        if platform::IS_MACOS {
            all_themes.push(themes::resolve_theme(
                themes::MATCH_ITERM2_ID,
                self.iterm_profile.as_ref(),
            ));
        }
        all_themes.extend_from_slice(themes::THEMES);

        let mut themes_grid = div().flex().flex_wrap().gap_2();
        for theme in all_themes {
            let active = self.config.terminal_theme == theme.id;
            let tid = theme.id;
            let bg_c = themes::rgb_to_rgba(theme.bg);
            let blue_c = themes::rgb_to_rgba(theme.ansi[4]);
            let green_c = themes::rgb_to_rgba(theme.ansi[2]);
            let fg_c = themes::rgb_to_rgba(theme.fg);
            themes_grid = themes_grid.child(
                div()
                    .w(px(162.0))
                    .p_2()
                    .rounded(px(8.0))
                    .bg(palette::surface())
                    .border_1()
                    .border_color(if active {
                        palette::accent()
                    } else {
                        palette::border()
                    })
                    .cursor_pointer()
                    .hover(|s| s.border_color(palette::accent_border()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _w, cx| {
                            this.set_terminal_theme(tid, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .h(px(26.0))
                            .w_full()
                            .rounded(px(5.0))
                            .bg(bg_c)
                            .border_1()
                            .border_color(palette::border())
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(div().w(px(8.0)).h(px(8.0)).rounded(px(99.0)).bg(blue_c))
                            .child(div().w(px(8.0)).h(px(8.0)).rounded(px(99.0)).bg(green_c))
                            .child(div().text_size(px(10.0)).text_color(fg_c).child("B>_")),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette::text_primary())
                            .child(theme.name),
                    ),
            );
        }

        let mut fonts_row = div().flex().flex_wrap().items_center().gap_1p5();
        for fam in self.available_mono_fonts.clone() {
            let active = self.font_family.eq_ignore_ascii_case(&fam);
            let fam_set = fam.clone();
            fonts_row = fonts_row.child(mode_pill_owned(
                fam,
                active,
                cx.listener(move |this, _, _w, cx| {
                    this.set_font_family(&fam_set, cx);
                    cx.stop_propagation();
                }),
            ));
        }

        let cur_sz = self.effective_font_size();
        let default_sz = self
            .iterm_profile
            .as_ref()
            .map(|p| p.font_size)
            .unwrap_or(12.0);
        let size_row = div()
            .flex()
            .items_center()
            .gap_1p5()
            .child(mode_pill(
                "A−",
                false,
                cx.listener(move |this, _, _w, cx| {
                    this.set_font_size(cur_sz - 1.0, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(
                div()
                    .px_2p5()
                    .py_1()
                    .rounded(px(6.0))
                    .bg(palette::surface())
                    .border_1()
                    .border_color(palette::border())
                    .text_size(px(11.5))
                    .text_color(palette::text_primary())
                    .child(format!("{cur_sz:.1} px")),
            )
            .child(mode_pill(
                "A+",
                false,
                cx.listener(move |this, _, _w, cx| {
                    this.set_font_size(cur_sz + 1.0, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(mode_pill_owned(
                if lang.is_zh() {
                    format!("默认 ({default_sz:.0})")
                } else {
                    format!("Default ({default_sz:.0})")
                },
                false,
                cx.listener(move |this, _, _w, cx| {
                    this.set_font_size(default_sz, cx);
                    cx.stop_propagation();
                }),
            ));

        let cur_ls = self.effective_line_spacing();
        let spacing_row = div()
            .flex()
            .items_center()
            .gap_1p5()
            .child(mode_pill(
                "1.0 (iTerm2)",
                (cur_ls - 1.0).abs() < 0.05,
                cx.listener(|this, _, _w, cx| {
                    this.set_line_spacing(1.0, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(mode_pill(
                lang.t("1.15 Balanced", "1.15 均衡"),
                (cur_ls - 1.15).abs() < 0.05,
                cx.listener(|this, _, _w, cx| {
                    this.set_line_spacing(1.15, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(mode_pill(
                lang.t("1.3 Relaxed", "1.3 宽松"),
                (cur_ls - 1.3).abs() < 0.05,
                cx.listener(|this, _, _w, cx| {
                    this.set_line_spacing(1.3, cx);
                    cx.stop_propagation();
                }),
            ));

        let density_row = div()
            .flex()
            .items_center()
            .gap_1p5()
            .child(mode_pill(
                lang.t("Compact", "紧凑"),
                self.config.sidebar_density == "compact",
                cx.listener(|this, _, _w, cx| {
                    this.set_sidebar_density("compact", cx);
                    cx.stop_propagation();
                }),
            ))
            .child(mode_pill(
                lang.t("Comfortable", "舒展"),
                self.config.sidebar_density != "compact",
                cx.listener(|this, _, _w, cx| {
                    this.set_sidebar_density("comfortable", cx);
                    cx.stop_propagation();
                }),
            ));

        let zoom_hint = if lang.is_zh() {
            format!(
                "字号 ({}+ / {}- / {}0)",
                platform::secondary_shortcut_prefix(),
                platform::secondary_shortcut_prefix(),
                platform::secondary_shortcut_prefix()
            )
        } else {
            format!(
                "FONT SIZE ({}+ / {}- / {}0)",
                platform::secondary_shortcut_prefix(),
                platform::secondary_shortcut_prefix(),
                platform::secondary_shortcut_prefix()
            )
        };

        let mut skins_grid = div().flex().flex_wrap().gap_2();
        let resolved_term = self.resolved_theme();
        for &skin in AppSkin::ALL {
            let active = self.config.app_skin == skin;
            let preview = ThemeChrome::from_skin(skin, &resolved_term);
            skins_grid = skins_grid.child(
                div()
                    .w(px(162.0))
                    .p_2()
                    .rounded(px(9.0))
                    .bg(palette::surface())
                    .border_1()
                    .border_color(if active {
                        palette::accent()
                    } else {
                        palette::border()
                    })
                    .cursor_pointer()
                    .hover(|s| s.border_color(palette::accent_border()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _w, cx| {
                            this.set_app_skin(skin, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        // Mini chrome swatch: Rail + Sidebar + Canvas + Accent pill
                        div()
                            .h(px(26.0))
                            .w_full()
                            .rounded(px(5.0))
                            .overflow_hidden()
                            .border_1()
                            .border_color(preview.border_strong)
                            .flex()
                            .flex_row()
                            .child(div().w(px(12.0)).h_full().bg(preview.rail_bg))
                            .child(div().w(px(36.0)).h_full().bg(preview.sidebar_bg))
                            .child(
                                div()
                                    .flex_1()
                                    .h_full()
                                    .bg(preview.app_bg)
                                    .px_1p5()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .w(px(28.0))
                                            .h(px(6.0))
                                            .rounded(px(3.0))
                                            .bg(preview.surface),
                                    )
                                    .child(
                                        div()
                                            .w(px(12.0))
                                            .h(px(12.0))
                                            .rounded(px(99.0))
                                            .bg(preview.accent),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::text_primary())
                                    .child(skin.display_name(lang.is_zh())),
                            )
                            .when(active, |d| {
                                d.child(
                                    div()
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(palette::accent())
                                        .child("✓"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(palette::text_muted())
                            .child(skin.tagline(lang.is_zh())),
                    ),
            );
        }

        let mut col = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child("LANGUAGE / 界面语言"),
            )
            .child(language_row)
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child(lang.t("WORKSPACE SKIN", "窗口视觉皮肤")),
            )
            .child(skins_grid);
        if platform::IS_MACOS {
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .p_2p5()
                    .rounded(px(8.0))
                    .bg(palette::surface())
                    .border_1()
                    .border_color(palette::border())
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(palette::text_secondary())
                            .child(iterm_banner_text),
                    )
                    .child(mode_pill(
                        lang.t("Match iTerm2", "跟随 iTerm2"),
                        self.config.terminal_theme == themes::MATCH_ITERM2_ID
                            && self.config.terminal_font_family.is_none()
                            && self.config.terminal_font_size.is_none(),
                        cx.listener(|this, _, _w, cx| {
                            this.reset_appearance_to_iterm2(cx);
                            cx.stop_propagation();
                        }),
                    )),
            );
        }

        col.child(
            div()
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette::text_muted())
                .child(lang.t("TERMINAL THEME", "终端主题")),
        )
        .child(themes_grid)
        .child(
            div()
                .mt_1()
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette::text_muted())
                .child(lang.t("FONT FAMILY", "字体")),
        )
        .child(fonts_row)
        .child(
            div()
                .mt_1()
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette::text_muted())
                .child(zoom_hint),
        )
        .child(size_row)
        .child(
            div()
                .mt_1()
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette::text_muted())
                .child(lang.t("LINE SPACING", "行距")),
        )
        .child(spacing_row)
        .child(
            div()
                .mt_1()
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette::text_muted())
                .child(lang.t("SIDEBAR DENSITY", "侧边栏密度")),
        )
        .child(density_row)
    }

    fn render_settings_agents(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.config.language;
        let mut list = div().flex().flex_col().gap_1p5();
        for agent in &self.config.agents {
            let avail = agent.id == "shell"
                || self
                    .env
                    .detected_agents
                    .iter()
                    .find(|d| d.id == agent.id)
                    .map(|d| d.available)
                    .unwrap_or(false);
            let (fg, bg) = agent_badge_colors_with_accent(&agent.id, agent.accent_color.as_deref());
            let hook_label = match agent.hook_kind {
                AgentHookKind::ClaudeSettings => "Claude Hooks",
                AgentHookKind::CodexNotify => "Codex Notify",
                AgentHookKind::OscOnly => "OSC Only",
                AgentHookKind::None | AgentHookKind::Unknown => "Process/OSC",
            };
            let cmd_desc = if agent.command.is_empty() {
                format!("Interactive {}", platform::default_shell_short_label())
            } else if agent.args.is_empty() {
                agent.command.clone()
            } else {
                format!("{} {}", agent.command, agent.args.join(" "))
            };
            let aid_toggle = agent.id.clone();
            let aid_delete = agent.id.clone();

            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(6.0))
                    .bg(palette::surface())
                    .border_1()
                    .border_color(palette::border())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .flex_1()
                            .child(div().w(px(7.0)).h(px(7.0)).rounded(px(99.0)).bg(if avail {
                                palette::status_running()
                            } else {
                                palette::status_idle()
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(if agent.hidden {
                                                        palette::text_muted()
                                                    } else {
                                                        palette::text_primary()
                                                    })
                                                    .child(agent.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .px_1p5()
                                                    .py(px(0.5))
                                                    .rounded(px(4.0))
                                                    .bg(bg)
                                                    .text_size(px(9.5))
                                                    .text_color(fg)
                                                    .child(hook_label),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(palette::text_muted())
                                            .truncate()
                                            .child(cmd_desc),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .when(agent.id != "shell", |d| {
                                d.child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(5.0))
                                        .cursor_pointer()
                                        .text_size(px(10.5))
                                        .text_color(palette::text_secondary())
                                        .hover(|s| s.bg(palette::surface_hover()))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _w, cx| {
                                                this.toggle_agent_hidden(&aid_toggle, cx);
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .child(if agent.hidden {
                                            lang.t("Show", "显示")
                                        } else {
                                            lang.t("Hide", "隐藏")
                                        }),
                                )
                            })
                            .when(!agent.builtin, |d| {
                                d.child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(5.0))
                                        .cursor_pointer()
                                        .text_size(px(10.5))
                                        .text_color(palette::status_danger())
                                        .hover(|s| s.bg(palette::surface_hover()))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _w, cx| {
                                                this.delete_custom_agent(&aid_delete, cx);
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .child(lang.t("Delete", "删除")),
                                )
                            }),
                    ),
            );
        }

        let hook_choice_label = match self.agent_hook_kind {
            AgentHookKind::None | AgentHookKind::Unknown => lang.t(
                "Hook Mode: None (Process/OSC)",
                "Hook 模式：无（进程/OSC 感知）",
            ),
            AgentHookKind::ClaudeSettings => {
                lang.t("Hook Mode: Claude Settings", "Hook 模式：Claude Settings")
            }
            AgentHookKind::CodexNotify => {
                lang.t("Hook Mode: Codex Notify", "Hook 模式：Codex Notify")
            }
            AgentHookKind::OscOnly => lang.t("Hook Mode: OSC Only", "Hook 模式：仅 OSC"),
        };

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::text_muted())
                            .child(lang.t("CONFIGURED AGENTS", "已配置的 AGENT")),
                    )
                    .child(mode_pill(
                        lang.t("Re-scan PATH", "重新扫描 PATH"),
                        false,
                        cx.listener(|this, _, _w, cx| {
                            this.reprobe_environment(cx);
                            let msg = this.t(
                                "Re-scanning installed CLI agents…",
                                "正在重新扫描本机 CLI Agent…",
                            );
                            this.set_toast(msg, false, cx);
                            cx.stop_propagation();
                        }),
                    )),
            )
            .child(list)
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child(lang.t("ADD CUSTOM AGENT", "添加自定义 AGENT")),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .p_2p5()
                    .rounded(px(8.0))
                    .bg(palette::surface())
                    .border_1()
                    .border_color(palette::border())
                    .child(self.agent_name_input.clone())
                    .child(self.agent_cmd_input.clone())
                    .child(self.agent_args_input.clone())
                    .child(self.agent_resume_input.clone())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pt_1()
                            .child(mode_pill(
                                hook_choice_label,
                                false,
                                cx.listener(|this, _, _w, cx| {
                                    this.cycle_agent_hook_kind(cx);
                                    cx.stop_propagation();
                                }),
                            ))
                            .child(
                                div()
                                    .px_3()
                                    .py_1()
                                    .rounded(px(6.0))
                                    .bg(palette::accent())
                                    .cursor_pointer()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::app_bg())
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _w, cx| {
                                            this.add_custom_agent(cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(lang.t("+ Add Agent", "+ 添加 Agent")),
                            ),
                    ),
            )
    }

    fn render_settings_shortcuts(&self) -> impl IntoElement {
        let lang = self.config.language;
        let p = platform::primary_shortcut_prefix();
        let s = platform::secondary_shortcut_prefix();
        let num_shortcut = if platform::IS_MACOS {
            "⌘1 – ⌘9".to_string()
        } else {
            "Alt+1 – Alt+9".to_string()
        };
        let attention_shortcut = if platform::IS_MACOS {
            "⌘⇧A".to_string()
        } else {
            "Ctrl+Shift+A".to_string()
        };
        let rows: Vec<(String, &'static str)> = vec![
            (
                format!("{p}P"),
                lang.t(
                    "Quick Switcher across tasks & projects",
                    "快速切换任意项目与任务",
                ),
            ),
            (
                attention_shortcut,
                lang.t(
                    "Jump to next task waiting for attention",
                    "跳转到下一个待处理任务",
                ),
            ),
            (
                format!("{p}T"),
                lang.t("New task in active project", "在当前项目中新建任务"),
            ),
            (
                format!("{p}F"),
                lang.t("Find in active terminal scrollback", "在当前终端历史中搜索"),
            ),
            (
                format!("{p}B"),
                lang.t("Toggle left project sidebar", "显示 / 隐藏左侧项目栏"),
            ),
            (
                format!("{p}\\"),
                lang.t(
                    "Toggle right Changes / Links / Files panel",
                    "显示 / 隐藏右侧变更/链接/文件面板",
                ),
            ),
            (
                if platform::IS_MACOS {
                    "⌘⇧\\".to_string()
                } else {
                    "Ctrl+Shift+J".to_string()
                },
                lang.t(
                    "Toggle in-task Companion Shell split",
                    "展开 / 收起当前任务的伴随副终端",
                ),
            ),
            (
                format!("{s},"),
                lang.t("Open Breso Settings", "打开 Breso 设置"),
            ),
            (
                num_shortcut,
                lang.t("Jump directly to visible task 1–9", "直达第 1–9 个可见任务"),
            ),
            (
                format!("{p}[ / {p}]"),
                lang.t("Previous / Next visible task", "上一个 / 下一个可见任务"),
            ),
            (
                format!("{s}+ / {s}- / {s}0"),
                lang.t(
                    "Zoom / reset terminal font size",
                    "放大 / 缩小 / 重置终端字号",
                ),
            ),
            (
                format!("{p}C / {p}V"),
                lang.t("Copy / Paste in terminal", "终端内复制 / 粘贴"),
            ),
            (
                if platform::IS_MACOS {
                    "⌘⇧M".to_string()
                } else {
                    "Ctrl+Shift+M".to_string()
                },
                lang.t(
                    "Toggle Mission Control Bento grid",
                    "打开 / 关闭并行总览 Bento 墙",
                ),
            ),
            (
                format!("{p}F / {p}G / {s}G"),
                lang.t(
                    "Find / next / previous in terminal scrollback",
                    "在终端历史中搜索 / 下一个 / 上一个",
                ),
            ),
            (
                format!("{p}K"),
                lang.t("Clear terminal screen & scrollback", "清屏并清空终端回滚"),
            ),
            (format!("{p}W"), lang.t("Close active task", "关闭当前任务")),
            (
                "j / k / h / l".to_string(),
                lang.t("Navigate Mission Control cards", "在并行总览卡片间移动焦点"),
            ),
            (
                "Space / Enter / x / b / d / s".to_string(),
                lang.t(
                    "Peek / Open / Select / Broadcast / Done / Group",
                    "预览 / 打开 / 多选 / 广播 / 完成 / 分组",
                ),
            ),
            (
                "Shift+Enter".to_string(),
                lang.t(
                    "Soft newline inside coding agents",
                    "在编码 Agent 输入框中换行",
                ),
            ),
            (
                format!("{s}+Click"),
                lang.t(
                    "Open HTTP/HTTPS URL or local file",
                    "打开 HTTP/HTTPS 链接或本地文件",
                ),
            ),
            (
                "Double-click titlebar".to_string(),
                lang.t("Maximize / restore window", "最大化 / 还原窗口"),
            ),
        ];

        let mut list = div().flex().flex_col().gap_1();
        for (keys, desc) in rows {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(6.0))
                    .bg(palette::surface())
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(palette::text_secondary())
                            .child(desc),
                    )
                    .child(
                        div()
                            .px_2()
                            .py(px(1.5))
                            .rounded(px(4.0))
                            .bg(palette::app_bg())
                            .border_1()
                            .border_color(palette::border())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette::text_primary())
                            .child(keys),
                    ),
            );
        }

        let about_title = format!(
            "Breso v{} · Pure Rust + {}",
            env!("CARGO_PKG_VERSION"),
            platform::gpu_backend_label()
        );
        let config_dir_str = platform::config_root_dir().display().to_string();

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .p_2p5()
                    .rounded(px(8.0))
                    .bg(palette::surface())
                    .border_1()
                    .border_color(palette::border())
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::text_primary())
                            .child(about_title),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette::text_muted())
                            .child(format!("Config · {config_dir_str}")),
                    ),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child(lang.t("KEYBOARD SHORTCUTS", "快捷键")),
            )
            .child(list)
    }

    fn render_settings_proxy(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.config.language;
        let os_proxy_name = if platform::IS_MACOS {
            lang.t("macOS System Proxy", "macOS 系统代理")
        } else if platform::IS_WINDOWS {
            lang.t("Windows System Proxy", "Windows 系统代理")
        } else {
            lang.t("System Proxy", "系统代理")
        };
        let sys_summary = if let Some(u) = self.env.system_proxy.primary_upstream() {
            if lang.is_zh() {
                format!("已检测到 {os_proxy_name}：{u}")
            } else {
                format!("Detected {os_proxy_name}: {u}")
            }
        } else if self.env.system_proxy.pac_enabled {
            let pac = self
                .env
                .system_proxy
                .pac_url
                .as_deref()
                .unwrap_or("PAC URL");
            if lang.is_zh() {
                format!(
                    "检测到 {os_proxy_name} PAC 自动代理（{pac}）。建议在下方添加显式 HTTP/SOCKS5 配置供 CLI 工具使用。"
                )
            } else {
                format!(
                    "{os_proxy_name} PAC Auto-Proxy detected ({pac}). Add an explicit HTTP/SOCKS5 profile below for CLI tools."
                )
            }
        } else if lang.is_zh() {
            format!("未检测到活跃的 {os_proxy_name}（默认跟随终端环境或直连）")
        } else {
            format!("No {os_proxy_name} active (using shell environment / direct)")
        };

        let mut profiles_list = div().flex().flex_col().gap_1p5();
        for p in &self.config.proxy_profiles {
            let pid = p.id.clone();
            profiles_list = profiles_list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(6.0))
                    .bg(palette::surface())
                    .border_1()
                    .border_color(palette::border())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette::text_primary())
                                    .child(p.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(palette::text_muted())
                                    .child(p.upstream_url.clone()),
                            ),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(palette::status_danger())
                            .hover(|s| s.bg(palette::surface_hover()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _w, cx| {
                                    this.delete_proxy_profile(&pid, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(lang.t("Delete", "删除")),
                    ),
            );
        }

        let probe_mode = self
            .active_session_info()
            .map(|s| s.proxy_mode)
            .unwrap_or_else(|| self.config.default_proxy_mode.clone());

        let mut probe_box = div().flex().flex_col().gap_1p5();
        if !self.probe_results.is_empty() {
            for r in &self.probe_results {
                probe_box = probe_box.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_2p5()
                        .py_1()
                        .rounded(px(5.0))
                        .bg(palette::app_bg())
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(palette::text_primary())
                                .child(r.target.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(if r.reachable {
                                    palette::status_running()
                                } else {
                                    palette::status_danger()
                                })
                                .child(if r.reachable {
                                    format!("OK · {} ms", r.latency_ms.unwrap_or(0))
                                } else {
                                    r.error.clone().unwrap_or_else(|| {
                                        lang.t("Unreachable", "不可达").to_string()
                                    })
                                }),
                        ),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .p_2p5()
                    .rounded(px(7.0))
                    .bg(palette::surface())
                    .border_1()
                    .border_color(palette::border())
                    .text_size(px(11.5))
                    .text_color(palette::text_secondary())
                    .child(sys_summary),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(mode_pill(
                        lang.t("Default: Follow Terminal", "默认：跟随终端"),
                        self.config.default_proxy_mode == ProxyMode::InheritShell,
                        cx.listener(|this, _, _w, cx| {
                            this.config.default_proxy_mode = ProxyMode::InheritShell;
                            this.save_config_now(cx);
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
                    .child(mode_pill(
                        lang.t("Default: System Proxy", "默认：系统代理"),
                        self.config.default_proxy_mode == ProxyMode::SyncSystem,
                        cx.listener(|this, _, _w, cx| {
                            this.config.default_proxy_mode = ProxyMode::SyncSystem;
                            this.save_config_now(cx);
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
                    .child(mode_pill(
                        lang.t("Default: Direct", "默认：直连"),
                        self.config.default_proxy_mode == ProxyMode::Direct,
                        cx.listener(|this, _, _w, cx| {
                            this.config.default_proxy_mode = ProxyMode::Direct;
                            this.save_config_now(cx);
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child(lang.t(
                        "CUSTOM PROXY PROFILES (HTTP / SOCKS5)",
                        "自定义代理配置（HTTP / SOCKS5）",
                    )),
            )
            .child(profiles_list)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .p_2p5()
                    .rounded(px(8.0))
                    .bg(palette::surface())
                    .border_1()
                    .border_color(palette::border())
                    .child(self.proxy_name_input.clone())
                    .child(self.proxy_url_input.clone())
                    .child(self.proxy_ca_input.clone())
                    .child(
                        div().flex().justify_end().child(
                            div()
                                .px_3()
                                .py_1()
                                .rounded(px(6.0))
                                .bg(palette::accent())
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette::app_bg())
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _w, cx| {
                                        this.add_proxy_profile(cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(lang.t("+ Add Profile", "+ 添加配置")),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::text_muted())
                            .child(lang.t(
                                "AI ENDPOINT DIAGNOSTICS (ON-DEMAND)",
                                "AI 接口连通性检测（按需）",
                            )),
                    )
                    .child(
                        div()
                            .px_2p5()
                            .py_1()
                            .rounded(px(6.0))
                            .bg(palette::accent_soft())
                            .border_1()
                            .border_color(palette::accent_border())
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(palette::accent())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _w, cx| {
                                    this.run_ai_endpoint_probes(probe_mode.clone(), cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(if self.probing {
                                lang.t("Probing...", "检测中…")
                            } else {
                                lang.t("Test AI Endpoints", "测试 AI 连通性")
                            }),
                    ),
            )
            .child(probe_box)
    }

    fn render_settings_remote(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.config.language;
        let chrome = self.chrome();
        let selected = match self.config.remote_control.preferred_transport {
            RemoteTransportKind::LanDirect => RemoteTransportKind::CloudflareTunnel,
            other => other,
        };
        let port_preview = self
            .remote_local_port_input
            .read(cx)
            .text()
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|&p| p >= 1024)
            .unwrap_or_else(|| self.config.remote_control.effective_fixed_local_port());

        let channels: [(RemoteTransportKind, &str, &str); 4] = [
            (
                RemoteTransportKind::CloudflareTunnel,
                lang.t("Auto (Zero-Config)", "自动零配置（默认）"),
                lang.t(
                    "localhost.run → cloudflared fallback",
                    "localhost.run → cloudflared 自动兜底",
                ),
            ),
            (
                RemoteTransportKind::Tailscale,
                lang.t("Tailscale (24/7 Private)", "Tailscale（固定私有 HTTPS）"),
                lang.t(
                    "tailscale serve · phone on same tailnet",
                    "tailscale serve · 手机需在同一 Tailscale 网络",
                ),
            ),
            (
                RemoteTransportKind::CloudflareNamed,
                lang.t("Cloudflare Fixed Domain", "Cloudflare 固定域名"),
                lang.t(
                    "Cloudflare Zero Trust Tunnel Token",
                    "Cloudflare Zero Trust Tunnel Token",
                ),
            ),
            (
                RemoteTransportKind::CustomUrl,
                lang.t(
                    "Custom Fixed Port (frp / ngrok / Nginx)",
                    "自定义固定端口（frp / ngrok / Caddy）",
                ),
                lang.t(
                    "127.0.0.1:<port> + your public HTTPS URL",
                    "127.0.0.1:<port> + 自有公网 HTTPS 入口",
                ),
            ),
        ];

        let mut channel_list = div().flex().flex_col().gap_1p5();
        for (kind, title, desc) in channels {
            let active = selected == kind;
            channel_list = channel_list.child(
                div()
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded(px(8.0))
                    .bg(if active {
                        palette::accent_soft()
                    } else {
                        palette::surface()
                    })
                    .border_1()
                    .border_color(if active {
                        palette::accent()
                    } else {
                        palette::border()
                    })
                    .cursor_pointer()
                    .hover(|s| s.border_color(palette::accent_border()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _w, cx| {
                            this.set_remote_transport(kind, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if active {
                                        palette::accent()
                                    } else {
                                        palette::text_primary()
                                    })
                                    .child(title),
                            )
                            .when(active, |d| {
                                d.child(
                                    div()
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette::accent())
                                        .child(lang.t("Selected", "当前已选")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(palette::text_muted())
                            .child(desc),
                    ),
            );
        }

        // Channel-specific config panel
        let config_panel: AnyElement = match selected {
            RemoteTransportKind::CloudflareTunnel | RemoteTransportKind::LanDirect => div()
                .p_3()
                .rounded(px(8.0))
                .bg(palette::surface())
                .border_1()
                .border_color(palette::border())
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette::text_primary())
                        .child(lang.t("Zero-Config Public Tunnel", "零配置公网隧道说明")),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette::text_secondary())
                        .child(lang.t(
                            "Uses localhost.run with cloudflared TCP/443 fallback; public reachability is checked before showing the QR code.",
                            "优先使用 localhost.run，失败时自动回退 cloudflared；展示二维码前会检查公网连通性。",
                        )),
                )
                .into_any_element(),

            RemoteTransportKind::Tailscale => {
                let (st_color, st_text) = if self.remote_tailscale_probing {
                    (
                        palette::diff_amber(),
                        lang.t("Checking local Tailscale…", "正在检测本机 Tailscale 状态…")
                            .to_string(),
                    )
                } else if let Some(ref p) = self.remote_tailscale_probe {
                    if p.binary.is_none() {
                        (
                            palette::text_muted(),
                            lang.t(
                                "Tailscale CLI not found on this computer. Install & sign in to Tailscale first.",
                                "未检测到本机 Tailscale CLI，请先安装并登录 Tailscale。",
                            )
                            .to_string(),
                        )
                    } else if !p.logged_in {
                        (
                            palette::diff_amber(),
                            lang.t(
                                "Tailscale is installed but not signed in / running.",
                                "已检测到 Tailscale，但当前未登录或未启动。",
                            )
                            .to_string(),
                        )
                    } else if let Some(ref dns) = p.dns_name {
                        let msg = if lang.is_zh() {
                            format!("已就绪 · 固定地址：https://{dns}")
                        } else {
                            format!("Ready · Fixed URL: https://{dns}")
                        };
                        (palette::status_running(), msg)
                    } else {
                        (
                            palette::diff_amber(),
                            lang.t(
                                "Signed in, but MagicDNS / HTTPS is not enabled in Tailscale Admin Console.",
                                "已登录 Tailscale，但尚未在管理后台开启 MagicDNS 与 HTTPS 证书。",
                            )
                            .to_string(),
                        )
                    }
                } else {
                    (
                        palette::text_muted(),
                        lang.t("Click Check Status to probe local Tailscale.", "点击重新检测以检查本机 Tailscale 状态。")
                            .to_string(),
                    )
                };

                div()
                    .p_3()
                    .rounded(px(8.0))
                    .bg(palette::surface())
                    .border_1()
                    .border_color(palette::border())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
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
                                    .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(st_color))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(palette::text_primary())
                                            .truncate()
                                            .child(st_text),
                                    ),
                            )
                            .child(mode_pill(
                                lang.t("Re-check", "重新检测"),
                                false,
                                cx.listener(|this, _, _w, cx| {
                                    this.probe_tailscale_async(cx);
                                    cx.stop_propagation();
                                }),
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(palette::text_muted())
                            .child(lang.t(
                                "Runs `tailscale serve` while active; cleaned up on stop.",
                                "运行时使用 `tailscale serve`，停止时自动清理。",
                            )),
                    )
                    .into_any_element()
            }

            RemoteTransportKind::CloudflareNamed => div()
                .p_3()
                .rounded(px(8.0))
                .bg(palette::surface())
                .border_1()
                .border_color(palette::border())
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette::text_muted())
                        .child(lang.t(
                            "CLOUDFLARE TUNNEL TOKEN",
                            "CLOUDFLARE TUNNEL TOKEN",
                        )),
                )
                .child(self.remote_cf_token_input.clone())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette::text_muted())
                                        .child(lang.t("BOUND HTTPS DOMAIN", "绑定的 HTTPS 域名")),
                                )
                                .child(self.remote_custom_url_input.clone()),
                        )
                        .child(
                            div()
                                .w(px(120.0))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette::text_muted())
                                        .child(lang.t("LOCAL PORT", "本机固定端口")),
                                )
                                .child(self.remote_local_port_input.clone()),
                        ),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(palette::text_muted())
                        .child(if lang.is_zh() {
                            format!(
                                "在 Cloudflare Zero Trust → Tunnels → Public Hostname 中，将 Service URL 指向 http://127.0.0.1:{port_preview} 即可。"
                            )
                        } else {
                            format!(
                                "In Cloudflare Zero Trust → Tunnels → Public Hostname, point the Service URL to http://127.0.0.1:{port_preview}."
                            )
                        }),
                )
                .into_any_element(),

            RemoteTransportKind::CustomUrl => {
                let ssh_projects: Vec<(String, String, String, Option<String>, bool)> = self
                    .config
                    .projects
                    .iter()
                    .filter_map(|p| match &p.target {
                        crate::models::WorkspaceTarget::Ssh {
                            host,
                            port,
                            identity_file,
                            use_keychain_password,
                            ..
                        } => {
                            let host_str = match port {
                                Some(pt) if *pt != 22 => format!("{host}:{pt}"),
                                _ => host.clone(),
                            };
                            Some((
                                p.id.clone(),
                                p.name.clone(),
                                host_str,
                                identity_file.clone(),
                                *use_keychain_password,
                            ))
                        }
                        _ => None,
                    })
                    .collect();

                let mut ssh_pills = div().flex().items_center().flex_wrap().gap_1();
                for (proj_id, name, host_str, id_file, use_kc) in ssh_projects {
                    ssh_pills = ssh_pills.child(
                        div()
                            .id(gpui::SharedString::from(format!("remote-ssh-fill-{proj_id}")))
                            .px_2()
                            .py(px(2.0))
                            .rounded(px(99.0))
                            .bg(palette::surface_hover())
                            .border_1()
                            .border_color(palette::border())
                            .cursor_pointer()
                            .text_size(px(10.0))
                            .text_color(palette::text_secondary())
                            .hover(|s| {
                                s.border_color(palette::accent_border())
                                    .text_color(palette::text_primary())
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _w, cx| {
                                    let h = host_str.clone();
                                    let idf = id_file.clone().unwrap_or_default();
                                    this.remote_ssh_host_input
                                        .update(cx, |ti, cx| ti.set_text(h, cx));
                                    this.remote_ssh_identity_input
                                        .update(cx, |ti, cx| ti.set_text(idf, cx));
                                    this.remote_ssh_use_keychain = use_kc;
                                    // Auto-suggest https://<ip-or-host> if public URL is still empty.
                                    if this
                                        .remote_custom_url_input
                                        .read(cx)
                                        .text()
                                        .trim()
                                        .is_empty()
                                    {
                                        if let Ok(parsed) =
                                            crate::remote_ssh::parse_ssh_target_input(
                                                &host_str, "",
                                            )
                                        {
                                            let bare_host = parsed
                                                .host
                                                .rsplit_once('@')
                                                .map(|(_, h)| h)
                                                .unwrap_or(&parsed.host);
                                            let url = format!("https://{bare_host}");
                                            this.remote_custom_url_input
                                                .update(cx, |ti, cx| ti.set_text(url, cx));
                                        }
                                    }
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child(format!(
                                "{} · {}",
                                lang.t("Use SSH", "复用"),
                                name
                            )),
                    );
                }

                let use_kc = self.remote_ssh_use_keychain;
                div()
                    .p_3()
                    .rounded(px(8.0))
                    .bg(palette::surface())
                    .border_1()
                    .border_color(palette::border())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette::text_muted())
                                            .child(lang.t(
                                                "PUBLIC HTTPS URL",
                                                "公网访问地址 (HTTPS)",
                                            )),
                                    )
                                    .child(self.remote_custom_url_input.clone()),
                            )
                            .child(
                                div()
                                    .w(px(120.0))
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette::text_muted())
                                            .child(lang.t("LOCAL PORT", "本机固定端口")),
                                    )
                                    .child(self.remote_local_port_input.clone()),
                            ),
                    )
                    .child(div().h(px(1.0)).w_full().bg(palette::border()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::text_secondary())
                                    .child(lang.t(
                                        "AUTO SSH REVERSE TUNNEL (VPS, OPTIONAL)",
                                        "自动托管 SSH 反向隧道（自有 VPS，可选）",
                                    )),
                            )
                            .child(ssh_pills),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(palette::text_muted())
                                            .child(lang.t("VPS HOST", "VPS 地址 (user@host[:port])")),
                                    )
                                    .child(self.remote_ssh_host_input.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(palette::text_muted())
                                            .child(lang.t(
                                                "SSH KEY PATH (OPTIONAL)",
                                                "私钥路径（可选）",
                                            )),
                                    )
                                    .child(self.remote_ssh_identity_input.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().child(self.remote_ssh_password_input.clone()))
                            .child(
                                div()
                                    .id("remote-ssh-use-keychain-toggle")
                                    .flex_shrink_0()
                                    .px_2p5()
                                    .py_1()
                                    .rounded(px(6.0))
                                    .cursor_pointer()
                                    .text_size(px(10.5))
                                    .border_1()
                                    .border_color(if use_kc {
                                        palette::accent_border()
                                    } else {
                                        palette::border()
                                    })
                                    .bg(if use_kc {
                                        palette::accent_soft()
                                    } else {
                                        palette::surface_hover()
                                    })
                                    .text_color(if use_kc {
                                        palette::accent()
                                    } else {
                                        palette::text_secondary()
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _w, cx| {
                                            this.remote_ssh_use_keychain =
                                                !this.remote_ssh_use_keychain;
                                            cx.notify();
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(if use_kc {
                                        lang.t("Keychain: ON", "钥匙串密码: 开")
                                    } else {
                                        lang.t("Keychain: OFF", "钥匙串密码: 关")
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(palette::text_muted())
                            .child(if lang.is_zh() {
                                format!(
                                    "填了 VPS 地址后，Breso 会自动托管 `ssh -R 127.0.0.1:{port_preview}:127.0.0.1:{port_preview}` 并在断线时重连（无需脚本）；留空则沿用外部 frpc / ngrok / Caddy。"
                                )
                            } else {
                                format!(
                                    "When VPS host is set, Breso manages `ssh -R 127.0.0.1:{port_preview}:127.0.0.1:{port_preview}` with auto-reconnect (no external script needed). Leave blank for external frpc/ngrok/Caddy."
                                )
                            }),
                    )
                    .into_any_element()
            }
        };

        let live_status_note = self.remote_control.as_ref().map(|rc| {
            let snap = rc.snapshot();
            let ch_tag = match snap.transport {
                RemoteTransportKind::CloudflareTunnel | RemoteTransportKind::LanDirect => {
                    lang.t("Auto", "自动")
                }
                RemoteTransportKind::Tailscale => "Tailscale",
                RemoteTransportKind::CloudflareNamed => "Cloudflare",
                RemoteTransportKind::CustomUrl => lang.t("Custom", "自定义端口"),
            };
            match snap.phase {
                RemoteServerPhase::Running => {
                    let url = snap.public_url.unwrap_or_default();
                    if lang.is_zh() {
                        format!(
                            "运行中 [{ch_tag}] · 127.0.0.1:{} → {}",
                            snap.local_port, url
                        )
                    } else {
                        format!(
                            "Running [{ch_tag}] · 127.0.0.1:{} → {}",
                            snap.local_port, url
                        )
                    }
                }
                RemoteServerPhase::Starting => {
                    if lang.is_zh() {
                        format!("连接中 [{ch_tag}]…")
                    } else {
                        format!("Connecting [{ch_tag}]…")
                    }
                }
                RemoteServerPhase::Error { detail, .. } => {
                    if lang.is_zh() {
                        format!("连接异常 [{ch_tag}]：{detail}")
                    } else {
                        format!("Error [{ch_tag}]: {detail}")
                    }
                }
                RemoteServerPhase::Stopped => lang.t("Stopped", "已停止").to_string(),
            }
        });

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child(lang.t("MOBILE REMOTE CHANNEL", "手机远程连接通道")),
            )
            .child(channel_list)
            .child(config_panel)
            .when_some(live_status_note, |d, note| {
                d.child(
                    div()
                        .px_2p5()
                        .py_1p5()
                        .rounded(px(6.0))
                        .bg(palette::surface())
                        .border_1()
                        .border_color(palette::border())
                        .font_family(self.font_family.clone())
                        .text_size(px(10.5))
                        .text_color(palette::text_secondary())
                        .truncate()
                        .child(note),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pt_1()
                    .child(
                        div()
                            .px_3p5()
                            .py_1p5()
                            .rounded(px(7.0))
                            .bg(chrome.cta_bg)
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(chrome.cta_fg)
                            .hover(|s| s.opacity(0.90))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.save_remote_settings_and_apply(true, window, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(lang.t("Save & Open QR", "保存并生成二维码")),
                    )
                    .child(preview_action_btn(
                        lang.t("Save Settings", "仅保存设置"),
                        false,
                        chrome,
                        cx.listener(|this, _, window, cx| {
                            this.save_remote_settings_and_apply(false, window, cx);
                            cx.stop_propagation();
                        }),
                    )),
            )
    }

    fn render_settings_external(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.config.language;
        let mut shells_row = div().flex().flex_wrap().items_center().gap_1p5();
        let auto_active = self.config.default_shell_override.is_none();
        shells_row = shells_row.child(mode_pill_owned(
            format!(
                "{} ({})",
                lang.t("Auto", "自动"),
                platform::default_shell_short_label()
            ),
            auto_active,
            cx.listener(|this, _, _w, cx| {
                this.set_default_shell_override(None, cx);
                cx.stop_propagation();
            }),
        ));
        for (label, cmd) in self.env.available_shells.clone() {
            let active = self.config.default_shell_override.as_deref() == Some(cmd.as_str());
            shells_row = shells_row.child(mode_pill_owned(
                label,
                active,
                cx.listener(move |this, _, _w, cx| {
                    this.set_default_shell_override(Some(cmd.clone()), cx);
                    cx.stop_propagation();
                }),
            ));
        }

        let candidate_terminals: Vec<ExternalTerminalKind> = if platform::IS_WINDOWS {
            vec![
                ExternalTerminalKind::WindowsTerminal,
                ExternalTerminalKind::PowerShell,
                ExternalTerminalKind::Wsl,
                ExternalTerminalKind::Custom,
            ]
        } else {
            vec![
                ExternalTerminalKind::Iterm2,
                ExternalTerminalKind::TerminalApp,
                ExternalTerminalKind::Ghostty,
                ExternalTerminalKind::Custom,
            ]
        };

        let mut kinds_row = div().flex().flex_wrap().items_center().gap_1p5();
        for kind in candidate_terminals {
            let active = self.config.terminal_config.default_external == kind;
            let k = kind.clone();
            kinds_row = kinds_row.child(mode_pill(
                external_kind_label(&kind),
                active,
                cx.listener(move |this, _, _w, cx| {
                    this.config.terminal_config.default_external = k.clone();
                    this.save_config_now(cx);
                    cx.notify();
                    cx.stop_propagation();
                }),
            ));
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child(lang.t("DEFAULT SHELL", "默认 SHELL")),
            )
            .child(shells_row)
            .child(
                div()
                    .mt_1()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child(lang.t("GIT WORKTREE ISOLATION", "GIT WORKTREE 隔离")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(mode_pill(
                        lang.t("Off (Default)", "关（默认）"),
                        !self.config.default_git_worktree,
                        cx.listener(|this, _, _w, cx| {
                            this.set_default_git_worktree(false, cx);
                            cx.stop_propagation();
                        }),
                    ))
                    .child(mode_pill(
                        lang.t("On — Isolate Automatically", "开 — 自动隔离到独立 Worktree"),
                        self.config.default_git_worktree,
                        cx.listener(|this, _, _w, cx| {
                            this.set_default_git_worktree(true, cx);
                            cx.stop_propagation();
                        }),
                    )),
            )
            .child(
                div()
                    .mt_1()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child(lang.t("DESKTOP NOTIFICATIONS", "系统桌面通知")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(mode_pill(
                        lang.t("On (Default)", "开（默认）"),
                        self.config.desktop_notifications,
                        cx.listener(|this, _, _w, cx| {
                            this.set_desktop_notifications(true, cx);
                            cx.stop_propagation();
                        }),
                    ))
                    .child(mode_pill(
                        lang.t("Off", "关"),
                        !self.config.desktop_notifications,
                        cx.listener(|this, _, _w, cx| {
                            this.set_desktop_notifications(false, cx);
                            cx.stop_propagation();
                        }),
                    )),
            )
            .child(
                div()
                    .mt_1()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child(lang.t("PREFERRED EXTERNAL TERMINAL HANDOFF", "首选外部终端接管")),
            )
            .child(kinds_row)
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child(lang.t(
                        "CUSTOM COMMAND TEMPLATE (OPTIONAL)",
                        "自定义外部终端命令模板（可选）",
                    )),
            )
            .child(self.custom_term_input.clone())
            .child(
                div().flex().justify_end().child(
                    div()
                        .px_3()
                        .py_1()
                        .rounded(px(6.0))
                        .bg(palette::accent())
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette::app_bg())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _w, cx| {
                                let val = this.custom_term_input.read(cx).text().trim().to_string();
                                this.config.terminal_config.custom_command_template =
                                    if val.is_empty() { None } else { Some(val) };
                                this.save_config_now(cx);
                                let msg = this.t("Terminal settings saved", "终端设置已保存");
                                this.set_toast(msg, false, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(lang.t("Save Template", "保存模板")),
                ),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_confirm_close_modal(
        &self,
        session_id: &str,
        title: &str,
        is_running: bool,
        worktree_path: Option<&str>,
        worktree_branch: Option<&str>,
        worktree_dirty: bool,
        max_w: Pixels,
        max_h: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let sid_keep = session_id.to_string();
        let sid_rm = session_id.to_string();
        let has_wt = worktree_path.is_some();

        let heading = if is_running && has_wt {
            lang.t(
                "Close Running Task & Worktree",
                "关闭运行中的任务与 Worktree",
            )
        } else if has_wt {
            lang.t("Close Isolated Worktree Task", "关闭 Worktree 隔离任务")
        } else {
            lang.t("Agent Still Running", "Agent 仍在运行")
        };

        let body_msg = if has_wt {
            let br = worktree_branch.unwrap_or("worktree");
            if lang.is_zh() {
                if worktree_dirty {
                    format!(
                        "“{title}” 运行在独立分支 {br} 中，且存在未提交的修改。关闭任务时保留还是移除该 Worktree？"
                    )
                } else {
                    format!("“{title}” 运行在独立分支 {br} 中。关闭任务时保留还是移除该 Worktree？")
                }
            } else if worktree_dirty {
                format!(
                    "“{title}” is isolated on branch {br} with uncommitted changes. Keep or remove its worktree?"
                )
            } else {
                format!("“{title}” is isolated on branch {br}. Keep or remove its worktree?")
            }
        } else if lang.is_zh() {
            format!("“{title}” 正在运行中，确定要停止其进程并关闭此任务吗？")
        } else {
            format!("“{title}” is actively running. Stop its process and close this task?")
        };

        let mut actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap_2()
            .child(
                div()
                    .px_3()
                    .py_1p5()
                    .rounded(px(6.0))
                    .bg(palette::surface())
                    .border_1()
                    .border_color(palette::border())
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(palette::text_primary())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.close_modal(window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(lang.t("Cancel", "取消")),
            );

        if has_wt {
            actions = actions
                .child(
                    div()
                        .px_3()
                        .py_1p5()
                        .rounded(px(6.0))
                        .bg(palette::surface())
                        .border_1()
                        .border_color(palette::accent_border())
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .text_color(palette::accent())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.force_close_session(&sid_keep, false, window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(lang.t("Close & Keep Worktree", "关闭并保留 Worktree")),
                )
                .child(
                    div()
                        .px_3()
                        .py_1p5()
                        .rounded(px(6.0))
                        .bg(palette::status_danger())
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette::text_primary())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.force_close_session(&sid_rm, true, window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(lang.t("Close & Remove Worktree", "关闭并删除 Worktree")),
                );
        } else {
            actions = actions.child(
                div()
                    .px_3()
                    .py_1p5()
                    .rounded(px(6.0))
                    .bg(palette::status_danger())
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_primary())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.force_close_session(&sid_keep, false, window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(lang.t("Stop & Close", "停止并关闭")),
            );
        }

        div()
            .w(px(430.0))
            .max_w(max_w)
            .max_h(max_h)
            .p_4()
            .rounded(px(12.0))
            .bg(palette::modal_bg())
            .border_1()
            .border_color(palette::border_strong())
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _w, cx| {
                    this.dismiss_team_pickers(cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_primary())
                    .child(heading),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(palette::text_secondary())
                    .child(body_msg),
            )
            .when(has_wt && worktree_dirty, |d| {
                d.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette::status_warn())
                        .child(lang.t(
                            "Warning: removing a dirty worktree permanently discards uncommitted edits in that directory.",
                            "提示：删除包含未提交改动的 Worktree 会丢弃该目录内尚未提交的修改。",
                        )),
                )
            })
            .child(actions)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_confirm_remove_project_modal(
        &self,
        project_id: &str,
        name: &str,
        session_count: usize,
        is_ssh: bool,
        max_w: Pixels,
        max_h: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let pid_rm = project_id.to_string();
        let heading = lang.t("Remove Project", "移除项目");
        let body_msg = if lang.is_zh() {
            let ssh_note = if is_ssh {
                " 并清理仅由该项目使用的 SSH 钥匙串密码"
            } else {
                ""
            };
            format!(
                "确定要从 Breso 移除“{name}”吗？这将关闭并删除该项目下的 {session_count} 条任务记录{ssh_note}（不会删除本地项目文件夹）。"
            )
        } else {
            let ssh_note = if is_ssh {
                " and remove any SSH keychain password not shared with other projects"
            } else {
                ""
            };
            format!(
                "Remove “{name}” from Breso? This will stop and delete {session_count} task record(s){ssh_note}. Your local project folder will not be deleted."
            )
        };

        div()
            .w(px(430.0))
            .max_w(max_w)
            .max_h(max_h)
            .p_4()
            .rounded(px(12.0))
            .bg(palette::modal_bg())
            .border_1()
            .border_color(palette::border_strong())
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _w, cx| {
                    this.dismiss_team_pickers(cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_primary())
                    .child(heading),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(palette::text_secondary())
                    .child(body_msg),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        div()
                            .px_3()
                            .py_1p5()
                            .rounded(px(6.0))
                            .bg(palette::surface())
                            .border_1()
                            .border_color(palette::border())
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(palette::text_primary())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.close_modal(window, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(lang.t("Cancel", "取消")),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_1p5()
                            .rounded(px(6.0))
                            .bg(palette::status_danger())
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::text_primary())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _w, cx| {
                                    this.remove_project(&pid_rm, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(lang.t("Remove Project", "确认移除")),
                    ),
            )
    }

    fn render_broadcast_modal(
        &self,
        targets: &[String],
        max_w: Pixels,
        max_h: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let infos = self.all_session_infos();
        let names: Vec<String> = targets
            .iter()
            .map(|id| {
                infos
                    .iter()
                    .find(|s| &s.id == id)
                    .map(|s| s.title.clone())
                    .unwrap_or_else(|| id[..id.len().min(8)].to_string())
            })
            .collect();
        let count = targets.len();
        let mut chips = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .max_h(px(72.0))
            .overflow_hidden();
        for name in names.iter().take(8) {
            chips = chips.child(
                div()
                    .px_2()
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .bg(palette::surface())
                    .border_1()
                    .border_color(palette::border())
                    .text_size(px(10.5))
                    .text_color(palette::text_secondary())
                    .truncate()
                    .child(name.clone()),
            );
        }
        if count > 8 {
            chips = chips.child(
                div()
                    .px_2()
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .bg(palette::accent_soft())
                    .text_size(px(10.5))
                    .text_color(palette::accent())
                    .child(format!("+{}", count - 8)),
            );
        }

        let heading = if lang.is_zh() {
            format!("广播给 {count} 个 Agent")
        } else if count == 1 {
            "Broadcast to 1 agent".to_string()
        } else {
            format!("Broadcast to {count} agents")
        };

        div()
            .w(px(500.0))
            .max_w(max_w)
            .max_h(max_h)
            .p_4()
            .rounded(px(12.0))
            .bg(palette::modal_bg())
            .border_1()
            .border_color(palette::border_strong())
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _w, cx| {
                    this.dismiss_team_pickers(cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_primary())
                    .child(heading),
            )
            .child(chips)
            .child(self.broadcast_input.clone())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        div()
                            .px_3()
                            .py_1p5()
                            .rounded(px(6.0))
                            .bg(palette::surface())
                            .border_1()
                            .border_color(palette::border())
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(palette::text_primary())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.close_modal(window, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(lang.t("Cancel", "取消")),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_1p5()
                            .rounded(px(6.0))
                            .bg(palette::accent())
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::app_bg())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    let text = this.broadcast_input.read(cx).text().to_string();
                                    if !text.trim().is_empty() {
                                        this.submit_broadcast_modal(text, window, cx);
                                    }
                                    cx.stop_propagation();
                                }),
                            )
                            .child(lang.t("Send to All", "发送给全部")),
                    ),
            )
    }

    fn render_file_preview_modal(
        &self,
        preview: &FilePreview,
        pretty_mode: bool,
        max_w: Pixels,
        max_h: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let chrome = self.chrome();
        let is_remote_preview = self
            .active_session_info()
            .is_some_and(|s| s.target.is_ssh());
        let code_lang = CodeLanguage::detect(&preview.name, &preview.content);
        let ft_color = file_type_color(&preview.name);
        let formatted_json = if code_lang.supports_json_format() {
            format_json_pretty(&preview.content)
        } else {
            None
        };
        let is_md_preview = code_lang.supports_markdown_preview() && pretty_mode;
        let is_json_formatted = formatted_json.is_some() && pretty_mode;
        let can_toggle_mode = code_lang.supports_markdown_preview() || formatted_json.is_some();

        let displayed_source: &str = if is_json_formatted {
            formatted_json.as_deref().unwrap_or(&preview.content)
        } else {
            &preview.content
        };
        let total_lines = displayed_source.lines().count();
        let size_label = format_bytes_short(preview.total_bytes);

        let content_copy = displayed_source.to_string();
        let path_copy = preview.path.clone();
        let path_open = preview.path.clone();
        let path_finder = preview.path.clone();
        let base_dir = std::path::Path::new(&preview.path)
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        let code_canvas_bg = if chrome.is_light {
            gpui::rgba(0xfafbfdff)
        } else {
            chrome.app_bg
        };

        let mut body_scroll = div()
            .id("file-preview-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .rounded(px(10.0))
            .bg(code_canvas_bg)
            .border_1()
            .border_color(chrome.border)
            .flex()
            .flex_col();

        if is_md_preview {
            body_scroll = body_scroll.p_5().gap_2p5();
            let blocks = parse_markdown_blocks(&preview.content);
            for block in blocks {
                body_scroll =
                    body_scroll.child(self.render_markdown_block(block, &base_dir, chrome, cx));
            }
        } else {
            body_scroll = body_scroll.py_2p5().px_1().gap(px(1.5));
            let highlight_lang = if is_json_formatted {
                CodeLanguage::Json
            } else {
                code_lang
            };
            let max_render_lines = 1200usize;
            for (idx, line) in displayed_source.lines().take(max_render_lines).enumerate() {
                let spans = highlight_code_line(line, highlight_lang, chrome.is_light);
                let mut code_row = div().flex_1().min_w_0().flex().flex_wrap().items_baseline();
                for (text, color) in spans {
                    code_row = code_row.child(div().text_color(color).child(text));
                }
                body_scroll = body_scroll.child(
                    div()
                        .flex()
                        .items_start()
                        .gap_3()
                        .px_2p5()
                        .py(px(0.5))
                        .rounded(px(3.0))
                        .hover(|s| s.bg(chrome.surface_hover))
                        .font_family(self.font_family.clone())
                        .text_size(px(12.0))
                        .line_height(px(18.5))
                        .child(
                            div()
                                .flex_shrink_0()
                                .w(px(40.0))
                                .pr_2()
                                .border_r_1()
                                .border_color(chrome.border)
                                .text_color(chrome.text_muted)
                                .text_size(px(11.0))
                                .child(format!("{:>4}", idx + 1)),
                        )
                        .child(code_row),
                );
            }
            if total_lines > max_render_lines {
                body_scroll = body_scroll.child(
                    div()
                        .px_3()
                        .pt_2()
                        .text_size(px(11.0))
                        .text_color(palette::status_warn())
                        .child(if lang.is_zh() {
                            format!(
                                "已渲染前 {max_render_lines} 行（共 {total_lines} 行）— 点击「打开 ↗」查看完整文件。"
                            )
                        } else {
                            format!(
                                "Showing first {max_render_lines} of {total_lines} lines — click Open ↗ to view full file."
                            )
                        }),
                );
            }
        }

        if preview.truncated {
            body_scroll = body_scroll.child(
                div()
                    .px_3()
                    .pt_2()
                    .text_size(px(11.0))
                    .text_color(palette::status_warn())
                    .child(if lang.is_zh() {
                        format!("仅加载前 256 KiB（共 {size_label}）— 点击「打开 ↗」查看完整文件。")
                    } else {
                        format!(
                            "Loaded first 256 KiB of {size_label} — click Open ↗ to view full file."
                        )
                    }),
            );
        }

        let lang_badge = if is_json_formatted {
            if lang.is_zh() {
                "JSON · 已格式化"
            } else {
                "JSON · FORMATTED"
            }
        } else if is_md_preview {
            if lang.is_zh() {
                "MARKDOWN · 预览"
            } else {
                "MARKDOWN · PREVIEW"
            }
        } else {
            code_lang.badge_label()
        };

        let git_change = self
            .workspace_activity
            .git_changes
            .iter()
            .find(|c| c.abs_path == preview.path)
            .map(|c| (c.rel_path.clone(), c.abs_path.clone(), c.kind));
        let mut right_actions = div().flex_shrink_0().flex().items_center().gap_1p5();

        if can_toggle_mode || git_change.is_some() {
            let mut seg = div()
                .flex()
                .items_center()
                .p(px(2.0))
                .rounded(px(7.0))
                .bg(chrome.surface)
                .border_1()
                .border_color(chrome.border)
                .gap(px(2.0));
            if let Some((rel, abs, kind)) = git_change {
                seg = seg.child(preview_seg_btn(
                    lang.t("Diff", "差异"),
                    false,
                    chrome,
                    cx.listener(move |this, _, _w, cx| {
                        this.open_git_diff_preview(&rel, &abs, kind, cx);
                        cx.stop_propagation();
                    }),
                ));
            }
            if can_toggle_mode {
                let (pretty_lbl, raw_lbl) = if code_lang.supports_markdown_preview() {
                    (lang.t("Preview", "预览"), lang.t("Source", "源码"))
                } else {
                    (lang.t("Formatted", "格式化"), lang.t("Raw", "原始"))
                };
                seg = seg
                    .child(preview_seg_btn(
                        pretty_lbl,
                        pretty_mode,
                        chrome,
                        cx.listener(|this, _, _w, cx| {
                            if let ActiveModal::FilePreview {
                                ref mut pretty_mode,
                                ..
                            } = this.modal
                            {
                                *pretty_mode = true;
                                cx.notify();
                            }
                            cx.stop_propagation();
                        }),
                    ))
                    .child(preview_seg_btn(
                        raw_lbl,
                        !pretty_mode,
                        chrome,
                        cx.listener(|this, _, _w, cx| {
                            if let ActiveModal::FilePreview {
                                ref mut pretty_mode,
                                ..
                            } = this.modal
                            {
                                *pretty_mode = false;
                                cx.notify();
                            }
                            cx.stop_propagation();
                        }),
                    ));
            } else {
                seg = seg.child(preview_seg_btn(
                    lang.t("Full File", "全文"),
                    true,
                    chrome,
                    |_, _w, cx| cx.stop_propagation(),
                ));
            }
            right_actions = right_actions.child(seg);
        }

        let can_browser_preview = !is_remote_preview && is_browser_previewable_path(&preview.path);
        let path_browser_preview = preview.path.clone();

        right_actions = right_actions
            .child(preview_action_btn(
                lang.t("Copy", "复制内容"),
                false,
                chrome,
                cx.listener(move |this, _, _w, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(content_copy.clone()));
                    let msg = this.t("Content copied", "已复制文件内容");
                    this.set_toast(msg, false, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(preview_action_btn(
                lang.t("Copy Path", "复制路径"),
                false,
                chrome,
                cx.listener(move |this, _, _w, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path_copy.clone()));
                    let msg = this.t("Path copied", "已复制路径");
                    this.set_toast(msg, false, cx);
                    cx.stop_propagation();
                }),
            ))
            .when(!is_remote_preview, |d| {
                d.child(preview_action_btn(
                    platform::file_manager_name(),
                    false,
                    chrome,
                    move |_, _w, cx| {
                        reveal_in_finder(&path_finder);
                        cx.stop_propagation();
                    },
                ))
                .when(can_browser_preview, |d2| {
                    let p_prev = path_browser_preview.clone();
                    d2.child(preview_action_btn(
                        lang.t("Preview in Browser ↗", "浏览器预览 ↗"),
                        true,
                        chrome,
                        cx.listener(move |this, _, _w, cx| {
                            match open_local_html_preview(std::path::Path::new(&p_prev)) {
                                Ok(url) => {
                                    let msg = if this.config.language.is_zh() {
                                        format!("已在浏览器打开本地静态预览：{url}")
                                    } else {
                                        format!("Opened live local preview: {url}")
                                    };
                                    this.set_toast(msg, false, cx);
                                }
                                Err(e) => {
                                    this.set_toast(e, true, cx);
                                }
                            }
                            cx.stop_propagation();
                        }),
                    ))
                })
                .child(preview_action_btn(
                    lang.t("Open ↗", "打开 ↗"),
                    !can_browser_preview,
                    chrome,
                    move |_, _w, cx| {
                        open_path_in_system(&path_open);
                        cx.stop_propagation();
                    },
                ))
            })
            .child(
                div()
                    .w(px(24.0))
                    .h(px(24.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(chrome.text_muted)
                    .hover(|s| s.bg(chrome.surface_hover).text_color(chrome.text_primary))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.close_modal(window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child("✕"),
            );

        div()
            .w(px(900.0))
            .max_w(max_w)
            .h(px(660.0))
            .max_h(max_h)
            .p_4()
            .rounded(px(14.0))
            .bg(chrome.surface_raised)
            .border_1()
            .border_color(chrome.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _w, cx| {
                    this.dismiss_team_pickers(cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .pb_2p5()
                    .border_b_1()
                    .border_color(chrome.border)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .flex_1()
                            .gap_0p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .w(px(8.0))
                                            .h(px(8.0))
                                            .rounded(px(99.0))
                                            .bg(ft_color),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(chrome.text_primary)
                                            .truncate()
                                            .child(preview.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .px_1p5()
                                            .py(px(1.5))
                                            .rounded(px(5.0))
                                            .bg(chrome.accent_soft)
                                            .border_1()
                                            .border_color(chrome.accent_border)
                                            .text_size(px(9.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(chrome.accent)
                                            .child(lang_badge),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(10.5))
                                            .text_color(chrome.text_muted)
                                            .child(format!("{total_lines} lines · {size_label}")),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(chrome.text_muted)
                                    .truncate()
                                    .child(preview.path.clone()),
                            ),
                    )
                    .child(right_actions),
            )
            .child(body_scroll)
    }

    fn render_markdown_block(
        &self,
        block: MdBlock,
        base_dir: &str,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match block {
            MdBlock::Heading { level, spans } => {
                let (size_px, pt_px, show_rule) = match level {
                    1 => (20.0, 4.0, true),
                    2 => (16.5, 10.0, true),
                    3 => (14.0, 8.0, false),
                    _ => (13.0, 6.0, false),
                };
                let mut h = div()
                    .pt(px(pt_px))
                    .pb(if show_rule { px(5.0) } else { px(1.0) })
                    .when(show_rule, |d| d.border_b_1().border_color(chrome.border))
                    .child(self.render_md_inline_row(
                        spans,
                        size_px,
                        FontWeight::BOLD,
                        if level >= 4 {
                            chrome.accent
                        } else {
                            chrome.text_primary
                        },
                        base_dir,
                        chrome,
                        cx,
                    ));
                if level == 1 {
                    h = h.mb_1();
                }
                h.into_any_element()
            }
            MdBlock::Paragraph(spans) => div()
                .child(self.render_md_inline_row(
                    spans,
                    13.0,
                    FontWeight::NORMAL,
                    chrome.text_secondary,
                    base_dir,
                    chrome,
                    cx,
                ))
                .into_any_element(),
            MdBlock::ListItem {
                indent,
                marker,
                spans,
            } => {
                let marker_col = if marker == "☑" {
                    palette::status_running()
                } else if marker == "☐" {
                    chrome.text_muted
                } else {
                    chrome.accent
                };
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .pl(px(8.0 + (indent as f32) * 16.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .min_w(px(16.0))
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(marker_col)
                            .child(marker),
                    )
                    .child(div().flex_1().min_w_0().child(self.render_md_inline_row(
                        spans,
                        13.0,
                        FontWeight::NORMAL,
                        chrome.text_secondary,
                        base_dir,
                        chrome,
                        cx,
                    )))
                    .into_any_element()
            }
            MdBlock::Blockquote(spans) => div()
                .my_0p5()
                .pl_3()
                .pr_3()
                .py_2()
                .rounded_r(px(6.0))
                .bg(chrome.surface)
                .border_l_2()
                .border_color(chrome.accent)
                .child(self.render_md_inline_row(
                    spans,
                    12.5,
                    FontWeight::NORMAL,
                    chrome.text_secondary,
                    base_dir,
                    chrome,
                    cx,
                ))
                .into_any_element(),
            MdBlock::HorizontalRule => div()
                .my_2()
                .h(px(1.0))
                .w_full()
                .bg(chrome.border_strong)
                .into_any_element(),
            MdBlock::CodeBlock {
                lang,
                lang_label,
                lines,
            } => {
                let code_raw = lines.join("\n");
                let mut code_body = div()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap(px(1.5))
                    .font_family(self.font_family.clone())
                    .text_size(px(12.0))
                    .line_height(px(18.0));
                for line in lines.iter().take(240) {
                    let tokens = highlight_code_line(line, lang, chrome.is_light);
                    let mut row = div().flex().flex_wrap().items_baseline();
                    for (t, c) in tokens {
                        row = row.child(div().text_color(c).child(t));
                    }
                    code_body = code_body.child(row);
                }
                div()
                    .my_1()
                    .rounded(px(8.0))
                    .bg(chrome.surface)
                    .border_1()
                    .border_color(chrome.border)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .bg(chrome.surface_raised)
                            .border_b_1()
                            .border_color(chrome.border)
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(chrome.text_muted)
                                    .child(lang_label),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .text_size(px(10.0))
                                    .text_color(chrome.text_muted)
                                    .hover(|s| {
                                        s.bg(chrome.surface_hover).text_color(chrome.text_primary)
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _w, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                code_raw.clone(),
                                            ));
                                            let msg = this.t("Code copied", "已复制代码块");
                                            this.set_toast(msg, false, cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(self.t("Copy", "复制")),
                            ),
                    )
                    .child(code_body)
                    .into_any_element()
            }
            MdBlock::Table { headers, rows } => {
                let mut header_row = div()
                    .flex()
                    .w_full()
                    .bg(chrome.surface)
                    .border_b_1()
                    .border_color(chrome.border_strong);
                for cell in headers {
                    header_row =
                        header_row.child(div().flex_1().min_w_0().px_2p5().py_1p5().child(
                            self.render_md_inline_row(
                                cell,
                                12.0,
                                FontWeight::SEMIBOLD,
                                chrome.text_primary,
                                base_dir,
                                chrome,
                                cx,
                            ),
                        ));
                }
                let mut table = div()
                    .my_1()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(chrome.border)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(header_row);

                for (r_idx, r) in rows.into_iter().enumerate() {
                    let mut row_div = div()
                        .flex()
                        .w_full()
                        .when(r_idx % 2 == 1, |d| d.bg(chrome.surface))
                        .border_t_1()
                        .border_color(chrome.border);
                    for cell in r {
                        row_div = row_div.child(div().flex_1().min_w_0().px_2p5().py_1p5().child(
                            self.render_md_inline_row(
                                cell,
                                12.0,
                                FontWeight::NORMAL,
                                chrome.text_secondary,
                                base_dir,
                                chrome,
                                cx,
                            ),
                        ));
                    }
                    table = table.child(row_div);
                }
                table.into_any_element()
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_md_inline_row(
        &self,
        spans: Vec<MdInline>,
        font_sz: f32,
        base_weight: FontWeight,
        base_color: gpui::Rgba,
        base_dir: &str,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_baseline()
            .gap_y(px(2.0))
            .text_size(px(font_sz))
            .line_height(px((font_sz * 1.55).max(19.0)));

        for span in spans {
            match span {
                MdInline::Plain(t) => {
                    row = row.child(
                        div()
                            .font_weight(base_weight)
                            .text_color(base_color)
                            .child(t),
                    );
                }
                MdInline::Bold(t) => {
                    row = row.child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(chrome.text_primary)
                            .child(t),
                    );
                }
                MdInline::Italic(t) => {
                    row = row.child(
                        div()
                            .font_weight(base_weight)
                            .text_color(chrome.text_muted)
                            .child(t),
                    );
                }
                MdInline::Code(t) => {
                    let code_bg = if chrome.is_light {
                        gpui::rgba(0xeef1f6ff)
                    } else {
                        gpui::rgba(0xffffff12)
                    };
                    row = row.child(
                        div()
                            .mx(px(2.0))
                            .px_1p5()
                            .py(px(0.5))
                            .rounded(px(4.0))
                            .bg(code_bg)
                            .border_1()
                            .border_color(chrome.border)
                            .font_family(self.font_family.clone())
                            .text_size(px((font_sz - 1.0).max(11.0)))
                            .text_color(chrome.accent)
                            .child(t),
                    );
                }
                MdInline::Link { label, url } => {
                    let url_click = url.clone();
                    let base_dir_click = base_dir.to_string();
                    let link_col = if chrome.is_light {
                        gpui::rgba(0x0369a1ff)
                    } else {
                        palette::link_blue()
                    };
                    row = row.child(
                        div()
                            .cursor_pointer()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(link_col)
                            .border_b_1()
                            .border_color(link_col)
                            .hover(|s| s.opacity(0.82))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _w, cx| {
                                    if is_safe_http_url(&url_click) {
                                        open_url_in_browser(&url_click);
                                    } else if let Some(local) = parse_file_uri(&url_click) {
                                        this.open_file_preview(&local.to_string_lossy(), cx);
                                    } else if !url_click.starts_with('#')
                                        && !base_dir_click.is_empty()
                                    {
                                        let target =
                                            url_click.split('#').next().unwrap_or(&url_click);
                                        let candidate =
                                            std::path::Path::new(&base_dir_click).join(target);
                                        if candidate.exists() {
                                            this.open_file_preview(
                                                &candidate.to_string_lossy(),
                                                cx,
                                            );
                                        }
                                    }
                                    cx.stop_propagation();
                                }),
                            )
                            .child(label),
                    );
                }
            }
        }
        row
    }

    fn render_file_diff_modal(
        &self,
        diff: &FileDiffPreview,
        max_w: Pixels,
        max_h: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let chrome = self.chrome();
        let code_lang = CodeLanguage::detect(&diff.name, "");
        let ft_color = file_type_color(&diff.name);
        let is_remote_diff = self
            .active_session_info()
            .is_some_and(|s| s.target.is_ssh());
        let path_full_pretty = diff.abs_path.clone();
        let path_full_raw = diff.abs_path.clone();
        let path_copy = diff.abs_path.clone();
        let path_open = diff.abs_path.clone();
        let path_finder = diff.abs_path.clone();
        let path_browser_preview = diff.abs_path.clone();
        let can_view_full = diff.kind != ChangeKind::Deleted;
        let can_browser_preview =
            can_view_full && !is_remote_diff && is_browser_previewable_path(&diff.abs_path);
        let diff_copy = diff
            .lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        let diff_canvas_bg = if chrome.is_light {
            gpui::rgba(0xfafbfdff)
        } else {
            chrome.app_bg
        };

        let mut lines_box = div()
            .id("file-diff-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2p5()
            .rounded(px(10.0))
            .bg(diff_canvas_bg)
            .border_1()
            .border_color(chrome.border)
            .flex()
            .flex_col()
            .gap(px(1.0));

        for line in &diff.lines {
            let (row_bg, accent_bar, txt_col) = match line.kind {
                DiffLineKind::Added => (
                    if chrome.is_light {
                        gpui::rgba(0x16a34a1a)
                    } else {
                        gpui::rgba(0x22c55e1c)
                    },
                    Some(gpui::rgba(0x22c55eff)),
                    if chrome.is_light {
                        gpui::rgba(0x15803dff)
                    } else {
                        gpui::rgba(0x4ade80ff)
                    },
                ),
                DiffLineKind::Removed => (
                    if chrome.is_light {
                        gpui::rgba(0xdc26261a)
                    } else {
                        gpui::rgba(0xef44441e)
                    },
                    Some(gpui::rgba(0xef4444ff)),
                    if chrome.is_light {
                        gpui::rgba(0xb91c1cff)
                    } else {
                        gpui::rgba(0xf87171ff)
                    },
                ),
                DiffLineKind::Hunk => (
                    if chrome.is_light {
                        gpui::rgba(0x0284c714)
                    } else {
                        gpui::rgba(0x38bdf818)
                    },
                    Some(gpui::rgba(0x38bdf8ff)),
                    if chrome.is_light {
                        gpui::rgba(0x0369a1ff)
                    } else {
                        gpui::rgba(0x38bdf8ff)
                    },
                ),
                DiffLineKind::Header => (gpui::rgba(0x00000000), None, chrome.text_muted),
                DiffLineKind::Context => (gpui::rgba(0x00000000), None, chrome.text_primary),
            };
            let mut row = div()
                .w_full()
                .px_2()
                .py(px(1.0))
                .rounded(px(3.0))
                .bg(row_bg)
                .when_some(accent_bar, |d, bar_col| {
                    d.border_l_2().border_color(bar_col)
                })
                .font_family(self.font_family.clone())
                .text_size(px(12.0))
                .line_height(px(18.0));

            if line.kind == DiffLineKind::Context && code_lang != CodeLanguage::Plain {
                let mut inner = div().flex().flex_wrap().items_baseline();
                for (tok, col) in highlight_code_line(&line.text, code_lang, chrome.is_light) {
                    inner = inner.child(div().text_color(col).child(tok));
                }
                row = row.child(inner);
            } else {
                row = row.text_color(txt_col).child(line.text.clone());
            }
            lines_box = lines_box.child(row);
        }

        if diff.truncated {
            lines_box = lines_box.child(
                div()
                    .pt_2()
                    .px_2()
                    .text_size(px(11.0))
                    .text_color(palette::status_warn())
                    .child(lang.t(
                        "Diff truncated at 1,200 lines — click Open ↗ to inspect full file.",
                        "Diff 仅展示前 1,200 行 — 点击「打开 ↗」查看完整文件。",
                    )),
            );
        }

        div()
            .w(px(900.0))
            .max_w(max_w)
            .h(px(660.0))
            .max_h(max_h)
            .p_4()
            .rounded(px(14.0))
            .bg(chrome.surface_raised)
            .border_1()
            .border_color(chrome.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _w, cx| {
                    this.dismiss_team_pickers(cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .pb_2p5()
                    .border_b_1()
                    .border_color(chrome.border)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .w(px(8.0))
                                            .h(px(8.0))
                                            .rounded(px(99.0))
                                            .bg(ft_color),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(chrome.text_primary)
                                            .child(diff.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .px_1p5()
                                            .py(px(1.5))
                                            .rounded(px(5.0))
                                            .bg(chrome.surface)
                                            .border_1()
                                            .border_color(chrome.border)
                                            .text_size(px(9.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(chrome.text_muted)
                                            .child(code_lang.badge_label()),
                                    )
                                    .when(diff.additions > 0, |d| {
                                        d.child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(palette::status_running_soft())
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(palette::status_running())
                                                .child(format!("+{}", diff.additions)),
                                        )
                                    })
                                    .when(diff.deletions > 0, |d| {
                                        d.child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(palette::status_danger_soft())
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(palette::status_danger())
                                                .child(format!("-{}", diff.deletions)),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(chrome.text_muted)
                                    .truncate()
                                    .child(diff.rel_path.clone()),
                            ),
                    )
                    .child({
                        let mut seg = div()
                            .flex()
                            .items_center()
                            .p(px(2.0))
                            .rounded(px(7.0))
                            .bg(chrome.surface)
                            .border_1()
                            .border_color(chrome.border)
                            .gap(px(2.0))
                            .child(preview_seg_btn(
                                lang.t("Diff", "差异"),
                                true,
                                chrome,
                                |_, _w, cx| cx.stop_propagation(),
                            ));
                        if can_view_full {
                            if code_lang.supports_markdown_preview()
                                || code_lang.supports_json_format()
                            {
                                let (pretty_lbl, raw_lbl) = if code_lang.supports_markdown_preview()
                                {
                                    (lang.t("Preview", "预览"), lang.t("Source", "源码"))
                                } else {
                                    (lang.t("Formatted", "格式化"), lang.t("Raw", "原始"))
                                };
                                seg = seg
                                    .child(preview_seg_btn(
                                        pretty_lbl,
                                        false,
                                        chrome,
                                        cx.listener(move |this, _, _w, cx| {
                                            this.open_file_preview_with_mode(
                                                &path_full_pretty,
                                                true,
                                                cx,
                                            );
                                            cx.stop_propagation();
                                        }),
                                    ))
                                    .child(preview_seg_btn(
                                        raw_lbl,
                                        false,
                                        chrome,
                                        cx.listener(move |this, _, _w, cx| {
                                            this.open_file_preview_with_mode(
                                                &path_full_raw,
                                                false,
                                                cx,
                                            );
                                            cx.stop_propagation();
                                        }),
                                    ));
                            } else {
                                seg = seg.child(preview_seg_btn(
                                    lang.t("Full File", "全文"),
                                    false,
                                    chrome,
                                    cx.listener(move |this, _, _w, cx| {
                                        this.open_file_preview_with_mode(
                                            &path_full_pretty,
                                            true,
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    }),
                                ));
                            }
                        }

                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_1p5()
                            .child(seg)
                            .child(preview_action_btn(
                                lang.t("Copy", "复制内容"),
                                false,
                                chrome,
                                cx.listener(move |this, _, _w, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        diff_copy.clone(),
                                    ));
                                    let msg = this.t("Diff copied", "已复制差异内容");
                                    this.set_toast(msg, false, cx);
                                    cx.stop_propagation();
                                }),
                            ))
                            .child(preview_action_btn(
                                lang.t("Copy Path", "复制路径"),
                                false,
                                chrome,
                                cx.listener(move |this, _, _w, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        path_copy.clone(),
                                    ));
                                    let msg = this.t("Path copied", "已复制路径");
                                    this.set_toast(msg, false, cx);
                                    cx.stop_propagation();
                                }),
                            ))
                            .when(can_view_full && !is_remote_diff, |d| {
                                d.child(preview_action_btn(
                                    platform::file_manager_name(),
                                    false,
                                    chrome,
                                    move |_, _w, cx| {
                                        reveal_in_finder(&path_finder);
                                        cx.stop_propagation();
                                    },
                                ))
                                .when(can_browser_preview, |d2| {
                                    let p_prev = path_browser_preview.clone();
                                    d2.child(preview_action_btn(
                                        lang.t("Preview in Browser ↗", "浏览器预览 ↗"),
                                        true,
                                        chrome,
                                        cx.listener(move |this, _, _w, cx| {
                                            match open_local_html_preview(std::path::Path::new(
                                                &p_prev,
                                            )) {
                                                Ok(url) => {
                                                    let msg = if this.config.language.is_zh() {
                                                        format!("已在浏览器打开本地静态预览：{url}")
                                                    } else {
                                                        format!("Opened live local preview: {url}")
                                                    };
                                                    this.set_toast(msg, false, cx);
                                                }
                                                Err(e) => {
                                                    this.set_toast(e, true, cx);
                                                }
                                            }
                                            cx.stop_propagation();
                                        }),
                                    ))
                                })
                                .child(preview_action_btn(
                                    lang.t("Open ↗", "打开 ↗"),
                                    !can_browser_preview,
                                    chrome,
                                    move |_, _w, cx| {
                                        open_path_in_system(&path_open);
                                        cx.stop_propagation();
                                    },
                                ))
                            })
                            .child(
                                div()
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(6.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(chrome.text_muted)
                                    .hover(|s| {
                                        s.bg(chrome.surface_hover).text_color(chrome.text_primary)
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.close_modal(window, cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child("✕"),
                            )
                    }),
            )
            .child(lines_box)
    }
}

fn format_bytes_short(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", (bytes as f64) / 1024.0)
    } else {
        format!("{:.1} MB", (bytes as f64) / (1024.0 * 1024.0))
    }
}

pub(crate) fn preview_seg_btn(
    label: &'static str,
    active: bool,
    chrome: ThemeChrome,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .px_2()
        .py(px(3.0))
        .rounded(px(5.0))
        .cursor_pointer()
        .text_size(px(11.0))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .bg(if active {
            chrome.accent
        } else {
            gpui::rgba(0x00000000)
        })
        .text_color(if active {
            chrome.accent_fg
        } else {
            chrome.text_secondary
        })
        .hover(move |s| {
            if active {
                s
            } else {
                s.bg(chrome.surface_hover).text_color(chrome.text_primary)
            }
        })
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label)
}

pub(crate) fn preview_action_btn(
    label: &'static str,
    primary: bool,
    chrome: ThemeChrome,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .px_2()
        .py(px(4.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .text_size(px(11.0))
        .font_weight(if primary {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .bg(if primary {
            chrome.accent
        } else {
            chrome.surface
        })
        .border_1()
        .border_color(if primary {
            chrome.accent
        } else {
            chrome.border
        })
        .text_color(if primary {
            chrome.accent_fg
        } else {
            chrome.text_secondary
        })
        .hover(move |s| {
            if primary {
                s.opacity(0.9)
            } else {
                s.bg(chrome.surface_hover).text_color(chrome.text_primary)
            }
        })
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label)
}

fn mode_pill_owned(
    label: String,
    active: bool,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .px_2p5()
        .py_1()
        .rounded(px(6.0))
        .cursor_pointer()
        .bg(if active {
            palette::accent_soft()
        } else {
            palette::surface()
        })
        .border_1()
        .border_color(if active {
            palette::accent_border()
        } else {
            palette::border()
        })
        .text_size(px(11.5))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(if active {
            palette::accent()
        } else {
            palette::text_secondary()
        })
        .hover(|s| s.bg(palette::surface_hover()))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label)
}

fn settings_nav_item(
    label: &'static str,
    active: bool,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .w_full()
        .px_2p5()
        .py_1p5()
        .rounded(px(6.0))
        .cursor_pointer()
        .bg(if active {
            palette::accent_soft()
        } else {
            gpui::rgba(0x00000000)
        })
        .border_1()
        .border_color(if active {
            palette::accent_border()
        } else {
            gpui::rgba(0x00000000)
        })
        .text_size(px(12.0))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(if active {
            palette::accent()
        } else {
            palette::text_secondary()
        })
        .hover(|s| s.bg(palette::surface_hover()))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label)
}

fn mode_pill_static(label: &'static str, active: bool) -> impl IntoElement {
    div()
        .px_2p5()
        .py_1()
        .rounded(px(6.0))
        .bg(if active {
            palette::accent_soft()
        } else {
            palette::surface()
        })
        .border_1()
        .border_color(if active {
            palette::accent_border()
        } else {
            palette::border()
        })
        .text_size(px(11.5))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(if active {
            palette::accent()
        } else {
            palette::text_muted()
        })
        .child(label)
}

fn mode_pill(
    label: &'static str,
    active: bool,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .px_2p5()
        .py_1()
        .rounded(px(6.0))
        .cursor_pointer()
        .bg(if active {
            palette::accent_soft()
        } else {
            palette::surface()
        })
        .border_1()
        .border_color(if active {
            palette::accent_border()
        } else {
            palette::border()
        })
        .text_size(px(11.5))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(if active {
            palette::accent()
        } else {
            palette::text_secondary()
        })
        .hover(|s| s.bg(palette::surface_hover()))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label)
}
