use crate::artifacts::{
    open_path_in_system, reveal_in_finder, ChangeKind, DiffLineKind, FileDiffPreview, FilePreview,
};
use crate::models::{ExternalTerminalKind, LaunchMode, ProxyMode, SessionStatus};
use crate::pty_shell::has_agy_cached_conversation;
use crate::themes;
use crate::ui::workspace::{
    external_kind_label, ActiveModal, BresoWorkspace, QuickSwitchItem, SettingsTab,
};
use crate::ui::{agent_badge_colors, palette};
use gpui::{
    div, prelude::*, px, AnyElement, ClipboardItem, Context, FontWeight, IntoElement, MouseButton,
    Window,
};

impl BresoWorkspace {
    pub(crate) fn render_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let card: AnyElement = match self.modal.clone() {
            ActiveModal::None => return None,
            ActiveModal::NewTask {
                project_id,
                launch_mode,
            } => self
                .render_new_task_modal(&project_id, launch_mode, window, cx)
                .into_any_element(),
            ActiveModal::QuickSwitcher { selected_idx } => self
                .render_quick_switcher_modal(selected_idx, window, cx)
                .into_any_element(),
            ActiveModal::Settings { tab } => self
                .render_settings_modal(tab, window, cx)
                .into_any_element(),
            ActiveModal::ConfirmClose { session_id, title } => self
                .render_confirm_close_modal(&session_id, &title, cx)
                .into_any_element(),
            ActiveModal::FilePreview(preview) => self
                .render_file_preview_modal(&preview, cx)
                .into_any_element(),
            ActiveModal::FileDiff(diff) => {
                self.render_file_diff_modal(&diff, cx).into_any_element()
            }
        };

