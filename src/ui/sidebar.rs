use crate::models::{Project, SessionInfo, SessionStatus};
use crate::platform;
use crate::remote_ssh;
use crate::ui::icons::{icon, IconKind};
use crate::ui::workspace::{
    BresoWorkspace, ContextMenuKind, DraggedProject, DraggedSession, SidebarFilterTab,
    IDLE_FOLD_THRESHOLD,
};
use crate::ui::{living_agent_glyph, palette, render_team_kind_tag};
use gpui::{
    div, prelude::*, px, AnyElement, Context, Focusable, FontWeight, IntoElement, MouseButton,
    MouseDownEvent, Window, WindowControlArea,
};
use std::collections::HashMap;

impl BresoWorkspace {
    pub(crate) fn render_sidebar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let chrome = self.chrome();
        let compact = self.config.sidebar_density == "compact";
        let all_sessions = self.all_session_infos();
        let filter_q = self.sidebar_filter.trim().to_lowercase();
        let all_waiting_sessions: Vec<SessionInfo> = all_sessions
            .iter()
            .filter(|s| s.status == SessionStatus::Attention)
            .cloned()
            .collect();
        let waiting_count = all_waiting_sessions.len();
        let active_viewing_sid = (self.view_mode
            == crate::ui::workspace::WorkspaceViewMode::Terminal
            && self.window_is_active)
            .then_some(self.active_session_id.as_deref())
            .flatten();
        let waiting_sessions: Vec<SessionInfo> = all_waiting_sessions
            .into_iter()
            .filter(|s| {
                // Skip the task currently active in the foreground Terminal view: popping a jump
                // card for the session the user is already staring at only shifts the project tree.
                active_viewing_sid != Some(s.id.as_str())
                    && (filter_q.is_empty()
                        || s.title.to_lowercase().contains(&filter_q)
                        || s.agent_name.to_lowercase().contains(&filter_q))
            })
            .collect();
        let needs_you_count = waiting_sessions.len();
        let running_count = all_sessions
            .iter()
            .filter(|s| s.status == SessionStatus::Running)
            .count();

        // Hide bound post-turn subagent sessions from top-level rows; they render nested
        // beneath their parent main task directly in the project tree.
        let bound_subagent_sids: std::collections::HashSet<String> = self
            .subagent_sets
            .iter()
            .flat_map(|set| set.bound_sessions.values().cloned())
            .collect();

        // Group sessions by project_id preserving task order
        let mut sessions_by_project: HashMap<String, Vec<SessionInfo>> = HashMap::new();
        for s in all_sessions {
            if bound_subagent_sids.contains(&s.id) {
                continue;
            }
            sessions_by_project
                .entry(s.project_id.clone())
                .or_default()
                .push(s);
        }

