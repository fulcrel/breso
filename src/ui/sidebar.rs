use crate::models::{Project, SessionInfo, SessionStatus};
use crate::ui::icons::{icon, IconKind};
use crate::ui::workspace::{
    ActiveModal, BresoWorkspace, ContextMenuKind, DraggedProject, DraggedSession, SettingsTab,
    IDLE_FOLD_THRESHOLD,
};
use crate::ui::{agent_badge_colors, palette, ThemeChrome};
use gpui::{
    deferred, div, prelude::*, px, AnyElement, Context, Focusable, FontWeight, IntoElement,
    MouseButton, MouseDownEvent, Window, WindowControlArea,
};
use std::collections::HashMap;

impl BresoWorkspace {
    pub(crate) fn render_sidebar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let compact = self.config.sidebar_density == "compact";
        let all_sessions = self.all_session_infos();
        let active_count = all_sessions
            .iter()
            .filter(|s| s.status == SessionStatus::Running || s.status == SessionStatus::Attention)
            .count();

        let filter_q = self.sidebar_filter.trim().to_lowercase();

        // Group sessions by project_id preserving task order
        let mut sessions_by_project: HashMap<String, Vec<SessionInfo>> = HashMap::new();
        for s in all_sessions {
            sessions_by_project
                .entry(s.project_id.clone())
                .or_default()
                .push(s);
        }