        Some(
            div()
                .absolute()
                .inset_0()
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

    fn render_new_task_modal(
        &self,
        project_id: &str,
        launch_mode: LaunchMode,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let project_opt = self.config.projects.iter().find(|p| p.id == project_id);
        let project_name = project_opt
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Project".to_string());
        let project_path = project_opt.map(|p| p.path.clone()).unwrap_or_default();
        let agy_has_folder_history =
            !project_path.is_empty() && has_agy_cached_conversation(&project_path);

        let mut installed = Vec::new();
        let mut missing = Vec::new();
        for agent in &self.config.agents {
            let avail = agent.id == "shell"
                || self
                    .env
                    .detected_agents
                    .iter()
                    .find(|d| d.id == agent.id)
                    .map(|d| d.available)
                    .unwrap_or(false);
            if avail {
                installed.push(agent.clone());
            } else {
                missing.push(agent.clone());
            }
        }

        let pid_m1 = project_id.to_string();
        let pid_m2 = project_id.to_string();
        let pid_m3 = project_id.to_string();

        let mut card = div()
            .w(px(460.0))
            .max_h(px(620.0))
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
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::text_primary())
                            .child(format!("New Task · {project_name}")),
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
                    .items_center()
                    .gap_1p5()
                    .child(mode_pill(
                        "Continue or New",
                        launch_mode == LaunchMode::ContinueLast,
                        cx.listener(move |this, _, _w, cx| {
                            this.modal = ActiveModal::NewTask {
                                project_id: pid_m1.clone(),
                                launch_mode: LaunchMode::ContinueLast,
                            };
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
                    .child(mode_pill(
                        "Pick History",
                        launch_mode == LaunchMode::PickHistory,
                        cx.listener(move |this, _, _w, cx| {
                            this.modal = ActiveModal::NewTask {
                                project_id: pid_m2.clone(),
                                launch_mode: LaunchMode::PickHistory,
                            };
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
                    .child(mode_pill(
                        "New Session",
                        launch_mode == LaunchMode::Fresh,
                        cx.listener(move |this, _, _w, cx| {
                            this.modal = ActiveModal::NewTask {
                                project_id: pid_m3.clone(),
                                launch_mode: LaunchMode::Fresh,
                            };
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )),
            );

        let mut agents_list = div()
            .id("new-task-agents-scroll")
            .max_h(px(360.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1p5();

        agents_list = agents_list.child(
            div()
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette::text_muted())
                .child("INSTALLED AGENTS"),
        );

        for agent in installed {
            let pid = project_id.to_string();
            let aid = agent.id.clone();
            let mode = launch_mode.clone();
            let (agent_fg, _) = agent_badge_colors(&agent.id);
            let cmd_preview = if agent.command.is_empty() {
                "Interactive zsh".to_string()
            } else if launch_mode == LaunchMode::ContinueLast && !agent.resume_args.is_empty() {
                if agent.id == "agy" {
                    if agy_has_folder_history {
                        "agy --continue (resume folder)".to_string()
                    } else {
                        "agy (no folder history · new)".to_string()
                    }
                } else {
                    format!("{} (continue or new)", agent.command)
                }
            } else if launch_mode == LaunchMode::PickHistory && !agent.pick_args.is_empty() {
                format!("{} {}", agent.command, agent.pick_args.join(" "))
            } else if launch_mode == LaunchMode::PickHistory {
                format!("{} (fresh · use /resume inside)", agent.command)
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
                    .child("NOT INSTALLED"),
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
                                                window,
                                                cx,
                                            );
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child("Install"),
                            )
                        }),
                );
            }
        }

        card = card.child(agents_list);
        card
    }

    fn render_quick_switcher_modal(
        &self,
        selected_idx: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let items = self.quick_switcher_items();
        let mut list = div()
            .id("qs-scroll")
            .max_h(px(360.0))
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
                    .child("No matching tasks or projects"),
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
                                        .child(
                                            div().w(px(7.0)).h(px(7.0)).rounded(px(99.0)).bg(dot),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(palette::text_primary())
                                                .child(session.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(palette::text_muted())
                                                .child(project_name),
                                        ),
                                )
                                .child(
                                    div()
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
                                                .child(format!("New task in {project_name}")),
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
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let nav_rail = div()
            .w(px(164.0))
            .h_full()
            .pr_3()
            .border_r_1()
            .border_color(palette::border())
            .flex()
            .flex_col()
            .gap_1()
            .child(settings_nav_item(
                "Appearance",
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
                "Proxy & Network",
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
                "External Terminal",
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
                "Shortcuts & About",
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
            SettingsTab::Proxy => self.render_settings_proxy(cx).into_any_element(),
            SettingsTab::ExternalTerminal => self.render_settings_external(cx).into_any_element(),
            SettingsTab::Shortcuts => self.render_settings_shortcuts().into_any_element(),
        };

        div()
            .w(px(740.0))
            .h(px(580.0))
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
                            .child("Breso Settings"),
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
        let iterm_banner_text = if let Some(ref p) = self.iterm_profile {
            format!(
                "iTerm2 profile detected: “{}” ({} {:.0}px)",
                p.profile_name, p.font_family, p.font_size
            )
        } else {
            "No local iTerm2 profile detected (using classic iTerm2 Default Dark fallback)."
                .to_string()
        };

        let mut all_themes = Vec::with_capacity(themes::THEMES.len() + 1);
        all_themes.push(themes::resolve_theme(
            themes::MATCH_ITERM2_ID,
            self.iterm_profile.as_ref(),
        ));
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
                format!("Default ({default_sz:.0})"),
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
                "1.15 Balanced",
                (cur_ls - 1.15).abs() < 0.05,
                cx.listener(|this, _, _w, cx| {
                    this.set_line_spacing(1.15, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(mode_pill(
                "1.3 Relaxed",
                (cur_ls - 1.3).abs() < 0.05,
                cx.listener(|this, _, _w, cx| {
                    this.set_line_spacing(1.3, cx);
                    cx.stop_propagation();
                }),
            ));

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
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
                        "Match iTerm2",
                        self.config.terminal_theme == themes::MATCH_ITERM2_ID
                            && self.config.terminal_font_family.is_none()
                            && self.config.terminal_font_size.is_none(),
                        cx.listener(|this, _, _w, cx| {
                            this.reset_appearance_to_iterm2(cx);
                            cx.stop_propagation();
                        }),
                    )),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child("TERMINAL THEME"),
            )
            .child(themes_grid)
            .child(
                div()
                    .mt_1()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child("FONT FAMILY"),
            )
            .child(fonts_row)
            .child(
                div()
                    .mt_1()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child("FONT SIZE (⌘+ / ⌘- / ⌘0)"),
            )
            .child(size_row)
            .child(
                div()
                    .mt_1()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child("LINE SPACING"),
            )
            .child(spacing_row)
    }

    fn render_settings_shortcuts(&self) -> impl IntoElement {
        let rows = [
            ("⌘P", "Quick Switcher across tasks & projects"),
            ("⌘T", "New task in active project"),
            ("⌘F", "Find in active terminal scrollback"),
            ("⌘B", "Toggle left project sidebar"),
            ("⌘\\", "Toggle right Artifacts & Files panel"),
            ("⌘,", "Open Breso Settings"),
            ("⌘1 – ⌘9", "Jump directly to task 1–9"),
            ("⌘[ / ⌘]", "Previous / Next task"),
            ("⌘+ / ⌘- / ⌘0", "Zoom / reset terminal font size"),
            ("⌘K", "Clear terminal screen & scrollback"),
            ("⌘W", "Close active task"),
            ("Shift+Enter", "Soft newline inside coding agents"),
            ("⌘+Click", "Open HTTP/HTTPS URL in default browser"),
            ("Double-click titlebar", "Maximize / restore window"),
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
                            .child("Breso v0.1.0 · Pure Rust + GPUI Metal"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette::text_muted())
                            .child(
                            "Strictly zero telemetry · Config stored locally at ~/.config/breso/",
                        ),
                    ),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child("KEYBOARD SHORTCUTS"),
            )
            .child(list)
    }

    fn render_settings_proxy(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sys_summary = if let Some(u) = self.env.system_proxy.primary_upstream() {
            format!("Detected macOS System Proxy: {u}")
        } else if self.env.system_proxy.pac_enabled {
            format!(
                "macOS PAC Auto-Proxy detected ({}). Add an explicit HTTP/SOCKS5 profile below for CLI tools.",
                self.env
                    .system_proxy
                    .pac_url
                    .as_deref()
                    .unwrap_or("PAC URL")
            )
        } else {
            "No macOS System Proxy active (using shell environment / direct)".to_string()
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
                            .child("Delete"),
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
                                    r.error.clone().unwrap_or_else(|| "Unreachable".to_string())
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
                        "Default: Follow Terminal",
                        self.config.default_proxy_mode == ProxyMode::InheritShell,
                        cx.listener(|this, _, _w, cx| {
                            this.config.default_proxy_mode = ProxyMode::InheritShell;
                            this.save_config_now(cx);
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
                    .child(mode_pill(
                        "Default: System Proxy",
                        self.config.default_proxy_mode == ProxyMode::SyncSystem,
                        cx.listener(|this, _, _w, cx| {
                            this.config.default_proxy_mode = ProxyMode::SyncSystem;
                            this.save_config_now(cx);
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
                    .child(mode_pill(
                        "Default: Direct",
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
                    .child("CUSTOM PROXY PROFILES (HTTP / SOCKS5)"),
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
                                .child("+ Add Profile"),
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
                            .child("AI ENDPOINT DIAGNOSTICS (ON-DEMAND)"),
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
                                "Probing..."
                            } else {
                                "Test AI Endpoints"
                            }),
                    ),
            )
            .child(probe_box)
    }

    fn render_settings_external(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut kinds_row = div().flex().items_center().gap_1p5();
        for kind in [
            ExternalTerminalKind::Iterm2,
            ExternalTerminalKind::TerminalApp,
            ExternalTerminalKind::Ghostty,
            ExternalTerminalKind::Custom,
        ] {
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
                    .child("PREFERRED EXTERNAL TERMINAL HANDOFF"),
            )
            .child(kinds_row)
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child("CUSTOM COMMAND TEMPLATE (OPTIONAL)"),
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
                                this.set_toast("Terminal settings saved", false, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child("Save Template"),
                ),
            )
    }

    fn render_confirm_close_modal(
        &self,
        session_id: &str,
        title: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sid = session_id.to_string();
        div()
            .w(px(380.0))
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
                    .child("Agent Still Running"),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(palette::text_secondary())
                    .child(format!(
                        "“{title}” is actively running. Stop its process and close this task?"
                    )),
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
                            .child("Cancel"),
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
                                    this.force_close_session(&sid, window, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child("Stop & Close"),
                    ),
            )
    }

    fn render_file_preview_modal(
        &self,
        preview: &FilePreview,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let path_copy = preview.path.clone();
        let path_open = preview.path.clone();
        let path_finder = preview.path.clone();

        let mut lines_box = div()
            .id("file-preview-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_3()
            .rounded(px(8.0))
            .bg(palette::app_bg())
            .border_1()
            .border_color(palette::border())
            .flex()
            .flex_col()
            .gap(px(2.0));

        for (idx, line) in preview.content.lines().take(600).enumerate() {
            lines_box = lines_box.child(
                div()
                    .flex()
                    .gap_3()
                    .font_family(self.font_family.clone())
                    .text_size(px(12.0))
                    .child(
                        div()
                            .w(px(36.0))
                            .text_color(palette::text_muted())
                            .child(format!("{:>4}", idx + 1)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_color(palette::text_primary())
                            .child(line.to_string()),
                    ),
            );
        }

        if preview.truncated {
            lines_box = lines_box.child(
                div()
                    .pt_2()
                    .text_size(px(11.0))
                    .text_color(palette::status_warn())
                    .child(format!(
                        "Showing first 64 KiB of {} bytes — click Open to view full file.",
                        preview.total_bytes
                    )),
            );
        }

        div()
            .w(px(760.0))
            .h(px(580.0))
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
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::text_primary())
                                    .child(preview.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(palette::text_muted())
                                    .overflow_hidden()
                                    .child(preview.path.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(mode_pill(
                                "Copy Path",
                                false,
                                cx.listener(move |this, _, _w, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        path_copy.clone(),
                                    ));
                                    this.set_toast("Path copied", false, cx);
                                    cx.stop_propagation();
                                }),
                            ))
                            .child(mode_pill("Finder", false, move |_, _w, cx| {
                                reveal_in_finder(&path_finder);
                                cx.stop_propagation();
                            }))
                            .child(mode_pill("Open ↗", true, move |_, _w, cx| {
                                open_path_in_system(&path_open);
                                cx.stop_propagation();
                            }))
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
                    ),
            )
            .child(lines_box)
    }

    fn render_file_diff_modal(
        &self,
        diff: &FileDiffPreview,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let path_full = diff.abs_path.clone();
        let path_copy = diff.abs_path.clone();
        let path_open = diff.abs_path.clone();
        let path_finder = diff.abs_path.clone();
        let can_view_full = diff.kind != ChangeKind::Deleted;

        let mut lines_box = div()
            .id("file-diff-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2p5()
            .rounded(px(8.0))
            .bg(palette::app_bg())
            .border_1()
            .border_color(palette::border())
            .flex()
            .flex_col()
            .gap(px(1.0));

        for line in &diff.lines {
            let (row_bg, txt_col) = match line.kind {
                DiffLineKind::Added => (gpui::rgba(0x22c55e1c), gpui::rgba(0x4ade80ff)),
                DiffLineKind::Removed => (gpui::rgba(0xef44441e), gpui::rgba(0xf87171ff)),
                DiffLineKind::Hunk => (gpui::rgba(0x38bdf818), gpui::rgba(0x38bdf8ff)),
                DiffLineKind::Header => (gpui::rgba(0x00000000), palette::text_muted()),
                DiffLineKind::Context => (gpui::rgba(0x00000000), palette::text_primary()),
            };
            lines_box = lines_box.child(
                div()
                    .w_full()
                    .px_2()
                    .py(px(1.0))
                    .rounded(px(2.5))
                    .bg(row_bg)
                    .font_family(self.font_family.clone())
                    .text_size(px(12.0))
                    .text_color(txt_col)
                    .child(line.text.clone()),
            );
        }

        if diff.truncated {
            lines_box = lines_box.child(
                div()
                    .pt_2()
                    .px_2()
                    .text_size(px(11.0))
                    .text_color(palette::status_warn())
                    .child("Diff truncated at 1,200 lines — click Open ↗ to inspect full file."),
            );
        }

        div()
            .w(px(800.0))
            .h(px(600.0))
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
                    .gap_2()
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
                                            .text_size(px(14.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette::text_primary())
                                            .child(diff.name.clone()),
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
                                                .text_color(gpui::rgba(0x4ade80ff))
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
                                                .text_color(gpui::rgba(0xf87171ff))
                                                .child(format!("-{}", diff.deletions)),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(palette::text_muted())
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
                                d.child(mode_pill(
                                    "Full File",
                                    false,
                                    cx.listener(move |this, _, _w, cx| {
                                        this.open_file_preview(&path_full, cx);
                                        cx.stop_propagation();
                                    }),
                                ))
                            })
                            .child(mode_pill(
                                "Copy Path",
                                false,
                                cx.listener(move |this, _, _w, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        path_copy.clone(),
                                    ));
                                    this.set_toast("Path copied", false, cx);
                                    cx.stop_propagation();
                                }),
                            ))
                            .when(can_view_full, |d| {
                                d.child(mode_pill("Finder", false, move |_, _w, cx| {
                                    reveal_in_finder(&path_finder);
                                    cx.stop_propagation();
                                }))
                                .child(mode_pill(
                                    "Open ↗",
                                    true,
                                    move |_, _w, cx| {
                                        open_path_in_system(&path_open);
                                        cx.stop_propagation();
                                    },
                                ))
                            })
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
                    ),
            )
            .child(lines_box)
    }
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
