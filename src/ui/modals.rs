use crate::artifacts::{
    is_safe_http_url, open_path_in_system, open_url_in_browser, parse_file_uri, reveal_in_finder,
    ChangeKind, DiffLineKind, FileDiffPreview, FilePreview,
};
use crate::im_bot::ImBotStatus;
use crate::local_preview::{is_browser_previewable_path, open_local_html_preview};
use crate::models::{
    AgentHookKind, AppSkin, ExternalTerminalKind, ImBotKind, LaunchMode, ProxyMode, SessionStatus,
    UiLanguage,
};
use crate::platform;
use crate::pty_shell::FolderHistoryState;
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

        let pid_m1 = project_id.to_string();
        let pid_m2 = project_id.to_string();
        let pid_m3 = project_id.to_string();
        let pid_wt = project_id.to_string();
        let mode_wt = launch_mode.clone();
        let fh_m1 = folder_history.clone();
        let fh_m2 = folder_history.clone();
        let fh_m3 = folder_history.clone();
        let fh_wt = folder_history.clone();

        let mut card = div()
            .w(px(460.0))
            .max_w(max_w)
            .max_h(max_h.min(px(640.0)))
            .p_4()
            .rounded(px(12.0))
            .bg(palette::modal_bg())
            .border_1()
            .border_color(palette::border_strong())
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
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
                                    .child(if lang.is_zh() {
                                        format!("新建任务 · {project_name}")
                                    } else {
                                        format!("New Task · {project_name}")
                                    }),
                            )
                            .when_some(ssh_location, |d, loc| {
                                d.child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(gpui::rgba(0x06b6d422))
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(gpui::rgba(0x22d3eeff))
                                        .max_w(px(190.0))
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
            .child(self.new_task_title_input.clone())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .child(mode_pill(
                        lang.t("Continue or New", "继续或新建"),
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
                        lang.t("Pick History", "选择历史会话"),
                        launch_mode == LaunchMode::PickHistory,
                        cx.listener(move |this, _, _w, cx| {
                            this.modal = ActiveModal::NewTask {
                                project_id: pid_m2.clone(),
                                launch_mode: LaunchMode::PickHistory,
                                folder_history: fh_m2.clone(),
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
                    .when(is_git_repo && !is_ssh_project, |d| {
                        d.child(mode_pill(
                            if use_worktree {
                                lang.t("✓ Isolate in Git Worktree", "✓ Git Worktree 隔离")
                            } else {
                                lang.t("Git Worktree: off", "Git Worktree：关")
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
                        ))
                    }),
            )
            .when(is_git_repo && !is_ssh_project && use_worktree, |d| {
                d.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(palette::status_running())
                        .child(lang.t(
                            "Creates an isolated branch & directory under ~/.config/breso/worktrees/ so parallel agents never overwrite each other.",
                            "将在 ~/.config/breso/worktrees/ 创建独立分支与目录，多 Agent 并行绝不互相覆盖文件。",
                        )),
                )
            });

        let agents_max_h = (max_h - px(185.0)).clamp(px(140.0), px(360.0));
        let mut agents_list = div()
            .id("new-task-agents-scroll")
            .max_h(agents_max_h)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1p5();

        let pid_rescan = project_id.to_string();
        let installed_header_text = if is_ssh_project {
            match remote_probe {
                Some(RemoteAgentProbeState::Probing) => lang.t(
                    "INSTALLED AGENTS (SCANNING REMOTE HOST…)",
                    "已安装 AGENT（正在扫描远端主机…）",
                ),
                Some(RemoteAgentProbeState::Detected(_)) => lang.t(
                    "INSTALLED AGENTS (DETECTED ON REMOTE)",
                    "已安装 AGENT（远端主机已检测）",
                ),
                _ => lang.t(
                    "REMOTE CLI AGENTS (CONNECT ONCE TO AUTO-DETECT)",
                    "远端 CLI AGENT（首次连接后自动探测）",
                ),
            }
        } else {
            lang.t("INSTALLED AGENTS", "已安装 AGENT")
        };
        agents_list = agents_list.child(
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

        for agent in installed {
            let pid = project_id.to_string();
            let aid = agent.id.clone();
            let mode = launch_mode.clone();
            let (agent_fg, _) =
                agent_badge_colors_with_accent(&agent.id, agent.accent_color.as_deref());
            let cmd_preview = if agent.command.is_empty() {
                if is_ssh_project {
                    lang.t("Remote login shell", "远端登录 Shell").to_string()
                } else if lang.is_zh() {
                    format!("交互式 {}", platform::default_shell_short_label())
                } else {
                    format!("Interactive {}", platform::default_shell_short_label())
                }
            } else if launch_mode == LaunchMode::ContinueLast && !agent.resume_args.is_empty() {
                match (!is_ssh_project).then(|| {
                    folder_history
                        .get(&agent.id)
                        .copied()
                        .unwrap_or(FolderHistoryState::Unknown)
                }) {
                    Some(FolderHistoryState::HasHistory) => {
                        let args_str = match agent.id.as_str() {
                            "agy" => "--conversation <id>".to_string(),
                            "codex" => "resume <id>".to_string(),
                            "opencode" => "--session <id>".to_string(),
                            _ => agent.resume_args.join(" "),
                        };
                        if lang.is_zh() {
                            format!("{} {}（恢复本目录专属会话）", agent.command, args_str)
                        } else {
                            format!("{} {} (resume folder session)", agent.command, args_str)
                        }
                    }
                    Some(FolderHistoryState::NoHistory) => {
                        if lang.is_zh() {
                            format!("{}（当前目录无历史 · 新建）", agent.command)
                        } else {
                            format!("{} (no folder history · new)", agent.command)
                        }
                    }
                    _ => {
                        if lang.is_zh() {
                            format!("{}（继续或新建）", agent.command)
                        } else {
                            format!("{} (continue or new)", agent.command)
                        }
                    }
                }
            } else if launch_mode == LaunchMode::PickHistory && !agent.pick_args.is_empty() {
                format!("{} {}", agent.command, agent.pick_args.join(" "))
            } else if launch_mode == LaunchMode::PickHistory {
                if lang.is_zh() {
                    format!("{}（新建 · 进入后可用 /resume）", agent.command)
                } else {
                    format!("{} (fresh · use /resume inside)", agent.command)
                }
            } else if lang.is_zh() {
                format!("{}（在当前目录新建）", agent.command)
            } else {
                format!("{} (new in folder)", agent.command)
            };
            agents_list = agents_list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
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
                            .child(div().w(px(7.5)).h(px(7.5)).rounded(px(99.0)).bg(agent_fg))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette::text_primary())
                                    .child(agent.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette::text_muted())
                            .child(cmd_preview),
                    ),
            );
        }

        if !missing.is_empty() {
            agents_list = agents_list.child(
                div()
                    .mt_2()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child(lang.t("NOT INSTALLED", "未安装")),
            );
            for agent in missing {
                let pid = project_id.to_string();
                let install_cmd = agent.install_command.clone();
                let agent_name = agent.name.clone();
                agents_list = agents_list.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_3()
                        .py_2()
                        .rounded(px(8.0))
                        .bg(palette::app_bg())
                        .border_1()
                        .border_color(palette::border())
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(palette::text_secondary())
                                        .child(agent.name.clone()),
                                )
                                .when_some(install_cmd.clone(), |d, cmd| {
                                    d.child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(palette::text_muted())
                                            .max_w(px(290.0))
                                            .overflow_hidden()
                                            .child(cmd),
                                    )
                                }),
                        )
                        .when_some(install_cmd, |d, cmd| {
                            d.child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(5.0))
                                    .bg(palette::accent_soft())
                                    .border_1()
                                    .border_color(palette::accent_border())
                                    .cursor_pointer()
                                    .text_size(px(10.5))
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

        card = card.child(agents_list);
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
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::text_primary())
                                    .child(if is_editing {
                                        lang.t("Edit Remote SSH Connection", "编辑远程 SSH 连接")
                                    } else {
                                        lang.t("Connect Remote SSH Project", "连接远程 SSH 项目")
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(palette::text_muted())
                                    .child(if lang.is_zh() {
                                        format!(
                                            "零远端服务 · 密钥走 OpenSSH，可选密码安全存入 {}",
                                            platform::keychain_display_name()
                                        )
                                    } else {
                                        format!(
                                            "Zero remote server · Keys via OpenSSH, optional password in {}",
                                            platform::keychain_display_name()
                                        )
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
                                        "NAME (OPTIONAL — DEFAULTS TO FOLDER OR HOST)",
                                        "名称（可选 — 留空默认使用目录名或主机名）",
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
                                "AUTHENTICATION (OPTIONAL — LEAVE BLANK TO USE ~/.ssh/config OR SSH-AGENT)",
                                "认证方式（可选 — 留空默认复用 ~/.ssh/config 或 ssh-agent）",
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
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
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
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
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
                "No local iTerm2 profile detected (using classic iTerm2 Default Dark fallback).",
                "未检测到本机 iTerm2 配置（当前使用经典 iTerm2 默认暗色方案）。",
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
                            .child(lang.t(
                                "CONFIGURED CLI AGENTS (EDITABLE IN CONFIG.JSON)",
                                "已配置的 CLI AGENT（可在 config.json 中编辑）",
                            )),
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
                    .child(lang.t(
                        "ADD CUSTOM CLI AGENT (NO RECOMPILE NEEDED)",
                        "添加自定义 CLI AGENT（无需重新编译）",
                    )),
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
            (format!("{p}K"), "Clear terminal screen & scrollback"),
            (format!("{p}W"), "Close active task"),
            (
                "Shift+Enter".to_string(),
                "Soft newline inside coding agents",
            ),
            (
                format!("{s}+Click"),
                "Open HTTP/HTTPS URL in default browser",
            ),
            (
                "Double-click titlebar".to_string(),
                "Maximize / restore window",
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
                            .child(if lang.is_zh() {
                                format!("严格零遥测 · 配置仅保存在本地 {config_dir_str}")
                            } else {
                                format!(
                                    "Strictly zero telemetry · Config stored locally at {config_dir_str}"
                                )
                            }),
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

    /// Quick IM Bot Remote Control popover opened from the topbar smartphone icon.
    /// Zero public ports, zero flaky free tunnels — purely outbound IM Bot control & status.
    pub(crate) fn render_remote_control_modal(
        &self,
        max_w: Pixels,
        max_h: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let chrome = self.chrome();
        let im_snap = self.im_bot_manager.as_ref().map(|m| m.snapshot());
        let enabled_kinds: Vec<ImBotKind> = ImBotKind::ALL
            .into_iter()
            .filter(|&k| self.config.remote_control.im_bots.get(k).enabled)
            .collect();

        let body: AnyElement = if enabled_kinds.is_empty() {
            div()
                .w_full()
                .py_6()
                .px_4()
                .rounded(px(14.0))
                .bg(chrome.app_bg)
                .border_1()
                .border_color(chrome.border)
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .child(icon(IconKind::Smartphone, 26.0, chrome.accent))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(chrome.text_primary)
                        .child(lang.t(
                            "Control Agents from Your IM App",
                            "通过常用 IM 机器人远程操控 Agent",
                        )),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(chrome.text_muted)
                        .child(lang.t(
                            "Telegram · Feishu/Lark · Discord · Generic Webhook. 100% outbound — zero public ports, native mobile push alerts.",
                            "支持 Telegram、飞书/Lark、Discord、通用 Webhook。纯桌面出站建连，零公网端口暴露，自带原生锁屏推送与语音输入。",
                        )),
                )
                .child(
                    div()
                        .px_4()
                        .py_1p5()
                        .rounded(px(8.0))
                        .bg(chrome.cta_bg)
                        .shadow_sm()
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(chrome.cta_fg)
                        .hover(|s| s.opacity(0.90))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _w, cx| {
                                this.open_remote_settings(cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(lang.t("Configure IM Bots →", "去配置 IM 机器人 →")),
                )
                .into_any_element()
        } else {
            let mut rows = div().w_full().flex().flex_col().gap_1p5();
            for k in &enabled_kinds {
                let ch = self.config.remote_control.im_bots.get(*k);
                let st = im_snap
                    .as_ref()
                    .and_then(|s| s.statuses.get(k))
                    .cloned()
                    .unwrap_or(ImBotStatus::Stopped);
                let (dot_col, st_txt) = match st {
                    ImBotStatus::Online => (
                        palette::status_running(),
                        if *k == ImBotKind::Webhook {
                            lang.t("Ready", "就绪").to_string()
                        } else if lang.is_zh() {
                            format!("在线 · {} 已授权", ch.allowed_ids.len())
                        } else {
                            format!("Online · {} paired", ch.allowed_ids.len())
                        },
                    ),
                    ImBotStatus::Connecting => (
                        palette::diff_amber(),
                        lang.t("Connecting…", "连接中…").to_string(),
                    ),
                    ImBotStatus::Error(e) => (palette::status_danger(), e),
                    ImBotStatus::Stopped => {
                        (chrome.text_muted, lang.t("Stopped", "已停止").to_string())
                    }
                };
                let kind_click = *k;
                rows = rows.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(9.0))
                        .bg(chrome.app_bg)
                        .border_1()
                        .border_color(chrome.border)
                        .cursor_pointer()
                        .hover(|s| s.border_color(chrome.border_strong))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _w, cx| {
                                this.select_im_bot_kind(kind_click, cx);
                                this.open_remote_settings(cx);
                                cx.stop_propagation();
                            }),
                        )
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(dot_col))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(chrome.text_primary)
                                        .child(k.label(lang.is_zh())),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(chrome.text_secondary)
                                .truncate()
                                .child(st_txt),
                        ),
                );
            }

            let has_bidirectional = enabled_kinds.iter().any(|&k| k != ImBotKind::Webhook);
            let pair_box = im_snap.as_ref().filter(|_| has_bidirectional).map(|s| {
                let code = s.pairing_code.clone();
                let cmd_copy = format!("/pair {code}");
                div()
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded(px(9.0))
                    .bg(chrome.surface)
                    .border_1()
                    .border_color(chrome.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(chrome.text_muted)
                                    .child(lang.t(
                                        "1-time pairing code (send to your bot)",
                                        "一次性授权配对码（发给机器人）",
                                    )),
                            )
                            .child(
                                div()
                                    .font_family(self.font_family.clone())
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(chrome.accent)
                                    .child(format!("/pair {code}")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(preview_action_btn(
                                lang.t("Copy", "复制"),
                                false,
                                chrome,
                                cx.listener(move |this, _, _w, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        cmd_copy.clone(),
                                    ));
                                    let msg =
                                        this.t("Copied /pair command", "已复制 /pair 配对指令");
                                    this.set_toast(msg, false, cx);
                                    cx.stop_propagation();
                                }),
                            ))
                            .child(preview_action_btn(
                                lang.t("Rotate", "刷新"),
                                false,
                                chrome,
                                cx.listener(|this, _, _w, cx| {
                                    this.refresh_im_bot_pairing_code(cx);
                                    cx.stop_propagation();
                                }),
                            )),
                    )
            });

            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(rows)
                .when_some(pair_box, |d, el| d.child(el))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .pt_1()
                        .child(preview_action_btn(
                            lang.t("Manage Channels…", "管理通道设置…"),
                            false,
                            chrome,
                            cx.listener(|this, _, _w, cx| {
                                this.open_remote_settings(cx);
                                cx.stop_propagation();
                            }),
                        ))
                        .child(preview_action_btn(
                            lang.t("Reconnect All", "全部重连"),
                            false,
                            chrome,
                            cx.listener(|this, _, window, cx| {
                                this.restart_im_bot_manager(window, cx);
                                let msg =
                                    this.t("Reconnecting IM bots…", "正在重连已启用的 IM 机器人…");
                                this.set_toast(msg, false, cx);
                                cx.stop_propagation();
                            }),
                        )),
                )
                .into_any_element()
        };

        div()
            .w(px(380.0))
            .max_w(max_w)
            .max_h(max_h)
            .p_4()
            .rounded(px(16.0))
            .bg(chrome.surface_raised)
            .border_1()
            .border_color(chrome.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconKind::Smartphone, 15.5, chrome.accent))
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(chrome.text_primary)
                                    .child(lang.t("IM Remote Control", "IM 远程控制")),
                            ),
                    )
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
                    ),
            )
            .child(body)
    }

    fn render_settings_remote(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.config.language;
        let prevent_sleep = self.config.remote_control.prevent_sleep_while_active;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.render_settings_im_bots(cx))
            .child(
                div()
                    .p_3()
                    .rounded(px(8.0))
                    .bg(palette::surface())
                    .border_1()
                    .border_color(palette::border())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::text_primary())
                                    .child(lang.t(
                                        "Prevent Sleep While IM Bots Are Active",
                                        "IM 机器人运行时防止电脑休眠",
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(palette::text_muted())
                                    .child(lang.t(
                                        "Keeps macOS awake (`caffeinate -i`) so bots stay reachable when you step away.",
                                        "在 macOS 下自动运行防休眠守护，出门在外时确保机器人持续在线。",
                                    )),
                            ),
                    )
                    .child(mode_pill(
                        if prevent_sleep {
                            lang.t("On", "已开启")
                        } else {
                            lang.t("Off", "已关闭")
                        },
                        prevent_sleep,
                        cx.listener(|this, _, window, cx| {
                            this.toggle_remote_prevent_sleep(window, cx);
                            cx.stop_propagation();
                        }),
                    )),
            )
            .child(
                div()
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
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::text_muted())
                            .child(lang.t("SUPPORTED IM COMMANDS", "支持的 IM 远程指令")),
                    )
                    .child(
                        div()
                            .font_family(self.font_family.clone())
                            .text_size(px(10.5))
                            .text_color(palette::text_secondary())
                            .child(lang.t(
                                "/list · /use <num> · /tail · /diff · /projects · /new <proj> [agent] [prompt] · /yes /no /1 /2 /3 /stop · or send plain text directly",
                                "/list 查看任务 · /use <编号> 切换 · /tail 最新输出 · /diff 代码变更 · /projects 项目 · /new <项目> [agent] [指令] 新建 · /yes /no /1 /2 /3 /stop · 或直接发文字",
                            )),
                    ),
            )
    }

    fn render_settings_im_bots(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.config.language;
        let chrome = self.chrome();
        let kind = self.im_bot_selected_kind;
        let ch_cfg = self.config.remote_control.im_bots.get(kind);
        let im_snap = self.im_bot_manager.as_ref().map(|m| m.snapshot());

        let mut platform_row = div().flex().flex_wrap().items_center().gap_1p5();
        for k in ImBotKind::ALL {
            let active = k == kind;
            let k_cfg = self.config.remote_control.im_bots.get(k);
            let st_dot = im_snap
                .as_ref()
                .and_then(|s| s.statuses.get(&k))
                .map(|st| match st {
                    ImBotStatus::Online => palette::status_running(),
                    ImBotStatus::Connecting => palette::diff_amber(),
                    ImBotStatus::Error(_) => palette::status_danger(),
                    ImBotStatus::Stopped => palette::text_muted(),
                })
                .filter(|_| k_cfg.enabled);

            platform_row = platform_row.child(
                div()
                    .px_2p5()
                    .py_1()
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_1p5()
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
                    .hover(|s| s.border_color(palette::accent_border()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _w, cx| {
                            this.select_im_bot_kind(k, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .when_some(st_dot, |d, col| {
                        d.child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(col))
                    })
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if active {
                                palette::accent()
                            } else {
                                palette::text_primary()
                            })
                            .child(k.label(lang.is_zh())),
                    ),
            );
        }

        let (primary_lbl, secondary_lbl_opt, setup_hint) = match kind {
            ImBotKind::Telegram => (
                lang.t("BOT TOKEN (FROM @BOTFATHER)", "BOT TOKEN（来自 @BotFather）"),
                Some(lang.t(
                    "OPTIONAL HTTP PROXY (E.G. HTTP://127.0.0.1:7897)",
                    "可选 HTTP 代理（例如 http://127.0.0.1:7897，直连可留空）",
                )),
                lang.t(
                    "Uses outbound HTTPS Long Polling (zero public URL needed). Supports inline approval buttons.",
                    "桌面端主动 HTTPS 长轮询（无需公网域名），支持原生审批按钮与锁屏通知。",
                ),
            ),
            ImBotKind::Feishu => (
                lang.t("APP ID (CLI_...)", "APP ID（cli_...）"),
                Some(lang.t("APP SECRET", "APP SECRET")),
                lang.t(
                    "Outbound Long Connection WebSocket + Interactive Card buttons (zero public server needed).",
                    "走飞书官方长连接出站通道，支持原生交互式卡片与按钮审批（无需任何公网服务器）。",
                ),
            ),
            ImBotKind::Discord => (
                lang.t("BOT TOKEN (DISCORD DEVELOPER PORTAL)", "BOT TOKEN（Discord 开发者后台）"),
                None,
                lang.t(
                    "Enable 'Message Content Intent' in Bot settings. Uses outbound Gateway WebSocket with interactive buttons.",
                    "需在 Discord Bot 设置中开启 Message Content Intent；走桌面出站 Gateway 长连接，支持按钮审批。",
                ),
            ),
            ImBotKind::Webhook => (
                lang.t(
                    "WEBHOOK URL (WECOM / DINGTALK / FEISHU / CUSTOM)",
                    "WEBHOOK 地址（支持企微群机器人 / 钉钉 / 飞书 / 自定义 JSON）",
                ),
                None,
                lang.t(
                    "1-way push alerts when any background agent waits for approval or finishes a turn (auto-detects WeCom markdown).",
                    "单向推送提醒：后台 Agent 等待审批或完成任务时自动发送通知，自动适配企业微信 Markdown 格式。",
                ),
            ),
        };

        let cur_status = im_snap
            .as_ref()
            .and_then(|s| s.statuses.get(&kind))
            .cloned()
            .unwrap_or(ImBotStatus::Stopped);
        let (st_col, st_lbl) = match &cur_status {
            ImBotStatus::Online => (
                palette::status_running(),
                lang.t("Online", "在线").to_string(),
            ),
            ImBotStatus::Connecting => (
                palette::diff_amber(),
                lang.t("Connecting…", "连接中…").to_string(),
            ),
            ImBotStatus::Error(e) => (
                palette::status_danger(),
                if lang.is_zh() {
                    format!("异常：{e}")
                } else {
                    format!("Error: {e}")
                },
            ),
            ImBotStatus::Stopped => (
                palette::text_muted(),
                lang.t("Stopped", "未启用").to_string(),
            ),
        };

        let pair_code_opt = im_snap
            .as_ref()
            .map(|s| s.pairing_code.clone())
            .filter(|_| kind != ImBotKind::Webhook && ch_cfg.enabled);

        let vault_name = platform::keychain_display_name();
        let vault_badge = if lang.is_zh() {
            format!("🔒 {vault_name} 加密存储")
        } else {
            format!("🔒 Stored in {vault_name}")
        };
        let reveal_lbl = if self.im_bot_reveal_secrets {
            lang.t("Hide", "隐藏")
        } else {
            lang.t("Show", "显示")
        };

        struct GuideStep<'a> {
            title: &'a str,
            detail: &'a str,
            copy_chips: &'a [&'static str],
        }

        let (guide_summary, portal_opt, guide_steps): (
            &str,
            Option<(&str, &str)>,
            Vec<GuideStep<'_>>,
        ) = match kind {
            ImBotKind::Telegram => (
                lang.t("Setup Guide · 3 steps (~30s)", "配置步骤 · 3 步（约 30 秒）"),
                Some((
                    lang.t("Open @BotFather ↗", "打开 @BotFather ↗"),
                    "https://t.me/BotFather",
                )),
                vec![
                    GuideStep {
                        title: lang.t("Create bot via @BotFather", "通过 @BotFather 创建机器人"),
                        detail: lang.t(
                            "Send /newbot and copy the returned HTTP API Token.",
                            "私聊官方 @BotFather 发送 /newbot，复制返回的 Bot Token。",
                        ),
                        copy_chips: &["/newbot"],
                    },
                    GuideStep {
                        title: lang.t("Paste Token & Enable", "填入 Token 并启动"),
                        detail: lang.t(
                            "Optionally add a local HTTP proxy (e.g. http://127.0.0.1:7897) if behind a firewall.",
                            "国内网络可在第二栏填本地 HTTP 代理（如 http://127.0.0.1:7897），然后点击启动。",
                        ),
                        copy_chips: &[],
                    },
                    GuideStep {
                        title: lang.t("Pair in private chat", "私聊机器人完成配对"),
                        detail: lang.t(
                            "Send the 6-digit /pair <CODE> shown below to your bot.",
                            "打开刚才创建的机器人私聊窗口，发送下方显示的 6 位 /pair <配对码>。",
                        ),
                        copy_chips: &[],
                    },
                ],
            ),
            ImBotKind::Feishu => {
                let (portal_lbl, portal_url) = if ch_cfg.international {
                    (
                        lang.t("Open Lark Console ↗", "打开 Lark 开放平台 ↗"),
                        "https://open.larksuite.com/app",
                    )
                } else {
                    (
                        lang.t("Open Feishu Console ↗", "打开飞书开放平台 ↗"),
                        "https://open.feishu.cn/app",
                    )
                };
                (
                    lang.t("Setup Guide · 4 steps (~3 min)", "配置步骤 · 4 步（约 3 分钟）"),
                    Some((portal_lbl, portal_url)),
                    vec![
                        GuideStep {
                            title: lang.t("Create Custom App & enable Bot", "创建自建应用并开启机器人"),
                            detail: lang.t(
                                "Add the 'Bot' capability, then copy App ID & App Secret below and click Enable FIRST.",
                                "在「添加应用能力」开启机器人；复制 App ID 与 App Secret 填入下方，先点击启动建立长连接。",
                            ),
                            copy_chips: &[],
                        },
                        GuideStep {
                            title: lang.t("Grant 3 messaging permissions", "在「权限管理」开通 3 项权限（点标签复制）"),
                            detail: lang.t(
                                "No extra permission is needed for card button callbacks.",
                                "卡片按钮无需额外权限，仅需以下 3 项基础消息权限：",
                            ),
                            copy_chips: &[
                                "im:message",
                                "im:message.p2p_msg:readonly",
                                "im:message:send_as_bot",
                            ],
                        },
                        GuideStep {
                            title: lang.t("Subscribe Event & Card Callback (Long Connection)", "在「事件与回调」开启长连接并添加 2 项"),
                            detail: lang.t(
                                "Choose 'Long Connection' in BOTH Event Subscriptions & Callbacks (Breso must be Online first).",
                                "「事件配置」与「回调配置」均选「使用长连接」：前者加消息事件，后者加卡片按钮回调（需先启动 Breso）：",
                            ),
                            copy_chips: &["im.message.receive_v1", "card.action.trigger"],
                        },
                        GuideStep {
                            title: lang.t("Publish version & pair", "发布版本并私聊配对"),
                            detail: lang.t(
                                "Create & publish an app version in Version Management, then DM your bot with /pair <CODE>.",
                                "在「版本管理与发布」创建并发布版本（发布后生效），再在飞书私聊机器人发 /pair <配对码>。",
                            ),
                            copy_chips: &[],
                        },
                    ],
                )
            }
            ImBotKind::Discord => (
                lang.t("Setup Guide · 4 steps (~3 min)", "配置步骤 · 4 步（约 3 分钟）"),
                Some((
                    lang.t("Open Discord Portal ↗", "打开 Discord 开发者后台 ↗"),
                    "https://discord.com/developers/applications",
                )),
                vec![
                    GuideStep {
                        title: lang.t("Create Application → Bot tab", "新建 Application 并进入 Bot 页"),
                        detail: lang.t(
                            "Click New Application in Discord Developer Portal and open Bot.",
                            "在 Discord Developer Portal 点击 New Application，切换到左侧 Bot 页签。",
                        ),
                        copy_chips: &[],
                    },
                    GuideStep {
                        title: lang.t("Enable Intent & copy Token", "开启特权开关并复制 Token"),
                        detail: lang.t(
                            "Turn ON Privileged Intent below, save, then reset & copy the Bot Token.",
                            "务必开启下方的特权 Intent 并保存，随后重置并复制 Bot Token：",
                        ),
                        copy_chips: &["MESSAGE CONTENT INTENT"],
                    },
                    GuideStep {
                        title: lang.t("Invite Bot to your private Server", "将机器人邀进你的私有 Server"),
                        detail: lang.t(
                            "OAuth2 → URL Generator: check 'bot', Send Messages & Read Message History.",
                            "在 OAuth2 → URL Generator 勾选 bot、Send Messages 与 Read Message History，打开链接邀请。",
                        ),
                        copy_chips: &[],
                    },
                    GuideStep {
                        title: lang.t("Enable & pair", "填入 Token 启动并配对"),
                        detail: lang.t(
                            "Paste Token below, click Enable, then send /pair <CODE> in channel or DM.",
                            "粘贴 Token 并点击启动，在频道或私聊发送下方 6 位 /pair <配对码>。",
                        ),
                        copy_chips: &[],
                    },
                ],
            ),
            ImBotKind::Webhook => (
                lang.t("Setup Guide · 2 steps (~30s)", "配置步骤 · 2 步（约 30 秒）"),
                None,
                vec![
                    GuideStep {
                        title: lang.t("Create Custom Group Robot", "添加群自定义机器人"),
                        detail: lang.t(
                            "Copy the Webhook URL from WeCom, DingTalk, Feishu, or any HTTP endpoint.",
                            "在企业微信 / 钉钉 / 飞书群添加「自定义机器人」，复制 Webhook 地址。",
                        ),
                        copy_chips: &[],
                    },
                    GuideStep {
                        title: lang.t("Paste URL & Enable", "粘贴并启动"),
                        detail: lang.t(
                            "Breso automatically pushes formatted alerts when any agent waits for approval.",
                            "后台 Agent 等待审批或完成任务时自动推送提醒（自动适配企微 Markdown）。",
                        ),
                        copy_chips: &[],
                    },
                ],
            ),
        };

        let mut guide_rows = div().flex().flex_col().gap_2().pt_2();
        for (idx, step) in guide_steps.into_iter().enumerate() {
            let mut chips_row = div().flex().flex_wrap().items_center().gap_1().pt_0p5();
            let has_chips = !step.copy_chips.is_empty();
            for &chip in step.copy_chips {
                chips_row = chips_row.child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded(px(4.5))
                        .bg(palette::surface())
                        .border_1()
                        .border_color(palette::border())
                        .cursor_pointer()
                        .hover(|s| s.border_color(palette::accent()))
                        .font_family(self.font_family.clone())
                        .text_size(px(9.5))
                        .text_color(palette::accent())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _w, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(chip.to_string()));
                                let msg = if this.config.language.is_zh() {
                                    format!("已复制：{chip}")
                                } else {
                                    format!("Copied: {chip}")
                                };
                                this.set_toast(msg, false, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(format!("{chip} ⧉")),
                );
            }
            guide_rows = guide_rows.child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .mt(px(1.0))
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded_full()
                            .bg(palette::accent_soft())
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette::accent())
                            .child(format!("{}", idx + 1)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::text_primary())
                                    .child(step.title),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .line_height(px(14.5))
                                    .text_color(palette::text_muted())
                                    .child(step.detail),
                            )
                            .when(has_chips, |d| d.child(chips_row)),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child(lang.t(
                        "OUTBOUND IM BOT CHANNELS (ZERO PUBLIC PORTS · NATIVE MOBILE PUSH · 4 CHANNELS)",
                        "出站 IM 机器人通道（零公网端口 · 原生锁屏推送 · 4 大通道）",
                    )),
            )
            .child(platform_row)
            .child(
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
                                    .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(st_col))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette::text_primary())
                                            .truncate()
                                            .child(format!(
                                                "{} · {}",
                                                kind.label(lang.is_zh()),
                                                st_lbl
                                            )),
                                    ),
                            )
                            .when(kind == ImBotKind::Feishu, |d| {
                                d.child(mode_pill(
                                    if ch_cfg.international {
                                        "Lark (larksuite.com)"
                                    } else {
                                        lang.t("Feishu (feishu.cn)", "飞书国内 (feishu.cn)")
                                    },
                                    ch_cfg.international,
                                    cx.listener(|this, _, _w, cx| {
                                        this.toggle_im_bot_international(cx);
                                        cx.stop_propagation();
                                    }),
                                ))
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(palette::text_muted())
                            .child(setup_hint),
                    )
                    .child(
                        div()
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(6.5))
                            .bg(palette::app_bg())
                            .border_1()
                            .border_color(palette::border())
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _w, cx| {
                                            this.toggle_im_bot_guide(cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette::text_primary())
                                            .child(if self.im_bot_guide_expanded {
                                                "▾"
                                            } else {
                                                "▸"
                                            })
                                            .child(guide_summary),
                                    )
                                    .when_some(portal_opt, |d, (p_lbl, p_url)| {
                                        d.child(
                                            div()
                                                .px_2()
                                                .py_0p5()
                                                .rounded(px(5.0))
                                                .bg(palette::surface())
                                                .border_1()
                                                .border_color(palette::border())
                                                .cursor_pointer()
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(palette::accent())
                                                .hover(|s| s.border_color(palette::accent()))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(move |_, _, _w, cx| {
                                                        platform::open_url_in_browser(p_url);
                                                        cx.stop_propagation();
                                                    }),
                                                )
                                                .child(p_lbl),
                                        )
                                    }),
                            )
                            .when(self.im_bot_guide_expanded, |d| d.child(guide_rows)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette::text_muted())
                                            .child(primary_lbl),
                                    )
                                    .when(kind.primary_is_secret(), |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .child(
                                                    div()
                                                        .text_size(px(9.5))
                                                        .text_color(palette::text_muted())
                                                        .child(vault_badge.clone()),
                                                )
                                                .child(preview_action_btn(
                                                    reveal_lbl,
                                                    self.im_bot_reveal_secrets,
                                                    chrome,
                                                    cx.listener(|this, _, _w, cx| {
                                                        this.toggle_im_bot_reveal_secrets(cx);
                                                        cx.stop_propagation();
                                                    }),
                                                )),
                                        )
                                    }),
                            )
                            .child(self.im_bot_primary_input.clone()),
                    )
                    .when_some(secondary_lbl_opt, |d, lbl| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(palette::text_muted())
                                                .child(lbl),
                                        )
                                        .when(kind.secondary_is_secret(), |dd| {
                                            dd.child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .child(
                                                        div()
                                                            .text_size(px(9.5))
                                                            .text_color(palette::text_muted())
                                                            .child(vault_badge.clone()),
                                                    )
                                                    .child(preview_action_btn(
                                                        reveal_lbl,
                                                        self.im_bot_reveal_secrets,
                                                        chrome,
                                                        cx.listener(|this, _, _w, cx| {
                                                            this.toggle_im_bot_reveal_secrets(cx);
                                                            cx.stop_propagation();
                                                        }),
                                                    )),
                                            )
                                        }),
                                )
                                .child(self.im_bot_secondary_input.clone()),
                        )
                    })
                    .when_some(pair_code_opt, |d, code| {
                        let cmd_copy = format!("/pair {code}");
                        let paired_cnt = ch_cfg.allowed_ids.len();
                        d.child(
                            div()
                                .px_2p5()
                                .py_1p5()
                                .rounded(px(6.5))
                                .bg(palette::app_bg())
                                .border_1()
                                .border_color(palette::border())
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_0p5()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .font_family(self.font_family.clone())
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(palette::accent())
                                                .child(if lang.is_zh() {
                                                    format!("向机器人发送：/pair {code}")
                                                } else {
                                                    format!("Send to bot: /pair {code}")
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.0))
                                                .text_color(palette::text_muted())
                                                .child(if lang.is_zh() {
                                                    format!("已授权 {paired_cnt} 个账号（未配对陌生人无法操作）")
                                                } else {
                                                    format!("{paired_cnt} authorized chat(s) — strangers are blocked")
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(preview_action_btn(
                                            lang.t("Copy", "复制"),
                                            false,
                                            chrome,
                                            cx.listener(move |this, _, _w, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    cmd_copy.clone(),
                                                ));
                                                let msg = this.t(
                                                    "Copied /pair command",
                                                    "已复制 /pair 配对指令",
                                                );
                                                this.set_toast(msg, false, cx);
                                                cx.stop_propagation();
                                            }),
                                        ))
                                        .child(preview_action_btn(
                                            lang.t("Rotate", "刷新"),
                                            false,
                                            chrome,
                                            cx.listener(|this, _, _w, cx| {
                                                this.refresh_im_bot_pairing_code(cx);
                                                cx.stop_propagation();
                                            }),
                                        ))
                                        .when(paired_cnt > 0, |dd| {
                                            dd.child(preview_action_btn(
                                                lang.t("Revoke", "解绑"),
                                                false,
                                                chrome,
                                                cx.listener(|this, _, window, cx| {
                                                    this.clear_im_bot_paired_users(window, cx);
                                                    cx.stop_propagation();
                                                }),
                                            ))
                                        }),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .pt_1()
                            .child(mode_pill(
                                if ch_cfg.push_on_attention {
                                    lang.t("Auto-push Waiting Alerts: On", "待审批自动推送：开")
                                } else {
                                    lang.t("Auto-push Waiting Alerts: Off", "待审批自动推送：关")
                                },
                                ch_cfg.push_on_attention,
                                cx.listener(|this, _, _w, cx| {
                                    this.toggle_im_bot_push_attention(cx);
                                    cx.stop_propagation();
                                }),
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .when(ch_cfg.enabled, |d| {
                                        d.child(preview_action_btn(
                                            lang.t("Disable", "停用"),
                                            false,
                                            chrome,
                                            cx.listener(|this, _, window, cx| {
                                                this.save_and_toggle_im_bot(false, window, cx);
                                                cx.stop_propagation();
                                            }),
                                        ))
                                    })
                                    .child(
                                        div()
                                            .px_3()
                                            .py_1()
                                            .rounded(px(6.5))
                                            .bg(chrome.cta_bg)
                                            .cursor_pointer()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(chrome.cta_fg)
                                            .hover(|s| s.opacity(0.90))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, window, cx| {
                                                    this.save_and_toggle_im_bot(true, window, cx);
                                                    cx.stop_propagation();
                                                }),
                                            )
                                            .child(if ch_cfg.enabled {
                                                lang.t("Save & Reconnect", "保存并重连")
                                            } else {
                                                lang.t("Save & Enable", "保存并启用")
                                            }),
                                    ),
                            ),
                    ),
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
                    .child(lang.t(
                        "DEFAULT SHELL (NEW TASKS · SUPPORTS POWERSHELL / CMD / WSL2 / ZSH)",
                        "默认 SHELL（新建任务 · 支持 PowerShell / CMD / WSL2 / Zsh）",
                    )),
            )
            .child(shells_row)
            .child(
                div()
                    .mt_1()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child(lang.t(
                        "GIT WORKTREE ISOLATION (DEFAULT FOR NEW LOCAL GIT TASKS)",
                        "GIT WORKTREE 任务隔离（本地 Git 仓库新建任务默认状态）",
                    )),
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
                    .child(lang.t(
                        "DESKTOP NOTIFICATIONS (WHEN BACKGROUND AGENT WAITS FOR INPUT)",
                        "系统桌面通知（后台 Agent 等待输入或审批时提醒）",
                    )),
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
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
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

        let mut right_actions = div().flex_shrink_0().flex().items_center().gap_1p5();

        if can_toggle_mode {
            let (pretty_lbl, raw_lbl) = if code_lang.supports_markdown_preview() {
                (lang.t("Preview", "预览"), lang.t("Source", "源码"))
            } else {
                (lang.t("Formatted", "格式化"), lang.t("Raw", "原始"))
            };
            right_actions = right_actions.child(
                div()
                    .flex()
                    .items_center()
                    .p(px(2.0))
                    .rounded(px(7.0))
                    .bg(chrome.surface)
                    .border_1()
                    .border_color(chrome.border)
                    .gap(px(2.0))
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
                    )),
            );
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
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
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
        let is_remote_diff = self
            .active_session_info()
            .is_some_and(|s| s.target.is_ssh());
        let path_full = diff.abs_path.clone();
        let path_copy = diff.abs_path.clone();
        let path_open = diff.abs_path.clone();
        let path_finder = diff.abs_path.clone();
        let can_view_full = diff.kind != ChangeKind::Deleted;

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
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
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
                                                .bg(gpui::rgba(0x22c55e24))
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(gpui::rgba(0x22c55eff))
                                                .child(format!("+{}", diff.additions)),
                                        )
                                    })
                                    .when(diff.deletions > 0, |d| {
                                        d.child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(gpui::rgba(0xef444424))
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(gpui::rgba(0xef4444ff))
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
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_1p5()
                            .when(can_view_full, |d| {
                                d.child(preview_action_btn(
                                    lang.t("Full File", "查看全文"),
                                    false,
                                    chrome,
                                    cx.listener(move |this, _, _w, cx| {
                                        this.open_file_preview(&path_full, cx);
                                        cx.stop_propagation();
                                    }),
                                ))
                            })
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
                                .child(preview_action_btn(
                                    lang.t("Open ↗", "打开 ↗"),
                                    true,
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
                            ),
                    ),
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
