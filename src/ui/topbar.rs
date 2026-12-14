use crate::models::{ExternalTerminalKind, ProxyMode, SessionStatus};
use crate::ui::icons::{icon, IconKind};
use crate::ui::workspace::{external_kind_label, ActiveModal, BresoWorkspace, SettingsTab};
use crate::ui::{agent_badge_colors, palette, ThemeChrome};
use gpui::{
    deferred, div, prelude::*, px, Context, FontWeight, IntoElement, MouseButton, MouseDownEvent,
    Window, WindowControlArea,
};

impl BresoWorkspace {
    pub(crate) fn render_topbar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.active_session_info();
        let theme = self.resolved_theme();
        let chrome = ThemeChrome::from_theme(&theme);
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

        // Left side: when sidebar is collapsed, leave room for macOS traffic lights + expand button
        let mut left = div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .flex_1()
            .overflow_hidden();
        if !self.sidebar_open {
            left = left.pl(px(72.0)).child(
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
            let dot_color = match info.status {
                SessionStatus::Running => palette::status_running(),
                SessionStatus::Attention => palette::status_attention(),
                SessionStatus::Starting => palette::status_warn(),
                _ => palette::status_idle(),
            };
            let proj_label = active_project_name.unwrap_or_else(|| "Workspace".to_string());
            let (agent_fg, agent_bg) = agent_badge_colors(&info.agent_id);
            left = left
                .child(div().w(px(7.0)).h(px(7.0)).rounded(px(99.0)).bg(dot_color))
                .child(icon(IconKind::FolderOpen, 13.5, palette::folder_amber()))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette::text_primary())
                        .truncate()
                        .child(proj_label),
                );
            if let Some(ref branch) = info.git_branch {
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
                        .max_w(px(150.0))
                        .truncate()
                        .child(format!("⎇ {branch}")),
                );
            }
            left = left
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.0))
                        .text_color(palette::text_muted())
                        .child("/"),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette::text_secondary())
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
                    .child("No active task"),
            );
        }

        // Right side controls: Proxy Switcher + External Terminal Handoff + Search + Right Panel
        let mut right = div().flex().flex_shrink_0().items_center().gap_1p5();

        if let Some(ref info) = active {
            let proxy_label = self.proxy_mode_label(&info.proxy_mode);
            let is_hot = info.router_wired;
            let sid_restart = info.id.clone();

            // Proxy dropdown button + popover
            let mut proxy_wrap = div().relative().child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(palette::surface())
                    .border_1()
                    .border_color(if self.proxy_menu_open {
                        palette::accent_border()
                    } else {
                        palette::border()
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(palette::surface_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _w, cx| {
                            this.proxy_menu_open = !this.proxy_menu_open;
                            this.external_menu_open = false;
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
                let mut menu = div()
                    .absolute()
                    .top(px(30.0))
                    .right(px(0.0))
                    .w(px(230.0))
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
                                "PROXY ROUTE (HOT-SWITCH)"
                            } else {
                                "PROXY ROUTE (NEEDS RESTART)"
                            }),
                    );

                let builtin_modes = [
                    (
                        ProxyMode::InheritShell,
                        "Follow Terminal (.zshrc)".to_string(),
                    ),
                    (
                        ProxyMode::SyncSystem,
                        self.proxy_mode_label(&ProxyMode::SyncSystem),
                    ),
                    (ProxyMode::Direct, "Direct (No Proxy)".to_string()),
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

                if !is_hot {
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
                                            this.resume_session(&sid_restart, true, window, cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child("↻ Restart session with route"),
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
                                .child("Manage Proxy Profiles…"),
                        ),
                );
                proxy_wrap = proxy_wrap.child(deferred(menu).with_priority(1));
            }
            right = right.child(proxy_wrap);

            // External terminal handoff icon button
            let mut ext_wrap = div().relative().child(
                div()
                    .h(px(26.0))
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
                    .border_1()
                    .border_color(if self.external_menu_open {
                        chrome.accent_border
                    } else {
                        gpui::rgba(0x00000000)
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(palette::surface_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _w, cx| {
                            this.external_menu_open = !this.external_menu_open;
                            this.proxy_menu_open = false;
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
                            palette::text_secondary()
                        },
                    )),
            );

            if self.external_menu_open {
                let mut emenu = div()
                    .absolute()
                    .top(px(30.0))
                    .right(px(0.0))
                    .w(px(180.0))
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
                    kinds.push(ExternalTerminalKind::TerminalApp);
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
            right = right.child(ext_wrap);

            // Search icon button (⌘F)
            right = right.child(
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
                        cx.listener(|this, _, window, cx| {
                            this.terminal_view
                                .update(cx, |tv, cx| tv.open_search(window, cx));
                            cx.stop_propagation();
                        }),
                    )
                    .child(icon(IconKind::Search, 13.5, palette::text_secondary())),
            );
        }

        // Right panel toggle icon (Artifacts & Files, ⌘\) — Settings lives in Sidebar footer & Breso menu (⌘,)
        right = right.child(
            div()
                .relative()
                .h(px(26.0))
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
                .border_1()
                .border_color(if self.right_panel_open {
                    chrome.accent_border
                } else {
                    gpui::rgba(0x00000000)
                })
                .hover(|s| s.bg(palette::surface_hover()))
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
                        palette::text_secondary()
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

        div()
            .h(px(38.0))
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .bg(chrome.topbar_bg)
            .border_b_1()
            .border_color(chrome.border)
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