        // Seamless 38px window header row: clean macOS traffic-light clearance beside the 48px Left Rail
        // (no awkward wordmark beside traffic lights; Breso `>_` emblem lives cleanly in the Left Rail).
        let header = div()
            .flex_shrink_0()
            .h(px(38.0))
            .w_full()
            .flex()
            .items_center()
            .justify_end()
            .pl(if platform::IS_MACOS {
                px(30.0)
            } else {
                px(12.0)
            })
            .pr_2()
            .border_b_1()
            .border_color(chrome.border)
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |ev: &MouseDownEvent, window, cx| {
                if ev.click_count == 2 {
                    window.titlebar_double_click();
                    cx.stop_propagation();
                }
            })
            .child(div().flex().items_center().gap_1().child(header_icon_btn(
                IconKind::SidebarLeft,
                cx.listener(|this, _, _w, cx| {
                    this.sidebar_open = false;
                    cx.notify();
                    cx.stop_propagation();
                }),
            )));

        // OpenBot-inspired tactile toolbar: rounded pill search + high-contrast circular `+` button
        // followed by crisp underline filter tabs: `All | Waiting (N) | Running (M)` + smart-fold
        let target_pid_for_plus = self
            .active_session_info()
            .map(|s| s.project_id)
            .or_else(|| self.config.projects.first().map(|p| p.id.clone()));
        let cur_tab = self.sidebar_filter_tab;
        let toolbar = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .px_2p5()
            .pt_2p5()
            .pb_1p5()
            .border_b_1()
            .border_color(chrome.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .rounded(px(99.0))
                            .bg(chrome.surface)
                            .border_1()
                            .border_color(chrome.border)
                            .px_1()
                            .child(self.sidebar_filter_input.clone()),
                    )
                    .child(
                        // Crisp high-contrast circular `+` primary CTA (paper white on dark, deep ink on light)
                        div()
                            .flex_shrink_0()
                            .w(px(26.0))
                            .h(px(26.0))
                            .rounded(px(99.0))
                            .bg(chrome.cta_bg)
                            .shadow_sm()
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.opacity(0.88))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _w, cx| {
                                    if let Some(ref pid) = target_pid_for_plus {
                                        this.open_new_task_modal(pid, cx);
                                    } else {
                                        this.add_project_via_picker(cx);
                                    }
                                    cx.stop_propagation();
                                }),
                            )
                            .child(icon(IconKind::Plus, 13.5, chrome.cta_fg)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(sidebar_underline_tab(
                                lang.t("All", "全部"),
                                None,
                                cur_tab == SidebarFilterTab::All,
                                chrome.accent,
                                chrome,
                                cx.listener(|this, _, _w, cx| {
                                    this.sidebar_filter_tab = SidebarFilterTab::All;
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            ))
                            .child(sidebar_underline_tab(
                                lang.t("Waiting", "待处理"),
                                (waiting_count > 0).then_some(waiting_count),
                                cur_tab == SidebarFilterTab::Waiting,
                                palette::diff_amber(),
                                chrome,
                                cx.listener(|this, _, _w, cx| {
                                    this.sidebar_filter_tab = SidebarFilterTab::Waiting;
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            ))
                            .child(sidebar_underline_tab(
                                lang.t("Running", "运行中"),
                                (running_count > 0).then_some(running_count),
                                cur_tab == SidebarFilterTab::Running,
                                palette::status_running(),
                                chrome,
                                cx.listener(|this, _, _w, cx| {
                                    this.sidebar_filter_tab = SidebarFilterTab::Running;
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )),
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
            .id("sidebar-projects-drop-bar")
            .flex_shrink_0()
            .mx_1()
            .px_1p5()
            .pt_2()
            .pb_1()
            .rounded(px(5.0))
            .flex()
            .items_center()
            .justify_between()
            .drag_over::<DraggedProject>(|st, _drag, _w, _cx| {
                st.bg(palette::accent_soft())
                    .border_b_2()
                    .border_color(palette::accent())
            })
            .on_drop(cx.listener(|this, dragged: &DraggedProject, _w, cx| {
                this.drop_project_to_bucket(&dragged.project_id, false, None, false, cx);
            }))
            .child(
                div()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::text_muted())
                    .child(lang.t("PROJECTS", "项目")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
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
                                cx.listener(|this, _, window, cx| {
                                    this.open_add_ssh_modal(window, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(icon(IconKind::RemoteHost, 13.0, palette::ssh_cyan())),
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
                    ),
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
            .gap_1()
            .on_scroll(cx.listener(|this, _, _w, cx| {
                if this.open_context_menu.is_some() {
                    this.open_context_menu = None;
                    cx.notify();
                }
            }));

        // OpenBot-inspired `Needs You` auto-pinned section at the top whenever agents are waiting.
        // Skip on the `Waiting` tab to avoid duplicating the filtered project tree below.
        if !waiting_sessions.is_empty()
            && cur_tab != SidebarFilterTab::Running
            && cur_tab != SidebarFilterTab::Waiting
        {
            let mut needs_col = div()
                .mb_1p5()
                .p_1p5()
                .rounded(px(8.0))
                .bg(palette::diff_amber_soft())
                .border_1()
                .border_color(gpui::rgba(0xf59e0b44))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .px_1()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(9.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette::diff_amber())
                                .child(lang.t("NEEDS YOU", "等你处理")),
                        )
                        .child(
                            div()
                                .px_1p5()
                                .py(px(0.5))
                                .rounded(px(99.0))
                                .bg(palette::diff_amber())
                                .text_size(px(8.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette::on_amber())
                                .child(format!("{needs_you_count}")),
                        ),
                );
            for ws in &waiting_sessions {
                let sid_jump = ws.id.clone();
                let proj_label = self
                    .config
                    .projects
                    .iter()
                    .find(|p| p.id == ws.project_id)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                let accent_hex = self
                    .config
                    .agents
                    .iter()
                    .find(|a| a.id == ws.agent_id)
                    .and_then(|a| a.accent_color.as_deref());
                let team_kind = self
                    .team_runs
                    .iter()
                    .find(|r| r.id == ws.id)
                    .map(|r| r.kind);
                let subline = match team_kind {
                    Some(crate::team::TeamKind::Workflow) => {
                        format!("Team Workflow · {proj_label}")
                    }
                    Some(crate::team::TeamKind::Swarm) => format!("Team Swarm · {proj_label}"),
                    None => proj_label,
                };
                needs_col = needs_col.child(
                    div()
                        .px_1p5()
                        .py_1()
                        .rounded(px(6.0))
                        .bg(chrome.surface)
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap_2()
                        .hover(|s| s.bg(chrome.surface_hover))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.select_session(&sid_jump, window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(living_agent_glyph(
                            &ws.agent_id,
                            accent_hex,
                            ws.status.clone(),
                            self.pulse_tick,
                            22.0,
                            false,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(chrome.text_primary)
                                                .truncate()
                                                .child(ws.title.clone()),
                                        )
                                        .when_some(team_kind, |d, kind| {
                                            d.child(render_team_kind_tag(kind, &self.font_family))
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(chrome.text_muted)
                                        .truncate()
                                        .child(subline),
                                ),
                        ),
                );
            }
            list = list.child(needs_col);
        }

        let projects = self.config.projects.clone();
        let groups = self.config.project_groups.clone();
        let project_indices: HashMap<String, usize> = projects
            .iter()
            .enumerate()
            .map(|(i, p)| (p.id.clone(), i))
            .collect();
        let task_indices: HashMap<String, usize> = self
            .tasks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id.clone(), i))
            .collect();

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
                            .child(lang.t("No projects yet", "暂无项目")),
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
                            .child(lang.t("+ Add Project Folder", "+ 添加本地项目")),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_1p5()
                            .rounded(px(6.0))
                            .bg(palette::ssh_cyan_soft())
                            .border_1()
                            .border_color(palette::ssh_cyan())
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette::ssh_cyan())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.open_add_ssh_modal(window, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(lang.t("+ Connect SSH Host", "+ 连接远程 SSH")),
                    ),
            );
        } else {
            // 1) Pinned projects at top
            let pinned: Vec<Project> = projects.iter().filter(|p| p.pinned).cloned().collect();
            if !pinned.is_empty() {
                let mut rendered_any = false;
                let mut pinned_block = div().flex().flex_col().gap(px(2.0));
                for proj in pinned {
                    let proj_idx = project_indices.get(&proj.id).copied().unwrap_or(0);
                    if let Some(el) = self.render_project_section(
                        &proj,
                        proj_idx,
                        &sessions_by_project,
                        &task_indices,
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
                                .id("sidebar-pinned-drop-bar")
                                .px_2()
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette::text_muted())
                                .drag_over::<DraggedProject>(|st, _drag, _w, _cx| {
                                    st.bg(palette::accent_soft())
                                        .border_b_2()
                                        .border_color(palette::accent())
                                })
                                .on_drop(cx.listener(|this, dragged: &DraggedProject, _w, cx| {
                                    this.drop_project_to_bucket(
                                        &dragged.project_id,
                                        true,
                                        None,
                                        false,
                                        cx,
                                    );
                                }))
                                .child(lang.t("PINNED", "置顶")),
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
                let proj_idx = project_indices.get(&proj.id).copied().unwrap_or(0);
                if let Some(el) = self.render_project_section(
                    proj,
                    proj_idx,
                    &sessions_by_project,
                    &task_indices,
                    &filter_q,
                    compact,
                    cx,
                ) {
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
                let gid_drop = grp.id.clone();
                let gid_menu = grp.id.clone();
                let gid_rclick = grp.id.clone();

                let grp_header = div()
                    .id(gpui::SharedString::from(format!("grp-hdr-{}", grp.id)))
                    .relative()
                    .flex_shrink_0()
                    .mt_1p5()
                    .px_2()
                    .py_1()
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .cursor_pointer()
                    .hover(|s| s.bg(palette::surface_hover()))
                    .drag_over::<DraggedProject>(|st, _drag, _w, _cx| {
                        st.bg(palette::accent_soft())
                            .border_1()
                            .border_color(palette::accent())
                    })
                    .on_drop(cx.listener(move |this, dragged: &DraggedProject, _w, cx| {
                        this.drop_project_to_bucket(
                            &dragged.project_id,
                            false,
                            Some(gid_drop.clone()),
                            false,
                            cx,
                        );
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _w, cx| {
                            this.proxy_menu_open = false;
                            this.external_menu_open = false;
                            this.open_context_menu = Some(ContextMenuKind::Group {
                                group_id: gid_rclick.clone(),
                                pos: ev.position,
                            });
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(move |this, _, _w, cx| {
                        this.open_context_menu = None;
                        if let Some(g) = this.config.project_groups.iter_mut().find(|g| g.id == gid)
                        {
                            g.collapsed = !g.collapsed;
                            this.save_config_now(cx);
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(10.0))
                                    .text_color(palette::text_muted())
                                    .child(if grp.collapsed { "▸" } else { "▾" }),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::text_secondary())
                                    .truncate()
                                    .child(grp.name.to_uppercase()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(10.0))
                                    .text_color(palette::text_muted())
                                    .child(format!("({})", grp_projects.len())),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_1()
                            .rounded(px(4.0))
                            .text_size(px(11.0))
                            .text_color(palette::text_muted())
                            .hover(|s| s.bg(palette::surface_active()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _w, cx| {
                                    this.proxy_menu_open = false;
                                    this.external_menu_open = false;
                                    let same = matches!(
                                        this.open_context_menu,
                                        Some(ContextMenuKind::Group { ref group_id, .. })
                                            if group_id == &gid_menu
                                    );
                                    this.open_context_menu = if same {
                                        None
                                    } else {
                                        Some(ContextMenuKind::Group {
                                            group_id: gid_menu.clone(),
                                            pos: ev.position,
                                        })
                                    };
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child("⋯"),
                    );

                list = list.child(grp_header);

                if !grp.collapsed || !filter_q.is_empty() {
                    for proj in grp_projects {
                        let proj_idx = project_indices.get(&proj.id).copied().unwrap_or(0);
                        if let Some(el) = self.render_project_section(
                            proj,
                            proj_idx,
                            &sessions_by_project,
                            &task_indices,
                            &filter_q,
                            compact,
                            cx,
                        ) {
                            list = list.child(el);
                        }
                    }
                }
            }

            // Bottom tail drop zone so dragging a project below the last row moves it to the end
            list = list.child(
                div()
                    .id("sidebar-bottom-drop-zone")
                    .flex_1()
                    .flex_shrink_0()
                    .min_h(px(36.0))
                    .rounded(px(5.0))
                    .drag_over::<DraggedProject>(|st, _drag, _w, _cx| {
                        st.border_t_2()
                            .border_color(palette::accent())
                            .bg(palette::accent_soft())
                    })
                    .on_drop(cx.listener(|this, dragged: &DraggedProject, _w, cx| {
                        this.drop_project_to_bucket(
                            &dragged.project_id,
                            dragged.source_pinned,
                            dragged.source_group_id.clone(),
                            true,
                            cx,
                        );
                    })),
            );
        }

        div()
            .flex_shrink_0()
            .w(px(262.0))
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
    }

    #[allow(clippy::too_many_arguments)]
    fn render_project_section(
        &self,
        proj: &Project,
        proj_idx: usize,
        sessions_by_project: &HashMap<String, Vec<SessionInfo>>,
        task_indices: &HashMap<String, usize>,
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
            || proj.path.to_lowercase().contains(filter_q)
            || proj
                .target
                .ssh_host()
                .is_some_and(|h| h.to_lowercase().contains(filter_q));

        let has_any_sessions = !project_sessions.is_empty();
        let filtered_sessions: Vec<SessionInfo> = project_sessions
            .into_iter()
            .filter(|s| {
                let status_ok = match self.sidebar_filter_tab {
                    SidebarFilterTab::All => true,
                    SidebarFilterTab::Waiting => s.status == SessionStatus::Attention,
                    SidebarFilterTab::Running => s.status == SessionStatus::Running,
                };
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
        if self.sidebar_filter_tab != SidebarFilterTab::All && filtered_sessions.is_empty() {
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
        let pid_rclick = proj.id.clone();
        let pid_drop_proj = proj.id.clone();
        let pid_drop_sess = proj.id.clone();
        let pid_drag_over = proj.id.clone();
        let proj_pinned = proj.pinned;
        let proj_group_id = proj.group_id.clone();
        let drag_proj = DraggedProject {
            project_id: proj.id.clone(),
            label: proj.name.clone(),
            source_index: proj_idx,
            source_pinned: proj.pinned,
            source_group_id: proj.group_id.clone(),
        };

        let branch = self.project_branches.get(&proj.id).and_then(|b| b.clone());

        let row_py = if compact { px(4.0) } else { px(6.0) };

        let header = div()
            .id(gpui::SharedString::from(format!("proj-hdr-{}", proj.id)))
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .px_1p5()
            .py(row_py)
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|s| s.bg(palette::surface_hover()))
            .on_drag(drag_proj, |drag, _, _, cx| {
                cx.new(|_| DragBadgeView {
                    label: drag.label.clone(),
                    is_project: true,
                })
            })
            .drag_over::<DraggedSession>(|st, _drag, _w, _cx| {
                st.bg(palette::accent_soft())
                    .border_1()
                    .border_color(palette::accent())
            })
            .on_drop(cx.listener(move |this, dragged: &DraggedSession, _w, cx| {
                this.reorder_or_move_session(&dragged.session_id, &pid_drop_sess, None, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _w, cx| {
                    this.proxy_menu_open = false;
                    this.external_menu_open = false;
                    this.open_context_menu = Some(ContextMenuKind::Project {
                        project_id: pid_rclick.clone(),
                        pos: ev.position,
                    });
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .on_click(cx.listener(move |this, _, _w, cx| {
                this.open_context_menu = None;
                if !has_any_sessions {
                    this.open_new_task_modal(&pid_toggle, cx);
                } else if let Some(p) = this.config.projects.iter_mut().find(|p| p.id == pid_toggle)
                {
                    p.collapsed = !p.collapsed;
                    this.save_config_now(cx);
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(10.0))
                            .text_size(px(10.0))
                            .text_color(palette::text_muted())
                            .child(if proj.collapsed { "▸" } else { "▾" }),
                    )
                    .child(if proj.pinned {
                        div()
                            .flex_shrink_0()
                            .w(px(13.5))
                            .flex()
                            .justify_center()
                            .text_size(px(11.5))
                            .text_color(if proj.target.is_ssh() {
                                palette::ssh_cyan()
                            } else {
                                palette::diff_amber()
                            })
                            .child("★")
                            .into_any_element()
                    } else if proj.target.is_ssh() {
                        div()
                            .flex_shrink_0()
                            .child(icon(IconKind::RemoteHost, 13.0, palette::ssh_cyan()))
                            .into_any_element()
                    } else {
                        div()
                            .flex_shrink_0()
                            .child(icon(
                                if proj.collapsed {
                                    IconKind::Folder
                                } else {
                                    IconKind::FolderOpen
                                },
                                13.5,
                                palette::folder_amber(),
                            ))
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
                    .when_some(proj.target.ssh_host().map(str::to_string), |d, host| {
                        let badge = if proj.name == host {
                            "SSH".to_string()
                        } else {
                            host
                        };
                        d.child(
                            div()
                                .flex_shrink_0()
                                .px_1()
                                .py(px(0.5))
                                .rounded(px(3.5))
                                .bg(palette::ssh_cyan_soft())
                                .text_size(px(9.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette::ssh_cyan())
                                .max_w(px(74.0))
                                .truncate()
                                .child(badge),
                        )
                    })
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
                    .flex_shrink_0()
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
                                cx.listener(move |this, ev: &MouseDownEvent, _w, cx| {
                                    this.proxy_menu_open = false;
                                    this.external_menu_open = false;
                                    let same = matches!(
                                        this.open_context_menu,
                                        Some(ContextMenuKind::Project { ref project_id, .. })
                                            if project_id == &pid_menu
                                    );
                                    this.open_context_menu = if same {
                                        None
                                    } else {
                                        Some(ContextMenuKind::Project {
                                            project_id: pid_menu.clone(),
                                            pos: ev.position,
                                        })
                                    };
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child("⋯"),
                    ),
            );

        let mut section = div()
            .id(gpui::SharedString::from(format!("proj-sec-{}", proj.id)))
            .flex_shrink_0()
            .rounded(px(6.0))
            .flex()
            .flex_col()
            .gap(px(1.0))
            .drag_over::<DraggedProject>(move |st, dragged, _w, _cx| {
                if dragged.project_id == pid_drag_over {
                    return st;
                }
                let same_bucket = dragged.source_pinned == proj_pinned
                    && dragged.source_group_id == proj_group_id;
                if same_bucket && dragged.source_index < proj_idx {
                    st.border_b_2()
                        .border_color(palette::accent())
                        .bg(palette::accent_soft())
                } else {
                    st.border_t_2()
                        .border_color(palette::accent())
                        .bg(palette::accent_soft())
                }
            })
            .on_drop(cx.listener(move |this, dragged: &DraggedProject, _w, cx| {
                this.reorder_project(&dragged.project_id, &pid_drop_proj, cx);
            }))
            .child(header);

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

            let chrome = self.chrome();
            for s in visible {
                let sess_idx = task_indices.get(&s.id).copied().unwrap_or(0);
                task_tree = task_tree.child(self.render_session_row(&s, sess_idx, compact, cx));
                if let Some(run) = self.team_runs.iter().find(|r| r.id == s.id).cloned() {
                    for member in &run.members {
                        task_tree = task_tree
                            .child(self.render_team_member_nested_row(&run, member, chrome, cx));
                    }
                } else if self.task_supports_subagents(&s.id, &s.agent_id) {
                    for sa_row in self.render_subagent_nested_rows(&s.id, chrome, cx) {
                        task_tree = task_tree.child(sa_row);
                    }
                }
            }

            if hidden_idle > 0 {
                let lang = self.config.language;
                let pid_exp = proj.id.clone();
                let more_lbl = if lang.is_zh() {
                    format!("▸ 展开其余 {hidden_idle} 项")
                } else {
                    format!("▸ {hidden_idle} more")
                };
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
                        .child(more_lbl),
                );
            } else if expanded
                && self.expanded_idle_projects.contains(&proj.id)
                && idle_shown > IDLE_FOLD_THRESHOLD
            {
                let lang = self.config.language;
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
                        .child(lang.t("▾ Show fewer", "▾ 收起空闲项")),
                );
            }

            section = section.child(task_tree);
        }

        Some(section.into_any_element())
    }

    fn render_session_row(
        &self,
        s: &SessionInfo,
        sess_idx: usize,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let chrome = self.chrome();
        let is_active = self.active_session_id.as_deref() == Some(s.id.as_str());
        let is_renaming = self.renaming_session_id.as_deref() == Some(s.id.as_str());

        let sid_select = s.id.clone();
        let sid_menu = s.id.clone();
        let sid_rclick = s.id.clone();
        let sid_drop_target = s.id.clone();
        let pid_drop_target = s.project_id.clone();
        let sid_drag_over = s.id.clone();
        let pid_drag_over = s.project_id.clone();
        let drag_sess = DraggedSession {
            session_id: s.id.clone(),
            project_id: s.project_id.clone(),
            label: s.title.clone(),
            source_index: sess_idx,
        };

        let row_py = if compact { px(4.0) } else { px(5.5) };
        let glyph_size = if compact { 20.0 } else { 24.0 };

        let agent_preset = self.config.agents.iter().find(|a| a.id == s.agent_id);
        let accent_hex = agent_preset.and_then(|a| a.accent_color.as_deref());
        let team_kind = self.team_runs.iter().find(|r| r.id == s.id).map(|r| r.kind);
        let mut row = div()
            .id(gpui::SharedString::from(format!("sess-row-{}", s.id)))
            .relative()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .gap_1p5()
            .pl(px(6.0))
            .pr_1p5()
            .py(row_py)
            .rounded(px(7.0))
            .cursor_pointer()
            .bg(if is_active {
                chrome.surface_active
            } else {
                gpui::rgba(0x00000000)
            })
            .hover(|st| {
                st.bg(if is_active {
                    chrome.surface_active
                } else {
                    chrome.surface_hover
                })
            })
            .when(!is_renaming, |d| {
                d.on_drag(drag_sess, |drag, _, _, cx| {
                    cx.new(|_| DragBadgeView {
                        label: drag.label.clone(),
                        is_project: false,
                    })
                })
            })
            .drag_over::<DraggedSession>(move |st, dragged, _w, _cx| {
                if dragged.session_id == sid_drag_over {
                    return st;
                }
                if dragged.project_id == pid_drag_over && dragged.source_index < sess_idx {
                    st.border_b_2()
                        .border_color(palette::accent())
                        .bg(palette::accent_soft())
                } else {
                    st.border_t_2()
                        .border_color(palette::accent())
                        .bg(palette::accent_soft())
                }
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
            .when(!is_renaming, |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, _w, cx| {
                        this.proxy_menu_open = false;
                        this.external_menu_open = false;
                        this.open_context_menu = Some(ContextMenuKind::Session {
                            session_id: sid_rclick.clone(),
                            pos: ev.position,
                        });
                        cx.notify();
                        cx.stop_propagation();
                    }),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_session(&sid_select, window, cx);
                }))
            });

        // Active accent bar on left edge
        if is_active {
            row = row.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(5.0))
                    .bottom(px(5.0))
                    .w(px(2.5))
                    .rounded(px(99.0))
                    .bg(chrome.accent),
            );
        }

        if is_renaming {
            let lang = self.config.language;
            row = row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_1p5()
                    .py(px(1.5))
                    .rounded(px(5.0))
                    .bg(chrome.surface)
                    .border_1()
                    .border_color(chrome.accent_border)
                    .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
                    .child(div().flex_1().min_w_0().child(self.rename_input.clone()))
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_1()
                            .rounded(px(3.5))
                            .cursor_pointer()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(chrome.accent)
                            .hover(|s| s.bg(chrome.surface_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    let val = this.rename_input.read(cx).text().to_string();
                                    this.commit_rename(&val, window, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child("✓"),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_1()
                            .rounded(px(3.5))
                            .cursor_pointer()
                            .text_size(px(10.0))
                            .text_color(chrome.text_muted)
                            .hover(|s| s.bg(chrome.surface_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.renaming_session_id = None;
                                    let fh = this.terminal_view.read(cx).focus_handle(cx);
                                    fh.focus(window, cx);
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child(lang.t("×", "×")),
                    ),
            );
        } else {
            row = row
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .flex_1()
                        .child(living_agent_glyph(
                            &s.agent_id,
                            accent_hex,
                            s.status.clone(),
                            self.pulse_tick,
                            glyph_size,
                            is_active,
                        ))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(if is_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_active {
                                    chrome.text_primary
                                } else if s.is_live {
                                    chrome.text_secondary
                                } else {
                                    chrome.text_muted
                                })
                                .truncate()
                                .child(s.title.clone()),
                        )
                        .when_some(team_kind, |d, kind| {
                            d.child(render_team_kind_tag(kind, &self.font_family))
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .when(s.worktree_branch.is_some(), |d| {
                            d.child(
                                div()
                                    .px_1()
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(palette::branch_violet_soft())
                                    .text_size(px(9.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::branch_violet())
                                    .child("⑂"),
                            )
                        })
                        .when_some(
                            self.task_supports_subagents(&s.id, &s.agent_id)
                                .then(|| self.subagent_pill_summary(&s.id))
                                .flatten(),
                            |d, (total, running, has_issue, paused)| {
                                let expanded = self.expanded_subagent_tasks.contains(&s.id);
                                let tid_toggle = s.id.clone();
                                let arrow = if expanded { "▾" } else { "▸" };
                                let label = if running > 0 {
                                    format!("{arrow} {running}/{total}")
                                } else if has_issue {
                                    format!("{arrow} {total}!")
                                } else if paused {
                                    if self.config.language.is_zh() {
                                        format!("{arrow} {total} 手动")
                                    } else {
                                        format!("{arrow} {total} manual")
                                    }
                                } else {
                                    format!("{arrow} {total}")
                                };
                                let tokens = chrome.status_tokens();
                                let (bg, fg) = if running > 0 || has_issue {
                                    (tokens.attention_soft, tokens.attention)
                                } else if paused {
                                    (chrome.surface, chrome.text_muted)
                                } else if expanded {
                                    (chrome.accent_soft, chrome.accent)
                                } else {
                                    (chrome.surface_hover, chrome.text_muted)
                                };
                                d.child(
                                    div()
                                        .px_1()
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(bg)
                                        .cursor_pointer()
                                        .text_size(px(9.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(fg)
                                        .hover(|st| st.opacity(0.85))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _w, cx| {
                                                if !this.expanded_subagent_tasks.remove(&tid_toggle)
                                                {
                                                    this.expanded_subagent_tasks
                                                        .insert(tid_toggle.clone());
                                                }
                                                cx.notify();
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .child(label),
                                )
                            },
                        )
                        .child(
                            div()
                                .px_1()
                                .rounded(px(4.0))
                                .text_size(px(10.5))
                                .text_color(chrome.text_muted)
                                .hover(|st| st.bg(chrome.surface_hover))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, ev: &MouseDownEvent, _w, cx| {
                                        this.proxy_menu_open = false;
                                        this.external_menu_open = false;
                                        let same = matches!(
                                            this.open_context_menu,
                                            Some(ContextMenuKind::Session { ref session_id, .. })
                                                if session_id == &sid_menu
                                        );
                                        this.open_context_menu = if same {
                                            None
                                        } else {
                                            Some(ContextMenuKind::Session {
                                                session_id: sid_menu.clone(),
                                                pos: ev.position,
                                            })
                                        };
                                        cx.notify();
                                        cx.stop_propagation();
                                    }),
                                )
                                .child("⋯"),
                        ),
                );
        }

        row
    }

    pub(crate) fn render_floating_context_menu(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let lang = self.config.language;
        let menu_kind = self.open_context_menu.clone()?;
        let vp = window.viewport_size();
        let vp_w = f32::from(vp.width);
        let vp_h = f32::from(vp.height);

        match menu_kind {
            ContextMenuKind::Group { group_id, pos } => {
                if !self.config.project_groups.iter().any(|g| g.id == group_id) {
                    return None;
                }
                let menu_w = 148.0;
                let menu_h = 38.0;
                let (left, top) = compute_clamped_menu_origin(
                    f32::from(pos.x),
                    f32::from(pos.y),
                    menu_w,
                    menu_h,
                    vp_w,
                    vp_h,
                );
                let gid_del = group_id;
                Some(
                    div()
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(menu_w))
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
                        .on_mouse_down(MouseButton::Right, |_, _w, cx| cx.stop_propagation())
                        .child(context_menu_item(
                            lang.t("Delete Group", "删除分组"),
                            true,
                            cx.listener(move |this, _, _w, cx| {
                                this.delete_project_group(&gid_del, cx);
                                cx.stop_propagation();
                            }),
                        ))
                        .into_any_element(),
                )
            }
            ContextMenuKind::Project { project_id, pos } => {
                let proj = self
                    .config
                    .projects
                    .iter()
                    .find(|p| p.id == project_id)?
                    .clone();
                Some(
                    self.render_project_context_menu(&proj, pos, vp_w, vp_h, cx)
                        .into_any_element(),
                )
            }
            ContextMenuKind::Session { session_id, pos } => {
                let sess = self
                    .all_session_infos()
                    .into_iter()
                    .find(|s| s.id == session_id)?;
                Some(
                    self.render_session_context_menu(&sess, pos, vp_w, vp_h, cx)
                        .into_any_element(),
                )
            }
        }
    }

    fn render_project_context_menu(
        &self,
        proj: &Project,
        pos: gpui::Point<gpui::Pixels>,
        vp_w: f32,
        vp_h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let pid_pin = proj.id.clone();
        let pid_up = proj.id.clone();
        let pid_dn = proj.id.clone();
        let pid_rm = proj.id.clone();
        let pid_ungrp = proj.id.clone();

        let ssh_cmd_opt = remote_ssh::build_ssh_display_command(&proj.target);
        let other_groups_count = self
            .config
            .project_groups
            .iter()
            .filter(|g| proj.group_id.as_deref() != Some(g.id.as_str()))
            .count();
        let item_count = 3 // Pin, Move Up, Move Down
            + usize::from(proj.group_id.is_some())
            + other_groups_count
            + 1 // New Folder Group
            + if ssh_cmd_opt.is_some() { 2 } else { 0 } // Edit SSH + Copy SSH
            + 1; // Remove Project
        let divider_count = 2 + usize::from(ssh_cmd_opt.is_some());
        let raw_est_h = (item_count as f32) * 26.0 + (divider_count as f32) * 10.0 + 12.0;
        let max_menu_h = (vp_h - 24.0).clamp(120.0, 360.0);
        let menu_h = raw_est_h.min(max_menu_h);
        let menu_w = 186.0;
        let (left, top) = compute_clamped_menu_origin(
            f32::from(pos.x),
            f32::from(pos.y),
            menu_w,
            menu_h,
            vp_w,
            vp_h,
        );

        let mut menu = div()
            .id("sidebar-project-ctx-menu")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(menu_w))
            .max_h(px(max_menu_h))
            .overflow_y_scroll()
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
            .on_mouse_down(MouseButton::Right, |_, _w, cx| cx.stop_propagation())
            .child(context_menu_item(
                if proj.pinned {
                    lang.t("Unpin from Top", "取消置顶")
                } else {
                    lang.t("Pin to Top", "置顶项目")
                },
                false,
                cx.listener(move |this, _, _w, cx| {
                    this.toggle_project_pinned(&pid_pin, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(context_menu_item(
                lang.t("Move Up", "上移"),
                false,
                cx.listener(move |this, _, _w, cx| {
                    this.move_project_relative(&pid_up, -1, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(context_menu_item(
                lang.t("Move Down", "下移"),
                false,
                cx.listener(move |this, _, _w, cx| {
                    this.move_project_relative(&pid_dn, 1, cx);
                    cx.stop_propagation();
                }),
            ));

        menu = menu.child(
            div()
                .flex_shrink_0()
                .my_1()
                .h(px(1.0))
                .w_full()
                .bg(palette::border()),
        );
        if proj.group_id.is_some() {
            menu = menu.child(context_menu_item(
                lang.t("Remove from Group", "移出分组"),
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
            let mv_lbl = if lang.is_zh() {
                format!("移至 {}", g.name)
            } else {
                format!("Move to {}", g.name)
            };
            menu = menu.child(context_menu_item(
                &mv_lbl,
                false,
                cx.listener(move |this, _, _w, cx| {
                    this.move_project_to_group(&pid_mv, Some(gid_mv.clone()), cx);
                    cx.stop_propagation();
                }),
            ));
        }
        menu = menu.child(context_menu_item(
            lang.t("New Folder Group…", "新建分组…"),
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

        if let Some(ssh_cmd) = ssh_cmd_opt {
            let pid_edit_ssh = proj.id.clone();
            menu = menu
                .child(
                    div()
                        .flex_shrink_0()
                        .my_1()
                        .h(px(1.0))
                        .w_full()
                        .bg(palette::border()),
                )
                .child(context_menu_item(
                    lang.t("Edit SSH Connection…", "编辑 SSH 连接…"),
                    false,
                    cx.listener(move |this, _, window, cx| {
                        this.open_edit_ssh_modal(&pid_edit_ssh, window, cx);
                        cx.stop_propagation();
                    }),
                ))
                .child(context_menu_item(
                    lang.t("Copy SSH Command", "复制 SSH 命令"),
                    false,
                    cx.listener(move |this, _, _w, cx| {
                        this.open_context_menu = None;
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(ssh_cmd.clone()));
                        let msg = this.t("SSH command copied", "已复制 SSH 命令");
                        this.set_toast(msg, false, cx);
                        cx.stop_propagation();
                    }),
                ));
        }

        menu.child(
            div()
                .flex_shrink_0()
                .my_1()
                .h(px(1.0))
                .w_full()
                .bg(palette::border()),
        )
        .child(context_menu_item(
            lang.t("Remove Project", "移除项目"),
            true,
            cx.listener(move |this, _, _w, cx| {
                this.request_remove_project(&pid_rm, cx);
                cx.stop_propagation();
            }),
        ))
    }

    fn render_session_context_menu(
        &self,
        s: &SessionInfo,
        pos: gpui::Point<gpui::Pixels>,
        vp_w: f32,
        vp_h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let sid_ren = s.id.clone();
        let title_ren = s.title.clone();
        let sid_res = s.id.clone();
        let sid_cls = s.id.clone();

        let supports_subagents = self.task_supports_subagents(&s.id, &s.agent_id);
        let sid_sa = s.id.clone();
        let menu_w = 176.0;
        let menu_h = if supports_subagents { 142.0 } else { 104.0 };
        let (left, top) = compute_clamped_menu_origin(
            f32::from(pos.x),
            f32::from(pos.y),
            menu_w,
            menu_h,
            vp_w,
            vp_h,
        );

        let mut menu = div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(menu_w))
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
            .on_mouse_down(MouseButton::Right, |_, _w, cx| cx.stop_propagation());
        if supports_subagents {
            menu = menu
                .child(context_menu_item(
                    lang.t("Subagents…", "后置 Subagents…"),
                    false,
                    cx.listener(move |this, _, _w, cx| {
                        this.open_subagents_modal(&sid_sa, cx);
                        cx.stop_propagation();
                    }),
                ))
                .child(
                    div()
                        .flex_shrink_0()
                        .my_1()
                        .h(px(1.0))
                        .w_full()
                        .bg(palette::border()),
                );
        }
        menu.child(context_menu_item(
            lang.t("Rename Task", "重命名任务"),
            false,
            cx.listener(move |this, _, window, cx| {
                this.begin_rename_session(&sid_ren, &title_ren, window, cx);
                cx.stop_propagation();
            }),
        ))
        .child(context_menu_item(
            lang.t("Restart Fresh (New Chat)", "全新重启（新对话）"),
            false,
            cx.listener(move |this, _, window, cx| {
                this.resume_session(
                    &sid_res,
                    crate::ui::workspace::ResumeMode::RestartFresh,
                    window,
                    cx,
                );
                cx.stop_propagation();
            }),
        ))
        .child(
            div()
                .flex_shrink_0()
                .my_1()
                .h(px(1.0))
                .w_full()
                .bg(palette::border()),
        )
        .child(context_menu_item(
            lang.t("Close Task", "关闭任务"),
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
    is_project: bool,
}

impl gpui::Render for DragBadgeView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // Deliberately no mouse listeners or cursor style so DragBadgeView never inserts a hitbox
        // that could block drop-target hit testing underneath the pointer.
        div()
            .w(px(228.0))
            .px_2p5()
            .py_1()
            .rounded(px(6.0))
            .bg(palette::modal_bg())
            .opacity(0.92)
            .border_1()
            .border_color(palette::accent())
            .shadow_lg()
            .flex()
            .items_center()
            .gap_1p5()
            .child(if self.is_project {
                icon(IconKind::Folder, 12.5, palette::folder_amber()).into_any_element()
            } else {
                div()
                    .w(px(6.5))
                    .h(px(6.5))
                    .rounded(px(99.0))
                    .bg(palette::accent())
                    .into_any_element()
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette::text_primary())
                    .child(self.label.clone()),
            )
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
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded(px(4.0))
        .cursor_pointer()
        .text_size(px(11.5))
        .truncate()
        .text_color(if danger {
            palette::status_danger()
        } else {
            palette::text_primary()
        })
        .hover(|s| s.bg(palette::surface_hover()))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label.to_string())
}

pub(crate) fn compute_clamped_menu_origin(
    click_x: f32,
    click_y: f32,
    menu_w: f32,
    menu_h: f32,
    vp_w: f32,
    vp_h: f32,
) -> (f32, f32) {
    const PAD: f32 = 8.0;
    let max_x = (vp_w - menu_w - PAD).max(PAD);
    let left = click_x.clamp(PAD, max_x);

    let max_y = (vp_h - menu_h - PAD).max(PAD);
    let top = if click_y + menu_h + PAD > vp_h {
        (click_y - menu_h).clamp(PAD, max_y)
    } else {
        click_y.clamp(PAD, max_y)
    };
    (left, top)
}

fn sidebar_underline_tab(
    label: &'static str,
    count: Option<usize>,
    active: bool,
    accent: gpui::Rgba,
    chrome: crate::ui::ThemeChrome,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .pb(px(4.0))
        .border_b_2()
        .border_color(if active {
            accent
        } else {
            gpui::rgba(0x00000000)
        })
        .cursor_pointer()
        .flex()
        .items_center()
        .gap_1()
        .on_mouse_down(MouseButton::Left, on_click)
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active {
                    chrome.text_primary
                } else {
                    chrome.text_muted
                })
                .child(label),
        )
        .when_some(count, |d, n| {
            d.child(
                div()
                    .px_1()
                    .rounded(px(99.0))
                    .bg(if active {
                        chrome.accent_soft
                    } else {
                        chrome.surface
                    })
                    .text_size(px(9.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if active { accent } else { chrome.text_muted })
                    .child(format!("{n}")),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::compute_clamped_menu_origin;

    #[test]
    fn context_menu_opens_downward_when_room_available() {
        let (x, y) = compute_clamped_menu_origin(120.0, 200.0, 186.0, 220.0, 1280.0, 800.0);
        assert_eq!(x, 120.0);
        assert_eq!(y, 200.0);
    }

    #[test]
    fn context_menu_flips_upward_near_bottom_edge() {
        let (x, y) = compute_clamped_menu_origin(220.0, 740.0, 186.0, 240.0, 1280.0, 800.0);
        assert_eq!(x, 220.0);
        assert_eq!(y, 500.0);
    }

    #[test]
    fn context_menu_clamps_within_narrow_or_short_viewport() {
        let (x, y) = compute_clamped_menu_origin(310.0, 280.0, 186.0, 240.0, 360.0, 300.0);
        assert_eq!(x, 166.0);
        assert_eq!(y, 40.0);
    }
}
