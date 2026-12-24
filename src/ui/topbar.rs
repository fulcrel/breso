use crate::models::{ExternalTerminalKind, ProxyMode, SessionStatus};
use crate::platform;
use crate::ui::icons::{icon, IconKind};
use crate::ui::workspace::{external_kind_label, ActiveModal, BresoWorkspace, SettingsTab};
use crate::ui::{
    agent_badge_colors_with_accent, living_agent_glyph, palette, render_windows_caption_buttons,
};
use gpui::{
    deferred, div, prelude::*, px, Context, FontWeight, IntoElement, MouseButton, MouseDownEvent,
    Window, WindowControlArea,
};

impl BresoWorkspace {
    pub(crate) fn render_topbar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let vp_h = f32::from(window.viewport_size().height);
        let active = self.active_session_info();
        let chrome = self.chrome();
        let session_fs_count = self.workspace_activity.session_fs_files.len();
        let artifact_count = self
            .active_session_id
            .as_deref()
            .and_then(|id| self.sessions.get(id))
            .map(|s| s.artifacts_count())
            .unwrap_or(0)
            + session_fs_count;
        let active_project_name = active.as_ref().and_then(|s| {
            self.config
                .projects
                .iter()
                .find(|p| p.id == s.project_id)
                .map(|p| p.name.clone())
        });
        let is_team_active = active
            .as_ref()
            .is_some_and(|info| self.team_runs.iter().any(|r| r.id == info.id));