        // Top window header row: traffic-light clearance + Quick Switch + Collapse
        let header = div()
            .h(px(38.0))
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .pl(px(76.0))
            .pr_2()
            .border_b_1()
            .border_color(palette::border())
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |ev: &MouseDownEvent, window, cx| {
                if ev.click_count == 2 {
                    window.titlebar_double_click();
                    cx.stop_propagation();
                }
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(header_icon_btn(
                        IconKind::Search,
                        cx.listener(|this, _, window, cx| {
                            this.open_quick_switcher(window, cx);
                            cx.stop_propagation();
                        }),
                    ))
                    .child(header_icon_btn(
                        IconKind::SidebarLeft,
                        cx.listener(|this, _, _w, cx| {
                            this.sidebar_open = false;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )),
            );

        // Single-row compact filter bar: search input + active-dot filter + fold idle
        let toolbar = div()
            .flex()
            .flex_col()
            .gap_1p5()
            .px_2()
            .py_2()
            .border_b_1()
            .border_color(palette::border())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.sidebar_filter_input.clone()),
                    )
                    .child(
                        // Active-only filter toggle (green dot + count only when >0)
                        div()
                            .h(px(24.0))
                            .px_1p5()
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .bg(if self.active_only {
                                palette::accent_soft()
                            } else {
                                gpui::rgba(0x00000000)
                            })
                            .border_1()
                            .border_color(if self.active_only {
                                palette::accent_border()
                            } else {
                                palette::border()
                            })
                            .hover(|s| s.bg(palette::surface_hover()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _w, cx| {
                                    this.active_only = !this.active_only;
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child(div().w(px(6.5)).h(px(6.5)).rounded(px(99.0)).bg(
                                if active_count > 0 || self.active_only {
                                    palette::status_running()
                                } else {
                                    palette::status_idle()
                                },
                            ))
                            .when(active_count > 0, |d| {
                                d.child(
                                    div()
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if self.active_only {
                                            palette::accent()
                                        } else {
                                            palette::text_secondary()
                                        })
                                        .child(format!("{active_count}")),
                                )
                            }),
                    )
                    .child(toolbar_icon_btn(
                        IconKind::FoldVertical,
                        false,
                        cx.listener(|this, _, _w, cx| {
                            this.toggle_smart_collapse(cx);
                            cx.stop_propagation();
                        }),
                    )),
            )
            .when(self.adding_group, |d| {
                d.child(div().pt_1().child(self.group_name_input.clone()))
            });

        // PROJECTS section bar placed directly above the directory tree with a clear Folder+ button
        let projects_bar = div()
            .px_2p5()
            .pt_2()
            .pb_1()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child("PROJECTS"),
            )
            .child(
                div()
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(palette::surface_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _w, cx| {
                            this.add_project_via_picker(cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(icon(IconKind::FolderPlus, 13.5, palette::folder_amber())),
            );

        // Scrollable project & task tree
        let mut list = div()
            .id("breso-sidebar-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .px_1p5()
            .pb_2()
            .gap_1();

        let projects = self.config.projects.clone();
        let groups = self.config.project_groups.clone();

        if projects.is_empty() {
            list = list.child(
                div()
                    .px_3()
                    .py_6()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(palette::text_muted())
                            .child("No projects yet"),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_1p5()
                            .rounded(px(6.0))
                            .bg(palette::accent_soft())
                            .border_1()
                            .border_color(palette::accent_border())
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette::accent())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _w, cx| {
                                    this.add_project_via_picker(cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child("+ Add Project Folder"),
                    ),
            );
        } else {
            // 1) Pinned projects at top
            let pinned: Vec<Project> = projects.iter().filter(|p| p.pinned).cloned().collect();
            if !pinned.is_empty() {
                let mut rendered_any = false;
                let mut pinned_block = div().flex().flex_col().gap(px(2.0));
                for proj in pinned {
                    if let Some(el) = self.render_project_section(
                        &proj,
                        &sessions_by_project,
                        &filter_q,
                        compact,
                        cx,
                    ) {
                        rendered_any = true;
                        pinned_block = pinned_block.child(el);
                    }
                }
                if rendered_any {
                    list = list
                        .child(
                            div()
                                .px_2()
                                .py(px(2.0))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette::text_muted())
                                .child("PINNED"),
                        )
                        .child(pinned_block)
                        .child(div().my_1().h(px(1.0)).w_full().bg(palette::border()));
                }
            }

            // 2) Ungrouped projects
            for proj in projects
                .iter()
                .filter(|p| !p.pinned && p.group_id.is_none())
            {
                if let Some(el) =
                    self.render_project_section(proj, &sessions_by_project, &filter_q, compact, cx)
                {
                    list = list.child(el);
                }
            }

            // 3) Custom collapsible project groups
            for grp in groups {
                let grp_projects: Vec<&Project> = projects
                    .iter()
                    .filter(|p| !p.pinned && p.group_id.as_deref() == Some(grp.id.as_str()))
                    .collect();
                let gid = grp.id.clone();
                let gid_menu = grp.id.clone();
                let gid_del = grp.id.clone();
                let is_ctx_open = matches!(
                    self.open_context_menu,
                    Some(ContextMenuKind::Group { ref group_id }) if group_id == &grp.id
                );

                let mut grp_header = div()
                    .relative()
                    .mt_1p5()
                    .px_2()
                    .py_1()
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .hover(|s| s.bg(palette::surface_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _w, cx| {
                            if let Some(g) =
                                this.config.project_groups.iter_mut().find(|g| g.id == gid)
                            {
                                g.collapsed = !g.collapsed;
                                this.save_config_now(cx);
                                cx.notify();
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(palette::text_muted())
                                    .child(if grp.collapsed { "▸" } else { "▾" }),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::text_secondary())
                                    .child(grp.name.to_uppercase()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(palette::text_muted())
                                    .child(format!("({})", grp_projects.len())),
                            ),
                    )
                    .child(
                        div()
                            .px_1()
                            .rounded(px(4.0))
                            .text_size(px(11.0))
                            .text_color(palette::text_muted())
                            .hover(|s| s.bg(palette::surface_active()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _w, cx| {
                                    this.open_context_menu = Some(ContextMenuKind::Group {
                                        group_id: gid_menu.clone(),
                                    });
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child("⋯"),
                    );

                if is_ctx_open {
                    grp_header = grp_header.child(
                        deferred(
                            div()
                                .absolute()
                                .top(px(26.0))
                                .right(px(4.0))
                                .w(px(130.0))
                                .p_1()
                                .rounded(px(6.0))
                                .bg(palette::modal_bg())
                                .border_1()
                                .border_color(palette::border_strong())
                                .shadow_lg()
                                .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
                                .child(context_menu_item(
                                    "Delete Group",
                                    true,
                                    cx.listener(move |this, _, _w, cx| {
                                        this.delete_project_group(&gid_del, cx);
                                        cx.stop_propagation();
                                    }),
                                )),
                        )
                        .with_priority(1),
                    );
                }

                list = list.child(grp_header);

                if !grp.collapsed || !filter_q.is_empty() {
                    for proj in grp_projects {
                        if let Some(el) = self.render_project_section(
                            proj,
                            &sessions_by_project,
                            &filter_q,
                            compact,
                            cx,
                        ) {
                            list = list.child(el);
                        }
                    }
                }
            }
        }

        let theme = self.resolved_theme();
        let chrome = ThemeChrome::from_theme(&theme);

        // Dedicated Settings entry anchored cleanly at bottom of sidebar
        let footer = div()
            .h(px(36.0))
            .w_full()
            .px_2()
            .border_t_1()
            .border_color(chrome.border)
            .flex()
            .items_center()
            .child(
                div()
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .hover(|s| s.bg(palette::surface_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _w, cx| {
                            this.open_context_menu = None;
                            this.modal = ActiveModal::Settings {
                                tab: SettingsTab::Appearance,
                            };
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconKind::Sliders, 13.5, palette::link_blue()))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(palette::text_secondary())
                                    .child("Settings"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(palette::text_muted())
                            .child("⌘,"),
                    ),
            );

        div()
            .w(px(264.0))
            .h_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(chrome.sidebar_bg)
            .border_r_1()
            .border_color(chrome.border)
            .child(header)
            .child(toolbar)
            .child(projects_bar)
            .child(list)
            .child(footer)
    }

    fn render_project_section(
        &self,
        proj: &Project,
        sessions_by_project: &HashMap<String, Vec<SessionInfo>>,
        filter_q: &str,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let project_sessions = sessions_by_project
            .get(&proj.id)
            .cloned()
            .unwrap_or_default();

        let proj_matches = filter_q.is_empty()
            || proj.name.to_lowercase().contains(filter_q)
            || proj.path.to_lowercase().contains(filter_q);

        let has_any_sessions = !project_sessions.is_empty();
        let filtered_sessions: Vec<SessionInfo> = project_sessions
            .into_iter()
            .filter(|s| {
                let status_ok = !self.active_only
                    || s.status == SessionStatus::Running
                    || s.status == SessionStatus::Attention;
                let text_ok = filter_q.is_empty()
                    || proj_matches
                    || s.title.to_lowercase().contains(filter_q)
                    || s.agent_name.to_lowercase().contains(filter_q);
                status_ok && text_ok
            })
            .collect();

        if !filter_q.is_empty() && !proj_matches && filtered_sessions.is_empty() {
            return None;
        }
        if self.active_only && filtered_sessions.is_empty() {
            return None;
        }

        let running_count = filtered_sessions
            .iter()
            .filter(|s| s.status == SessionStatus::Running)
            .count();
        let attention_count = filtered_sessions
            .iter()
            .filter(|s| s.status == SessionStatus::Attention)
            .count();

        let pid_toggle = proj.id.clone();
        let pid_new = proj.id.clone();
        let pid_menu = proj.id.clone();
        let pid_drop_proj = proj.id.clone();
        let pid_drop_sess = proj.id.clone();
        let drag_proj = DraggedProject {
            project_id: proj.id.clone(),
            label: proj.name.clone(),
        };
        let is_ctx_open = matches!(
            self.open_context_menu,
            Some(ContextMenuKind::Project { ref project_id }) if project_id == &proj.id
        );

        let branch = self.project_branches.get(&proj.id).and_then(|b| b.clone());

        let row_py = if compact { px(4.0) } else { px(6.0) };

        let mut header = div()
            .id(gpui::SharedString::from(format!("proj-hdr-{}", proj.id)))
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .px_1p5()
            .py(row_py)
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|s| s.bg(palette::surface_hover()))
            .on_drag(drag_proj, |drag, _, _, cx| {
                cx.new(|_| DragBadgeView {
                    label: format!("📁 {}", drag.label),
                })
            })
            .on_drop(cx.listener(move |this, dragged: &DraggedProject, _w, cx| {
                this.reorder_project(&dragged.project_id, &pid_drop_proj, cx);
            }))
            .on_drop(cx.listener(move |this, dragged: &DraggedSession, _w, cx| {
                this.reorder_or_move_session(&dragged.session_id, &pid_drop_sess, None, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _w, cx| {
                    if !has_any_sessions {
                        this.open_new_task_modal(&pid_toggle, cx);
                    } else if let Some(p) =
                        this.config.projects.iter_mut().find(|p| p.id == pid_toggle)
                    {
                        p.collapsed = !p.collapsed;
                        this.save_config_now(cx);
                        cx.notify();
                    }
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .w(px(10.0))
                            .text_size(px(10.0))
                            .text_color(palette::text_muted())
                            .child(if proj.collapsed { "▸" } else { "▾" }),
                    )
                    .child(if proj.pinned {
                        div()
                            .w(px(13.5))
                            .flex()
                            .justify_center()
                            .text_size(px(11.5))
                            .text_color(palette::diff_amber())
                            .child("★")
                            .into_any_element()
                    } else {
                        icon(
                            if proj.collapsed {
                                IconKind::Folder
                            } else {
                                IconKind::FolderOpen
                            },
                            13.5,
                            palette::folder_amber(),
                        )
                        .into_any_element()
                    })
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::text_primary())
                            .truncate()
                            .child(proj.name.clone()),
                    )
                    .when(!compact && branch.is_some(), |d| {
                        d.child(
                            div()
                                .text_size(px(10.0))
                                .text_color(palette::text_muted())
                                .truncate()
                                .child(branch.clone().unwrap_or_default()),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .when(running_count > 0, |d| {
                        d.child(
                            div()
                                .px_1()
                                .rounded(px(99.0))
                                .bg(gpui::rgba(0x22c55e22))
                                .text_size(px(9.5))
                                .text_color(palette::status_running())
                                .child(format!("{running_count}")),
                        )
                    })
                    .when(attention_count > 0, |d| {
                        d.child(
                            div()
                                .px_1()
                                .rounded(px(99.0))
                                .bg(palette::accent_soft())
                                .text_size(px(9.5))
                                .text_color(palette::accent())
                                .child(format!("{attention_count}")),
                        )
                    })
                    .child(
                        div()
                            .px_1()
                            .rounded(px(4.0))
                            .text_size(px(12.0))
                            .text_color(palette::text_secondary())
                            .hover(|s| {
                                s.bg(palette::surface_active())
                                    .text_color(palette::accent())
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _w, cx| {
                                    this.open_new_task_modal(&pid_new, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child("+"),
                    )
                    .child(
                        div()
                            .px_1()
                            .rounded(px(4.0))
                            .text_size(px(11.0))
                            .text_color(palette::text_muted())
                            .hover(|s| s.bg(palette::surface_active()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _w, cx| {
                                    this.open_context_menu = Some(ContextMenuKind::Project {
                                        project_id: pid_menu.clone(),
                                    });
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child("⋯"),
                    ),
            );

        if is_ctx_open {
            header =
                header.child(deferred(self.render_project_context_menu(proj, cx)).with_priority(1));
        }

        let mut section = div().flex().flex_col().gap(px(1.0)).child(header);

        let show_children = !proj.collapsed || !filter_q.is_empty();
        if show_children && !filtered_sessions.is_empty() {
            // Codex-style idle folding: always show active/selected tasks, fold excess idle tasks
            let expanded = self.expanded_idle_projects.contains(&proj.id) || !filter_q.is_empty();
            let mut visible = Vec::new();
            let mut hidden_idle = 0usize;
            let mut idle_shown = 0usize;

            for s in filtered_sessions {
                let is_important = self.active_session_id.as_deref() == Some(s.id.as_str())
                    || s.status == SessionStatus::Running
                    || s.status == SessionStatus::Attention;
                if is_important || expanded || idle_shown < IDLE_FOLD_THRESHOLD {
                    if !is_important {
                        idle_shown += 1;
                    }
                    visible.push(s);
                } else {
                    hidden_idle += 1;
                }
            }

            let mut task_tree = div()
                .ml(px(11.0))
                .pl(px(8.0))
                .border_l_1()
                .border_color(palette::border())
                .flex()
                .flex_col()
                .gap(px(1.5));

            for s in visible {
                task_tree = task_tree.child(self.render_session_row(&s, compact, cx));
            }

            if hidden_idle > 0 {
                let pid_exp = proj.id.clone();
                task_tree = task_tree.child(
                    div()
                        .px_2()
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .text_size(px(10.5))
                        .text_color(palette::text_muted())
                        .hover(|s| {
                            s.bg(palette::surface_hover())
                                .text_color(palette::text_secondary())
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _w, cx| {
                                this.expanded_idle_projects.insert(pid_exp.clone());
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        )
                        .child(format!("▸ {hidden_idle} more")),
                );
            } else if expanded && self.expanded_idle_projects.contains(&proj.id) {
                let pid_col = proj.id.clone();
                task_tree = task_tree.child(
                    div()
                        .px_2()
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .text_size(px(10.5))
                        .text_color(palette::text_muted())
                        .hover(|s| s.bg(palette::surface_hover()))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _w, cx| {
                                this.expanded_idle_projects.remove(&pid_col);
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        )
                        .child("▾ Show fewer"),
                );
            }

            section = section.child(task_tree);
        }

        Some(section.into_any_element())
    }

    fn render_session_row(
        &self,
        s: &SessionInfo,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_active = self.active_session_id.as_deref() == Some(s.id.as_str());
        let is_renaming = self.renaming_session_id.as_deref() == Some(s.id.as_str());
        let is_ctx_open = matches!(
            self.open_context_menu,
            Some(ContextMenuKind::Session { ref session_id }) if session_id == &s.id
        );

        let dot_color = match s.status {
            SessionStatus::Running => palette::status_running(),
            SessionStatus::Attention => palette::status_attention(),
            SessionStatus::Starting => palette::status_warn(),
            _ => palette::status_idle(),
        };

        let sid_select = s.id.clone();
        let sid_menu = s.id.clone();
        let sid_drop_target = s.id.clone();
        let pid_drop_target = s.project_id.clone();
        let drag_sess = DraggedSession {
            session_id: s.id.clone(),
            label: s.title.clone(),
        };

        let row_py = if compact { px(4.0) } else { px(6.0) };

        let (badge_fg, badge_bg) = agent_badge_colors(&s.agent_id);
        let mut row = div()
            .id(gpui::SharedString::from(format!("sess-row-{}", s.id)))
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .gap_1p5()
            .pl(px(6.0))
            .pr_1p5()
            .py(row_py)
            .rounded(px(5.0))
            .cursor_pointer()
            .bg(if is_active {
                palette::surface_active()
            } else {
                gpui::rgba(0x00000000)
            })
            .hover(|st| {
                st.bg(if is_active {
                    palette::surface_active()
                } else {
                    palette::surface_hover()
                })
            })
            .on_drag(drag_sess, |drag, _, _, cx| {
                cx.new(|_| DragBadgeView {
                    label: drag.label.clone(),
                })
            })
            .on_drop(cx.listener(move |this, dragged: &DraggedSession, _w, cx| {
                if dragged.session_id != sid_drop_target {
                    this.reorder_or_move_session(
                        &dragged.session_id,
                        &pid_drop_target,
                        Some(&sid_drop_target),
                        cx,
                    );
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.select_session(&sid_select, window, cx);
                    cx.stop_propagation();
                }),
            );

        // Active cyan accent bar on left edge
        if is_active {
            row = row.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(4.0))
                    .bottom(px(4.0))
                    .w(px(2.5))
                    .rounded(px(2.0))
                    .bg(palette::accent()),
            );
        }

        if is_renaming {
            row = row.child(div().flex_1().child(self.rename_input.clone()));
        } else {
            row = row
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .min_w_0()
                        .flex_1()
                        .child(div().w(px(6.5)).h(px(6.5)).rounded(px(99.0)).bg(dot_color))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(if is_active {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_active {
                                    palette::text_primary()
                                } else if s.is_live {
                                    palette::text_secondary()
                                } else {
                                    palette::text_muted()
                                })
                                .truncate()
                                .child(s.title.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .px_1p5()
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(badge_bg)
                                .text_size(px(9.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(badge_fg)
                                .child(short_agent_badge(&s.agent_id)),
                        )
                        .child(
                            div()
                                .px_1()
                                .rounded(px(4.0))
                                .text_size(px(10.5))
                                .text_color(palette::text_muted())
                                .hover(|st| st.bg(palette::surface_active()))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _w, cx| {
                                        this.open_context_menu = Some(ContextMenuKind::Session {
                                            session_id: sid_menu.clone(),
                                        });
                                        cx.notify();
                                        cx.stop_propagation();
                                    }),
                                )
                                .child("⋯"),
                        ),
                );
        }

        if is_ctx_open {
            row = row.child(deferred(self.render_session_context_menu(s, cx)).with_priority(1));
        }

        row
    }

    fn render_project_context_menu(
        &self,
        proj: &Project,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let pid_pin = proj.id.clone();
        let pid_up = proj.id.clone();
        let pid_dn = proj.id.clone();
        let pid_rm = proj.id.clone();
        let pid_ungrp = proj.id.clone();

        let mut menu = div()
            .absolute()
            .top(px(26.0))
            .right(px(4.0))
            .w(px(164.0))
            .p_1()
            .rounded(px(7.0))
            .bg(palette::modal_bg())
            .border_1()
            .border_color(palette::border_strong())
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
            .child(context_menu_item(
                if proj.pinned {
                    "Unpin from Top"
                } else {
                    "Pin to Top"
                },
                false,
                cx.listener(move |this, _, _w, cx| {
                    this.toggle_project_pinned(&pid_pin, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(context_menu_item(
                "Move Up",
                false,
                cx.listener(move |this, _, _w, cx| {
                    this.move_project_relative(&pid_up, -1, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(context_menu_item(
                "Move Down",
                false,
                cx.listener(move |this, _, _w, cx| {
                    this.move_project_relative(&pid_dn, 1, cx);
                    cx.stop_propagation();
                }),
            ));

        menu = menu.child(div().my_1().h(px(1.0)).w_full().bg(palette::border()));
        if proj.group_id.is_some() {
            menu = menu.child(context_menu_item(
                "Remove from Group",
                false,
                cx.listener(move |this, _, _w, cx| {
                    this.move_project_to_group(&pid_ungrp, None, cx);
                    cx.stop_propagation();
                }),
            ));
        }
        for g in &self.config.project_groups {
            if proj.group_id.as_deref() == Some(g.id.as_str()) {
                continue;
            }
            let pid_mv = proj.id.clone();
            let gid_mv = g.id.clone();
            menu = menu.child(context_menu_item(
                &format!("Move to {}", g.name),
                false,
                cx.listener(move |this, _, _w, cx| {
                    this.move_project_to_group(&pid_mv, Some(gid_mv.clone()), cx);
                    cx.stop_propagation();
                }),
            ));
        }
        menu = menu.child(context_menu_item(
            "New Folder Group…",
            false,
            cx.listener(|this, _, window, cx| {
                this.open_context_menu = None;
                this.adding_group = true;
                let fh = this.group_name_input.read(cx).focus_handle(cx);
                fh.focus(window, cx);
                cx.notify();
                cx.stop_propagation();
            }),
        ));

        menu.child(div().my_1().h(px(1.0)).w_full().bg(palette::border()))
            .child(context_menu_item(
                "Remove Project",
                true,
                cx.listener(move |this, _, _w, cx| {
                    this.remove_project(&pid_rm, cx);
                    cx.stop_propagation();
                }),
            ))
    }

    fn render_session_context_menu(
        &self,
        s: &SessionInfo,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sid_ren = s.id.clone();
        let title_ren = s.title.clone();
        let sid_res = s.id.clone();
        let sid_cls = s.id.clone();

        div()
            .absolute()
            .top(px(24.0))
            .right(px(4.0))
            .w(px(150.0))
            .p_1()
            .rounded(px(7.0))
            .bg(palette::modal_bg())
            .border_1()
            .border_color(palette::border_strong())
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
            .child(context_menu_item(
                "Rename Task",
                false,
                cx.listener(move |this, _, window, cx| {
                    this.begin_rename_session(&sid_ren, &title_ren, window, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(context_menu_item(
                "Restart Fresh",
                false,
                cx.listener(move |this, _, window, cx| {
                    this.resume_session(&sid_res, true, window, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(div().my_1().h(px(1.0)).w_full().bg(palette::border()))
            .child(context_menu_item(
                "Close Task",
                true,
                cx.listener(move |this, _, window, cx| {
                    this.request_close_session(&sid_cls, window, cx);
                    cx.stop_propagation();
                }),
            ))
    }
}

struct DragBadgeView {
    label: String,
}

impl gpui::Render for DragBadgeView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2p5()
            .py_1()
            .rounded(px(6.0))
            .bg(palette::modal_bg())
            .border_1()
            .border_color(palette::accent_border())
            .shadow_md()
            .text_size(px(11.5))
            .text_color(palette::text_primary())
            .child(self.label.clone())
    }
}

fn header_icon_btn(
    kind: IconKind,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .w(px(26.0))
        .h(px(26.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(palette::surface_hover()))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(icon(kind, 13.5, palette::text_secondary()))
}

fn toolbar_icon_btn(
    kind: IconKind,
    active: bool,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .w(px(24.0))
        .h(px(24.0))
        .rounded(px(5.0))
        .flex()
        .items_center()
        .justify_center()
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
            palette::border()
        })
        .hover(|s| s.bg(palette::surface_hover()))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(icon(
            kind,
            13.0,
            if active {
                palette::accent()
            } else {
                palette::text_secondary()
            },
        ))
}

fn context_menu_item(
    label: &str,
    danger: bool,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .px_2()
        .py_1()
        .rounded(px(4.0))
        .cursor_pointer()
        .text_size(px(11.5))
        .text_color(if danger {
            palette::status_danger()
        } else {
            palette::text_primary()
        })
        .hover(|s| s.bg(palette::surface_hover()))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label.to_string())
}

fn short_agent_badge(agent_id: &str) -> &'static str {
    match agent_id {
        "claude" => "claude",
        "codex" => "codex",
        "gemini" => "gemini",
        "agy" => "agy",
        "opencode" => "opencode",
        "aider" => "aider",
        "shell" => "zsh",
        _ => "cli",
    }
}