        // Left side: when sidebar is collapsed, leave room for macOS traffic lights + expand button
        let mut left = div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .flex_1()
            .overflow_hidden();
        if !self.sidebar_open {
            left = left
                .pl(if platform::IS_MACOS {
                    px(30.0)
                } else {
                    px(2.0)
                })
                .child(
                    div()
                        .w(px(26.0))
                        .h(px(26.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(palette::surface_hover()))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _w, cx| {
                                this.sidebar_open = true;
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        )
                        .child(icon(IconKind::SidebarLeft, 14.0, palette::text_secondary())),
                );
        }

        if let Some(ref info) = active {
            let proj_label =
                active_project_name.unwrap_or_else(|| lang.t("Workspace", "工作区").to_string());
            let agent_accent = self
                .config
                .agents
                .iter()
                .find(|a| a.id == info.agent_id)
                .and_then(|a| a.accent_color.as_deref());
            let (agent_fg, agent_bg) = agent_badge_colors_with_accent(&info.agent_id, agent_accent);
            let is_ssh = info.target.is_ssh();
            left = left
                .child(living_agent_glyph(
                    &info.agent_id,
                    agent_accent,
                    info.status.clone(),
                    self.pulse_tick,
                    20.0,
                    true,
                ))
                .child(div().flex_shrink_0().child(if is_ssh {
                    icon(IconKind::RemoteHost, 13.5, palette::ssh_cyan()).into_any_element()
                } else {
                    icon(IconKind::FolderOpen, 13.5, palette::folder_amber()).into_any_element()
                }))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(chrome.text_primary)
                        .truncate()
                        .child(proj_label.clone()),
                );
            if let Some(host) = info.target.ssh_host() {
                let ssh_pill = if proj_label == host {
                    "SSH".to_string()
                } else {
                    format!("SSH · {host}")
                };
                left = left.child(
                    div()
                        .flex_shrink_0()
                        .px_1p5()
                        .py(px(1.5))
                        .rounded(px(4.5))
                        .bg(palette::ssh_cyan_soft())
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette::ssh_cyan())
                        .max_w(px(130.0))
                        .truncate()
                        .child(ssh_pill),
                );
            }
            if let Some(ref branch) = info.git_branch {
                let prefix = if info.worktree_branch.is_some() {
                    "⑂"
                } else {
                    "⎇"
                };
                left = left.child(
                    div()
                        .flex_shrink_0()
                        .px_1p5()
                        .py(px(1.5))
                        .rounded(px(4.5))
                        .bg(palette::branch_violet_soft())
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette::branch_violet())
                        .max_w(px(165.0))
                        .truncate()
                        .child(format!("{prefix} {branch}")),
                );
            }
            left = left
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.0))
                        .text_color(chrome.text_muted)
                        .child("/"),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(chrome.text_secondary)
                        .max_w(px(220.0))
                        .truncate()
                        .child(info.title.clone()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px_1p5()
                        .py(px(1.5))
                        .rounded(px(4.5))
                        .bg(agent_bg)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(agent_fg)
                        .child(info.agent_name.clone()),
                );
        } else {
            left = left.child(
                div()
                    .text_size(px(12.5))
                    .text_color(palette::text_muted())
                    .child(lang.t("No active task", "暂无活跃任务")),
            );
        }

        // Right side controls: Attention Queue + Proxy Switcher + External Terminal Handoff + Search + Right Panel
        let mut right = div().flex().flex_shrink_0().items_center().gap_1p5();

        // Attention Queue pill: surfaces background tasks waiting for user input (click jumps to next)
        let attention_waiting = self
            .all_session_infos()
            .into_iter()
            .filter(|s| s.status == SessionStatus::Attention)
            .count();
        if attention_waiting > 0 {
            right = right.child(
                div()
                    .h(px(26.0))
                    .px_2()
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .bg(palette::accent_soft())
                    .border_1()
                    .border_color(palette::accent_border())
                    .cursor_pointer()
                    .hover(|s| s.bg(palette::surface_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.jump_to_next_attention(window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .w(px(6.5))
                            .h(px(6.5))
                            .rounded(px(99.0))
                            .bg(palette::status_attention()),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::accent())
                            .child(if lang.is_zh() {
                                format!("{attention_waiting} 待处理")
                            } else {
                                format!("{attention_waiting} waiting")
                            }),
                    ),
            );
        }

        // Recessed stage-tools capsule keeps all 1-click actions accessible without visual clutter
        let mut stage_tools = div()
            .h(px(26.0))
            .px(px(2.5))
            .rounded(px(8.0))
            .bg(chrome.surface)
            .border_1()
            .border_color(chrome.border)
            .flex()
            .items_center()
            .gap(px(2.0));

        if let Some(ref info) = active {
            let proxy_label = self.proxy_mode_label(&info.proxy_mode);
            let is_hot = info.router_wired;
            let sid_restart = info.id.clone();

            // Proxy dropdown button + popover
            let mut proxy_wrap = div().relative().child(
                div()
                    .h(px(26.0))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .px_2p5()
                    .rounded(px(8.0))
                    .bg(chrome.surface)
                    .border_1()
                    .border_color(if self.proxy_menu_open {
                        chrome.accent_border
                    } else {
                        chrome.border
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(chrome.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _w, cx| {
                            this.proxy_menu_open = !this.proxy_menu_open;
                            this.external_menu_open = false;
                            this.open_context_menu = None;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(div().w(px(6.0)).h(px(6.0)).rounded(px(99.0)).bg(if is_hot {
                        palette::status_running()
                    } else {
                        palette::text_muted()
                    }))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(palette::text_primary())
                            .child(proxy_label),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(palette::text_muted())
                            .child("▾"),
                    ),
            );

            if self.proxy_menu_open {
                let current_mode = info.proxy_mode.clone();
                let proxy_max_h = (vp_h - 72.0).clamp(140.0, 380.0);
                let mut menu = div()
                    .id("topbar-proxy-menu-scroll")
                    .absolute()
                    .top(px(30.0))
                    .right(px(0.0))
                    .w(px(230.0))
                    .max_h(px(proxy_max_h))
                    .overflow_y_scroll()
                    .p_1p5()
                    .rounded(px(8.0))
                    .bg(palette::modal_bg())
                    .border_1()
                    .border_color(palette::border_strong())
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::text_muted())
                            .child(if is_hot {
                                lang.t("PROXY ROUTE (HOT-SWITCH)", "代理路由（支持热切换）")
                            } else {
                                lang.t("PROXY ROUTE (NEEDS RESTART)", "代理路由（需重启会话生效）")
                            }),
                    );

                let builtin_modes = [
                    (
                        ProxyMode::InheritShell,
                        if info.target.is_ssh() {
                            lang.t("Follow Remote Shell", "跟随远端 Shell").to_string()
                        } else if platform::IS_WINDOWS {
                            lang.t("Follow Shell Env", "跟随 Shell 环境").to_string()
                        } else {
                            lang.t("Follow Terminal (.zshrc)", "跟随终端 (.zshrc)")
                                .to_string()
                        },
                    ),
                    (
                        ProxyMode::SyncSystem,
                        self.proxy_mode_label(&ProxyMode::SyncSystem),
                    ),
                    (
                        ProxyMode::Direct,
                        lang.t("Direct (No Proxy)", "直连（无代理）").to_string(),
                    ),
                ];
                for (m, label) in builtin_modes {
                    let active_m = current_mode == m;
                    let m_clone = m.clone();
                    menu = menu.child(proxy_option_row(
                        label,
                        active_m,
                        cx.listener(move |this, _, _w, cx| {
                            this.switch_active_session_proxy(m_clone.clone(), cx);
                            cx.stop_propagation();
                        }),
                    ));
                }

                for prof in self.config.proxy_profiles.clone() {
                    let mode = ProxyMode::Custom {
                        profile_id: prof.id.clone(),
                    };
                    let active_m = current_mode == mode;
                    menu = menu.child(proxy_option_row(
                        format!("{} ({})", prof.name, prof.upstream_url),
                        active_m,
                        cx.listener(move |this, _, _w, cx| {
                            this.switch_active_session_proxy(mode.clone(), cx);
                            cx.stop_propagation();
                        }),
                    ));
                }

                if !is_hot || current_mode == ProxyMode::InheritShell {
                    menu = menu.child(
                        div()
                            .mt_1()
                            .pt_1()
                            .border_t_1()
                            .border_color(palette::border())
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(5.0))
                                    .cursor_pointer()
                                    .text_size(px(11.5))
                                    .text_color(palette::accent())
                                    .hover(|s| s.bg(palette::surface_hover()))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, window, cx| {
                                            this.proxy_menu_open = false;
                                            this.resume_session(
                                                &sid_restart,
                                                crate::ui::workspace::ResumeMode::RestartResume,
                                                window,
                                                cx,
                                            );
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(lang.t(
                                        "↻ Restart with route (folder resume)",
                                        "↻ 使用此路由重启（恢复本目录会话）",
                                    )),
                            ),
                    );
                }

                menu = menu.child(
                    div()
                        .mt_1()
                        .pt_1()
                        .border_t_1()
                        .border_color(palette::border())
                        .child(
                            div()
                                .px_2()
                                .py_1()
                                .rounded(px(5.0))
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .text_color(palette::text_secondary())
                                .hover(|s| s.bg(palette::surface_hover()))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _w, cx| {
                                        this.proxy_menu_open = false;
                                        this.modal = ActiveModal::Settings {
                                            tab: SettingsTab::Proxy,
                                        };
                                        cx.notify();
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(lang.t("Manage Proxy Profiles…", "管理代理配置…")),
                        ),
                );
                proxy_wrap = proxy_wrap.child(deferred(menu).with_priority(1));
            }
            if !is_team_active {
                right = right.child(proxy_wrap);
            }

            // External terminal handoff icon button
            let mut ext_wrap = div().relative().child(
                div()
                    .h(px(22.0))
                    .px_1p5()
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(3.0))
                    .bg(if self.external_menu_open {
                        chrome.accent_soft
                    } else {
                        gpui::rgba(0x00000000)
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(chrome.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _w, cx| {
                            this.external_menu_open = !this.external_menu_open;
                            this.proxy_menu_open = false;
                            this.open_context_menu = None;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(icon(
                        IconKind::ExternalLink,
                        13.5,
                        if self.external_menu_open {
                            chrome.accent
                        } else {
                            chrome.text_secondary
                        },
                    )),
            );

            if self.external_menu_open {
                let ext_max_h = (vp_h - 72.0).clamp(120.0, 280.0);
                let mut emenu = div()
                    .id("topbar-ext-menu-scroll")
                    .absolute()
                    .top(px(30.0))
                    .right(px(0.0))
                    .w(px(180.0))
                    .max_h(px(ext_max_h))
                    .overflow_y_scroll()
                    .p_1p5()
                    .rounded(px(8.0))
                    .bg(palette::modal_bg())
                    .border_1()
                    .border_color(palette::border_strong())
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation());

                let mut kinds = self.env.installed_terminals.clone();
                if kinds.is_empty() {
                    kinds.push(ExternalTerminalKind::default());
                }
                if self
                    .config
                    .terminal_config
                    .custom_command_template
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                {
                    kinds.push(ExternalTerminalKind::Custom);
                }
                for kind in kinds {
                    let k_clone = kind.clone();
                    emenu = emenu.child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(palette::text_primary())
                            .hover(|s| s.bg(palette::surface_hover()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _w, cx| {
                                    this.open_active_in_external(k_clone.clone(), cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(external_kind_label(&kind)),
                    );
                }
                ext_wrap = ext_wrap.child(deferred(emenu).with_priority(1));
            }
            if !is_team_active {
                stage_tools = stage_tools.child(ext_wrap);
            }

            if !is_team_active {
                // Companion split shell toggle icon (⌘⇧\ / Ctrl+Shift+J)
                stage_tools = stage_tools.child(
                    div()
                        .w(px(24.0))
                        .h(px(22.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .bg(if self.is_active_companion_open() {
                            chrome.accent_soft
                        } else {
                            gpui::rgba(0x00000000)
                        })
                        .hover(|s| s.bg(chrome.surface_hover))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.toggle_companion_shell(window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(icon(
                            IconKind::SplitBottom,
                            13.5,
                            if self.is_active_companion_open() {
                                chrome.accent
                            } else {
                                chrome.text_secondary
                            },
                        )),
                );
            }

            if !is_team_active {
                // Search icon button (⌘F)
                stage_tools = stage_tools.child(
                    div()
                        .w(px(24.0))
                        .h(px(22.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(chrome.surface_hover))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.terminal_view
                                    .update(cx, |tv, cx| tv.open_search(window, cx));
                                cx.stop_propagation();
                            }),
                        )
                        .child(icon(IconKind::Search, 13.5, chrome.text_secondary)),
                );
            }
        }

        // Mobile Remote Control status pill / quick entry
        let remote_snap = self.remote_control.as_ref().map(|r| r.snapshot());
        let (remote_active, remote_starting, remote_err, remote_online_cnt) = match &remote_snap {
            Some(s) => match s.phase {
                crate::remote_control::RemoteServerPhase::Running => {
                    (true, false, false, s.connected_device_ids.len())
                }
                crate::remote_control::RemoteServerPhase::Starting => (false, true, false, 0),
                crate::remote_control::RemoteServerPhase::Error { .. } => (false, false, true, 0),
                crate::remote_control::RemoteServerPhase::Stopped => (false, false, false, 0),
            },
            None => (false, false, false, 0),
        };
        if let Some(ref info) = active {
            if self.task_supports_subagents(&info.id, &info.agent_id) {
                let (sa_count, sa_running, sa_paused) = self.subagent_count_for(&info.id);
                let sa_sid = info.id.clone();
                stage_tools = stage_tools.child(
                    div()
                        .h(px(22.0))
                        .px_1p5()
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_1()
                        .cursor_pointer()
                        .bg(if sa_running {
                            gpui::rgba(0xf59e0b22)
                        } else if sa_count > 0 && !sa_paused {
                            chrome.accent_soft
                        } else {
                            gpui::rgba(0x00000000)
                        })
                        .hover(|s| s.bg(chrome.surface_hover))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _w, cx| {
                                this.open_subagents_modal(&sa_sid, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(icon(
                            IconKind::Users,
                            13.0,
                            if sa_running {
                                palette::diff_amber()
                            } else if sa_count > 0 && !sa_paused {
                                chrome.accent
                            } else {
                                chrome.text_secondary
                            },
                        ))
                        .child(
                            div()
                                .text_size(px(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if sa_running {
                                    palette::diff_amber()
                                } else if sa_count > 0 && !sa_paused {
                                    chrome.accent
                                } else {
                                    chrome.text_secondary
                                })
                                .child(if sa_count > 0 {
                                    if sa_paused && !sa_running {
                                        if lang.is_zh() {
                                            format!("子 Agent {sa_count} · 手动")
                                        } else {
                                            format!("Subagents {sa_count} · manual")
                                        }
                                    } else if lang.is_zh() {
                                        format!("子 Agent {sa_count}")
                                    } else {
                                        format!("Subagents {sa_count}")
                                    }
                                } else {
                                    lang.t("Subagents", "子 Agent").to_string()
                                }),
                        ),
                );
            }
        }
        stage_tools = stage_tools.child(
            div()
                .h(px(22.0))
                .px_1p5()
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_center()
                .gap_1()
                .cursor_pointer()
                .bg(if remote_active {
                    chrome.accent_soft
                } else if remote_starting {
                    gpui::rgba(0xf59e0b22)
                } else if remote_err {
                    gpui::rgba(0xef444422)
                } else {
                    gpui::rgba(0x00000000)
                })
                .hover(|s| s.bg(chrome.surface_hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.open_remote_control_modal(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(icon(
                    IconKind::Smartphone,
                    13.5,
                    if remote_active {
                        chrome.accent
                    } else if remote_starting {
                        palette::diff_amber()
                    } else if remote_err {
                        palette::status_danger()
                    } else {
                        chrome.text_secondary
                    },
                ))
                .when(remote_active || remote_starting || remote_err, |d| {
                    let lbl = if remote_err {
                        lang.t("Offline", "已断开").to_string()
                    } else if remote_starting {
                        lang.t("Linking…", "连接中…").to_string()
                    } else if remote_online_cnt > 0 {
                        if lang.is_zh() {
                            format!("{remote_online_cnt} 在线")
                        } else {
                            format!("{remote_online_cnt} live")
                        }
                    } else {
                        lang.t("Remote", "遥控").to_string()
                    };
                    d.child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if remote_err {
                                palette::status_danger()
                            } else if remote_starting {
                                palette::diff_amber()
                            } else {
                                chrome.accent
                            })
                            .child(lbl),
                    )
                }),
        );

        // Right panel toggle icon (Artifacts & Files, ⌘\) — Settings lives in Left Rail & Breso menu (⌘,)
        stage_tools = stage_tools.child(
            div()
                .relative()
                .h(px(22.0))
                .px_1p5()
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_center()
                .gap_1()
                .cursor_pointer()
                .bg(if self.right_panel_open {
                    chrome.accent_soft
                } else {
                    gpui::rgba(0x00000000)
                })
                .hover(|s| s.bg(chrome.surface_hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _w, cx| {
                        this.toggle_right_panel(cx);
                        cx.stop_propagation();
                    }),
                )
                .child(icon(
                    IconKind::SidebarRight,
                    14.0,
                    if self.right_panel_open {
                        chrome.accent
                    } else {
                        chrome.text_secondary
                    },
                ))
                .when(artifact_count > 0, |d| {
                    d.child(
                        div()
                            .px_1()
                            .rounded(px(99.0))
                            .bg(chrome.accent_soft)
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(chrome.accent)
                            .child(format!("{artifact_count}")),
                    )
                }),
        );

        right = right.child(stage_tools);

        if !platform::IS_MACOS && !self.right_panel_open {
            right = right.child(render_windows_caption_buttons());
        }

        div()
            .flex_shrink_0()
            .h(px(38.0))
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .bg(chrome.topbar_bg)
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |ev: &MouseDownEvent, window, cx| {
                if ev.click_count == 2 {
                    window.titlebar_double_click();
                    cx.stop_propagation();
                }
            })
            .child(left)
            .child(right)
    }
}

fn proxy_option_row(
    label: String,
    active: bool,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .px_2()
        .py_1()
        .rounded(px(5.0))
        .cursor_pointer()
        .bg(if active {
            palette::accent_soft()
        } else {
            gpui::rgba(0x00000000)
        })
        .text_size(px(11.5))
        .text_color(if active {
            palette::accent()
        } else {
            palette::text_primary()
        })
        .hover(|s| s.bg(palette::surface_hover()))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(div().overflow_hidden().child(label))
        .when(active, |d| d.child("✓"))
}
