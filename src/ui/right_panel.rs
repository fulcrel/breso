use crate::artifacts::{
    is_local_dev_server_host, open_path_in_system, open_url_in_browser, reveal_in_finder,
    CapturedFile, CapturedLink, ChangeKind, GitFileChange, LinkCategory, SessionArtifactsSnapshot,
};
use crate::git_ops;
use crate::platform;
use crate::ui::icons::{icon, IconKind};
use crate::ui::workspace::{
    BresoWorkspace, ChangesStatusFilter, ChangesViewMode, LinksCategoryFilter, LinksViewMode,
    RightPanelTab,
};
use crate::ui::{file_type_color, palette, render_windows_caption_buttons, ThemeChrome};
use gpui::{
    div, prelude::*, px, AnyElement, ClipboardItem, Context, FontWeight, IntoElement, MouseButton,
    MouseDownEvent, Rgba, Window, WindowControlArea,
};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone)]
pub(crate) struct DomainLinkGroup {
    pub host: String,
    pub has_output: bool,
    pub max_seq: u64,
    pub links: Vec<CapturedLink>,
}

impl DomainLinkGroup {
    pub fn default_collapsed(&self) -> bool {
        !self.has_output && self.links.len() > 3
    }
}

pub(crate) fn matches_status_filter(kind: ChangeKind, filter: ChangesStatusFilter) -> bool {
    match filter {
        ChangesStatusFilter::All => true,
        ChangesStatusFilter::Modified => {
            matches!(kind, ChangeKind::Modified | ChangeKind::Renamed)
        }
        ChangesStatusFilter::Added => kind == ChangeKind::Added,
        ChangesStatusFilter::Deleted => kind == ChangeKind::Deleted,
    }
}

/// Groups file changes by their relative parent directory (`""` = repo root) for scalable Tree View.
pub(crate) fn group_changes_by_dir(changes: &[GitFileChange]) -> Vec<(String, Vec<GitFileChange>)> {
    let mut map: BTreeMap<String, Vec<GitFileChange>> = BTreeMap::new();
    for ch in changes {
        map.entry(ch.dir_part.clone()).or_default().push(ch.clone());
    }
    let mut out: Vec<(String, Vec<GitFileChange>)> = map.into_iter().collect();
    for (_, files) in &mut out {
        files.sort_by(|a, b| {
            a.filename
                .to_lowercase()
                .cmp(&b.filename.to_lowercase())
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });
    }
    out
}

/// Aggregates links by lowercase domain, pinning output-bearing domains (localhost / PR / docs)
/// at the top and sorting by latest activity so 50–200 links stay scannable in seconds.
pub(crate) fn group_links_by_domain(links: &[CapturedLink]) -> Vec<DomainLinkGroup> {
    let mut by_host: HashMap<String, DomainLinkGroup> = HashMap::new();
    for link in links {
        let key = link.host.to_ascii_lowercase();
        let entry = by_host.entry(key).or_insert_with(|| DomainLinkGroup {
            host: link.host.clone(),
            has_output: false,
            max_seq: 0,
            links: Vec::new(),
        });
        if link.category == LinkCategory::Output {
            entry.has_output = true;
        }
        if link.last_seen_seq > entry.max_seq {
            entry.max_seq = link.last_seen_seq;
        }
        entry.links.push(link.clone());
    }
    let mut groups: Vec<DomainLinkGroup> = by_host.into_values().collect();
    for g in &mut groups {
        g.links.sort_by_key(|l| std::cmp::Reverse(l.last_seen_seq));
    }
    groups.sort_by(|a, b| {
        b.has_output
            .cmp(&a.has_output)
            .then_with(|| b.max_seq.cmp(&a.max_seq))
            .then_with(|| a.host.cmp(&b.host))
    });
    groups
}

impl BresoWorkspace {
    pub(crate) fn render_right_panel(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let chrome = self.chrome();
        let active_info = self.active_session_info();
        let active_cwd = active_info
            .as_ref()
            .map(|s| s.cwd.clone())
            .or_else(|| self.config.projects.first().map(|p| p.path.clone()));
        let is_active_ssh = active_info.as_ref().is_some_and(|s| s.target.is_ssh());
        let is_local_git = self.workspace_activity.is_git_repo && !is_active_ssh;

        let artifacts: SessionArtifactsSnapshot = self
            .active_session_id
            .as_deref()
            .and_then(|id| self.sessions.get(id))
            .map(|s| s.artifacts_snapshot())
            .unwrap_or_default();

        // Tab badge count: in Git repos show total Git changes so user immediately sees shippable work;
        // in non-Git folders show session files touched.
        let changes_badge_count = if self.workspace_activity.is_git_repo {
            self.workspace_activity.git_changes.len()
        } else {
            self.workspace_activity.session_fs_files.len()
        };

        let links_total = artifacts.links.len();
        let has_output_links = artifacts
            .links
            .iter()
            .any(|l| l.category == LinkCategory::Output);
        let filter_q = self.right_filter.trim().to_lowercase();

        // 1) Fixed Header
        let mut header_actions = div()
            .flex_shrink_0()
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
                        cx.listener(|this, _, _w, cx| {
                            this.refresh_git_changes_now(cx);
                            this.dir_cache.clear();
                            this.refresh_active_files_root(cx);
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(icon(IconKind::Refresh, 12.5, palette::text_secondary())),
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
                            this.right_panel_open = false;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(icon(IconKind::Close, 12.0, palette::text_secondary())),
            );
        if !platform::IS_MACOS {
            header_actions = header_actions.child(render_windows_caption_buttons());
        }

        let header = div()
            .flex_shrink_0()
            .h(px(38.0))
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .px_2()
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
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .child(tab_btn(
                        lang.t("Changes", "变更"),
                        if changes_badge_count > 0 {
                            Some(changes_badge_count)
                        } else {
                            None
                        },
                        self.right_panel_tab == RightPanelTab::Changes,
                        palette::diff_amber(),
                        palette::diff_amber_soft(),
                        false,
                        cx.listener(|this, _, _w, cx| {
                            this.right_panel_tab = RightPanelTab::Changes;
                            this.refresh_git_changes_now(cx);
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
                    .child(tab_btn(
                        lang.t("Links", "链接"),
                        if links_total > 0 {
                            Some(links_total)
                        } else {
                            None
                        },
                        self.right_panel_tab == RightPanelTab::Links,
                        palette::link_blue(),
                        palette::link_blue_soft(),
                        has_output_links,
                        cx.listener(|this, _, _w, cx| {
                            this.right_panel_tab = RightPanelTab::Links;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
                    .child(tab_btn(
                        lang.t("Files", "文件"),
                        None,
                        self.right_panel_tab == RightPanelTab::Files,
                        palette::folder_amber(),
                        palette::diff_amber_soft(),
                        false,
                        cx.listener(|this, _, _w, cx| {
                            this.right_panel_tab = RightPanelTab::Files;
                            this.refresh_active_files_root(cx);
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )),
            )
            .child(header_actions);

        // 2) Fixed Search + Context Filter Toolbar
        let mut search_row = div().flex().items_center().gap_1().child(
            div()
                .flex_1()
                .min_w_0()
                .child(self.right_filter_input.clone()),
        );

        if !is_active_ssh {
            if let Some(cwd) = active_cwd.clone() {
                search_row = search_row.child(
                    div()
                        .w(px(24.0))
                        .h(px(24.0))
                        .rounded(px(5.0))
                        .bg(chrome.surface)
                        .border_1()
                        .border_color(chrome.border)
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(palette::surface_hover()))
                        .on_mouse_down(MouseButton::Left, move |_, _w, cx| {
                            reveal_in_finder(&cwd);
                            cx.stop_propagation();
                        })
                        .child(icon(IconKind::FolderOpen, 12.5, palette::folder_amber())),
                );
            }
        }

        let mut toolbar = div()
            .flex_shrink_0()
            .px_2()
            .py(px(5.5))
            .border_b_1()
            .border_color(chrome.border)
            .flex()
            .flex_col()
            .gap_1()
            .child(search_row);

        match self.right_panel_tab {
            RightPanelTab::Changes => {
                toolbar = toolbar.child(self.render_changes_filter_bar(chrome, cx));
            }
            RightPanelTab::Links => {
                toolbar = toolbar.child(self.render_links_filter_bar(links_total, chrome, cx));
            }
            RightPanelTab::Files => {}
        }

        // 3) Scrollable Middle Body
        let body: AnyElement = match self.right_panel_tab {
            RightPanelTab::Changes => self
                .render_changes_tab(&artifacts, &filter_q, chrome, cx)
                .into_any_element(),
            RightPanelTab::Links => self
                .render_links_tab(&artifacts, &filter_q, chrome, cx)
                .into_any_element(),
            RightPanelTab::Files => self
                .render_files_tab(active_cwd.as_deref(), &filter_q, cx)
                .into_any_element(),
        };

        // 4) Assemble 3-zone fixed panel column
        let mut panel_col = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(chrome.sidebar_bg)
            .child(header);

        // Fixed Git Repo Status Bar + optional Branch / More inline menus (Changes tab, local Git only)
        if self.right_panel_tab == RightPanelTab::Changes && is_local_git {
            panel_col =
                panel_col.child(self.render_git_status_bar(active_info.as_ref(), chrome, cx));
        }

        panel_col = panel_col.child(toolbar).child(
            div()
                .id("breso-right-panel-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px_1p5()
                .py_1p5()
                .child(body),
        );

        // Fixed Bottom Sticky Git Dock (NEVER scrolled out of view regardless of file count!)
        if self.right_panel_tab == RightPanelTab::Changes && is_local_git {
            let show_dock = !self.workspace_activity.git_changes.is_empty()
                || self.git_repo_status.ahead > 0
                || self.commit_amend
                || self.last_git_op.is_some()
                || self.pending_discard.is_some()
                || active_info
                    .as_ref()
                    .is_some_and(|s| s.worktree_branch.is_some());
            if show_dock {
                panel_col =
                    panel_col.child(self.render_sticky_git_dock(active_info.as_ref(), chrome, cx));
            }
        }

        // Left 4px drag-resize border handle
        let resize_handle = div()
            .flex_shrink_0()
            .w(px(4.0))
            .h_full()
            .cursor_col_resize()
            .bg(if self.right_panel_resizing {
                palette::accent()
            } else {
                chrome.border
            })
            .hover(|s| s.bg(palette::accent()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _w, cx| {
                    this.right_panel_resizing = true;
                    cx.notify();
                    cx.stop_propagation();
                }),
            );

        div()
            .flex_shrink_0()
            .w(px(self.right_panel_width))
            .h_full()
            .flex()
            .flex_row()
            .min_h_0()
            .child(resize_handle)
            .child(panel_col)
    }

    // ─── Fixed Top Git Status Bar + Inline Branch & More Drawers ─────────────────────────

    fn render_git_status_bar(
        &self,
        active_info: Option<&crate::models::SessionInfo>,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let st = &self.git_repo_status;
        let is_worktree = active_info.is_some_and(|s| s.worktree_branch.is_some());
        let branch_name = if !st.branch.is_empty() {
            st.branch.clone()
        } else {
            active_info
                .and_then(|s| s.git_branch.clone())
                .unwrap_or_else(|| "HEAD".to_string())
        };
        let running = self.git_op_running;

        let mut wrapper = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(chrome.border)
            .bg(chrome.topbar_bg);

        let mut row = div()
            .px_2()
            .py(px(5.0))
            .flex()
            .items_center()
            .justify_between()
            .gap_1();

        // Left: Clickable branch pill + Worktree badge + Ahead/Behind
        let mut left = div()
            .flex()
            .items_center()
            .gap_1()
            .min_w_0()
            .flex_1()
            .child(
                div()
                    .px_1p5()
                    .py(px(2.0))
                    .rounded(px(4.5))
                    .bg(if self.git_branch_menu_open {
                        palette::accent_soft()
                    } else {
                        chrome.surface
                    })
                    .border_1()
                    .border_color(if self.git_branch_menu_open {
                        palette::accent_border()
                    } else {
                        chrome.border
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .hover(|s| s.bg(palette::surface_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _w, cx| {
                            this.git_branch_menu_open = !this.git_branch_menu_open;
                            this.git_more_menu_open = false;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.0))
                            .text_color(palette::accent())
                            .child("⎇"),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette::text_primary())
                            .truncate()
                            .child(branch_name),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(8.5))
                            .text_color(palette::text_muted())
                            .child("▾"),
                    ),
            );

        if is_worktree {
            left = left.child(
                div()
                    .flex_shrink_0()
                    .px_1()
                    .py(px(1.0))
                    .rounded(px(3.5))
                    .bg(palette::ref_purple_soft())
                    .text_size(px(9.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette::ref_purple())
                    .child("wt"),
            );
        }

        if st.ahead > 0 || st.behind > 0 {
            let mut sync_txt = String::new();
            if st.ahead > 0 {
                sync_txt.push_str(&format!("↑{}", st.ahead));
            }
            if st.behind > 0 {
                if !sync_txt.is_empty() {
                    sync_txt.push(' ');
                }
                sync_txt.push_str(&format!("↓{}", st.behind));
            }
            left = left.child(
                div()
                    .flex_shrink_0()
                    .px_1()
                    .py(px(1.0))
                    .rounded(px(3.5))
                    .bg(chrome.surface)
                    .text_size(px(9.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if st.behind > 0 {
                        palette::diff_amber()
                    } else {
                        palette::status_running()
                    })
                    .child(sync_txt),
            );
        }

        // Right: Sync (Pull) button + More (`⋯`) menu button
        let right = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .px_1p5()
                    .py(px(2.0))
                    .rounded(px(4.5))
                    .bg(chrome.surface)
                    .border_1()
                    .border_color(chrome.border)
                    .cursor_pointer()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if running {
                        palette::text_muted()
                    } else {
                        palette::text_secondary()
                    })
                    .hover(|s| {
                        s.bg(palette::surface_hover())
                            .text_color(palette::text_primary())
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _w, cx| {
                            this.run_git_pull(cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(if st.behind > 0 {
                        format!("↓ {}", lang.t("Pull", "拉取"))
                    } else {
                        lang.t("Sync", "同步").to_string()
                    }),
            )
            .child(
                div()
                    .w(px(22.0))
                    .h(px(20.0))
                    .rounded(px(4.5))
                    .bg(if self.git_more_menu_open {
                        palette::accent_soft()
                    } else {
                        chrome.surface
                    })
                    .border_1()
                    .border_color(if self.git_more_menu_open {
                        palette::accent_border()
                    } else {
                        chrome.border
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(palette::text_secondary())
                    .hover(|s| s.bg(palette::surface_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _w, cx| {
                            this.git_more_menu_open = !this.git_more_menu_open;
                            this.git_branch_menu_open = false;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child("⋯"),
            );

        row = row.child(left).child(right);
        wrapper = wrapper.child(row);

        // Inline Branch Switcher Drawer (never clipped by scroll container)
        if self.git_branch_menu_open {
            let mut br_box = div()
                .mx_2()
                .mb_1p5()
                .p_1p5()
                .rounded(px(6.0))
                .bg(chrome.surface)
                .border_1()
                .border_color(chrome.border)
                .flex()
                .flex_col()
                .gap_1()
                .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.new_branch_input.clone()),
                        )
                        .child(
                            div()
                                .px_1p5()
                                .py(px(3.0))
                                .rounded(px(4.5))
                                .bg(palette::accent_soft())
                                .border_1()
                                .border_color(palette::accent_border())
                                .cursor_pointer()
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette::accent())
                                .hover(|s| s.bg(palette::surface_hover()))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _w, cx| {
                                        this.run_git_create_branch(cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(lang.t("+ New", "+ 新建")),
                        ),
                );

            let mut list = div()
                .id("git-branch-switcher-list")
                .max_h(px(150.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(1.0));
            for br in &st.branches {
                let is_cur = *br == st.branch;
                let br_target = br.clone();
                list = list.child(
                    div()
                        .h(px(23.0))
                        .px_1p5()
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .bg(if is_cur {
                            palette::accent_soft()
                        } else {
                            gpui::rgba(0x00000000)
                        })
                        .hover(|s| s.bg(palette::surface_hover()))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _w, cx| {
                                if !is_cur {
                                    this.run_git_switch_branch(&br_target, cx);
                                } else {
                                    this.git_branch_menu_open = false;
                                    cx.notify();
                                }
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(if is_cur {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_cur {
                                    palette::accent()
                                } else {
                                    palette::text_primary()
                                })
                                .truncate()
                                .child(br.clone()),
                        )
                        .when(is_cur, |d| {
                            d.child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(palette::accent())
                                    .child("✓"),
                            )
                        }),
                );
            }
            br_box = br_box.child(list);
            wrapper = wrapper.child(br_box);
        }

        // Inline More Git Actions Drawer (`⋯`)
        if self.git_more_menu_open {
            let sel_items: Vec<(String, ChangeKind)> = self
                .workspace_activity
                .git_changes
                .iter()
                .filter(|c| self.selected_commit_paths.contains(&c.rel_path))
                .map(|c| (c.rel_path.clone(), c.kind))
                .collect();
            let sel_n = sel_items.len();
            let has_changes = !self.workspace_activity.git_changes.is_empty();
            let stash_n = st.stash_count;

            let mut menu = div()
                .mx_2()
                .mb_1p5()
                .p_1()
                .rounded(px(6.0))
                .bg(chrome.surface)
                .border_1()
                .border_color(chrome.border)
                .flex()
                .flex_col()
                .gap(px(1.5))
                .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation());

            if has_changes {
                menu = menu.child(more_menu_item(
                    lang.t("Stash Changes (git stash -u)", "暂存当前更改 (Stash)"),
                    palette::text_primary(),
                    cx.listener(|this, _, _w, cx| {
                        this.run_git_stash_push(cx);
                        cx.stop_propagation();
                    }),
                ));
            }
            if stash_n > 0 {
                let pop_lbl = if lang.is_zh() {
                    format!("恢复暂存 (Stash Pop · {stash_n})")
                } else {
                    format!("Pop Latest Stash ({stash_n})")
                };
                menu = menu.child(more_menu_item_owned(
                    pop_lbl,
                    palette::text_primary(),
                    cx.listener(|this, _, _w, cx| {
                        this.run_git_stash_pop(cx);
                        cx.stop_propagation();
                    }),
                ));
            }
            if sel_n > 0 {
                let disc_lbl = if lang.is_zh() {
                    format!("撤回已勾选的 {sel_n} 个文件 (Discard)…")
                } else {
                    format!("Discard {sel_n} Selected File(s)…")
                };
                let confirm_label = if lang.is_zh() {
                    format!("已勾选的 {sel_n} 个文件")
                } else {
                    format!("{sel_n} selected file(s)")
                };
                menu = menu.child(more_menu_item_owned(
                    disc_lbl,
                    palette::status_danger(),
                    cx.listener(move |this, _, _w, cx| {
                        this.request_git_discard(confirm_label.clone(), sel_items.clone(), cx);
                        cx.stop_propagation();
                    }),
                ));
            }
            if is_worktree {
                menu = menu.child(div().my_0p5().h(px(1.0)).w_full().bg(chrome.border));
                menu = menu.child(more_menu_item(
                    lang.t("Merge Worktree into Main Repo", "将 Worktree 合并回主分支"),
                    palette::accent(),
                    cx.listener(|this, _, _w, cx| {
                        this.run_git_merge_worktree(cx);
                        cx.stop_propagation();
                    }),
                ));
            }

            menu = menu
                .child(div().my_0p5().h(px(1.0)).w_full().bg(chrome.border))
                .child(more_menu_item(
                    lang.t("Open in Companion Shell (⌘⇧\\)", "在伴随终端中打开 (⌘⇧\\)"),
                    palette::text_secondary(),
                    cx.listener(|this, _, window, cx| {
                        this.git_more_menu_open = false;
                        this.open_companion_shell_with_command(None, window, cx);
                        cx.stop_propagation();
                    }),
                ))
                .child(more_menu_item(
                    lang.t(
                        "Launch lazygit in Companion Shell",
                        "在伴随终端启动 lazygit",
                    ),
                    palette::text_secondary(),
                    cx.listener(|this, _, window, cx| {
                        this.git_more_menu_open = false;
                        this.open_companion_shell_with_command(
                            Some("lazygit".to_string()),
                            window,
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                ));

            wrapper = wrapper.child(menu);
        }

        wrapper
    }

    // ─── Filter & View Control Bars ──────────────────────────────────────────────────────

    fn render_changes_filter_bar(
        &self,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let cur = self.changes_status_filter;
        let is_tree = self.changes_view_mode == ChangesViewMode::Tree;

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.5))
                    .child(mini_filter_pill(
                        lang.t("All", "全部"),
                        cur == ChangesStatusFilter::All,
                        palette::accent(),
                        palette::accent_soft(),
                        cx.listener(|this, _, _w, cx| {
                            this.changes_status_filter = ChangesStatusFilter::All;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
                    .child(mini_filter_pill(
                        "M",
                        cur == ChangesStatusFilter::Modified,
                        palette::diff_amber(),
                        palette::diff_amber_soft(),
                        cx.listener(|this, _, _w, cx| {
                            this.changes_status_filter = ChangesStatusFilter::Modified;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
                    .child(mini_filter_pill(
                        "A",
                        cur == ChangesStatusFilter::Added,
                        palette::status_running(),
                        gpui::rgba(0x22c55e24),
                        cx.listener(|this, _, _w, cx| {
                            this.changes_status_filter = ChangesStatusFilter::Added;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
                    .child(mini_filter_pill(
                        "D",
                        cur == ChangesStatusFilter::Deleted,
                        palette::status_danger(),
                        gpui::rgba(0xef444424),
                        cx.listener(|this, _, _w, cx| {
                            this.changes_status_filter = ChangesStatusFilter::Deleted;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )),
            )
            .child(
                div()
                    .px_1p5()
                    .py(px(1.5))
                    .rounded(px(4.0))
                    .bg(chrome.surface)
                    .border_1()
                    .border_color(chrome.border)
                    .cursor_pointer()
                    .text_size(px(9.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette::text_secondary())
                    .hover(|s| {
                        s.bg(palette::surface_hover())
                            .text_color(palette::text_primary())
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _w, cx| {
                            this.changes_view_mode = match this.changes_view_mode {
                                ChangesViewMode::Tree => ChangesViewMode::Flat,
                                ChangesViewMode::Flat => ChangesViewMode::Tree,
                            };
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(if is_tree {
                        lang.t("⊞ Tree", "⊞ 树形")
                    } else {
                        lang.t("≡ Flat", "≡ 平铺")
                    }),
            )
    }

    fn render_links_filter_bar(
        &self,
        links_total: usize,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let cat = self.links_category_filter;
        let by_domain = self.links_view_mode == LinksViewMode::ByDomain;

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.5))
                    .child(mini_filter_pill(
                        lang.t("All", "全部"),
                        cat == LinksCategoryFilter::All,
                        palette::accent(),
                        palette::accent_soft(),
                        cx.listener(|this, _, _w, cx| {
                            this.links_category_filter = LinksCategoryFilter::All;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
                    .child(mini_filter_pill(
                        lang.t("Output", "产出"),
                        cat == LinksCategoryFilter::Output,
                        palette::link_blue(),
                        palette::link_blue_soft(),
                        cx.listener(|this, _, _w, cx| {
                            this.links_category_filter = LinksCategoryFilter::Output;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
                    .child(mini_filter_pill(
                        lang.t("Ref", "引用"),
                        cat == LinksCategoryFilter::Reference,
                        palette::ref_purple(),
                        palette::ref_purple_soft(),
                        cx.listener(|this, _, _w, cx| {
                            this.links_category_filter = LinksCategoryFilter::Reference;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .px_1p5()
                            .py(px(1.5))
                            .rounded(px(4.0))
                            .bg(chrome.surface)
                            .border_1()
                            .border_color(chrome.border)
                            .cursor_pointer()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette::text_secondary())
                            .hover(|s| {
                                s.bg(palette::surface_hover())
                                    .text_color(palette::text_primary())
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _w, cx| {
                                    this.links_view_mode = match this.links_view_mode {
                                        LinksViewMode::ByDomain => LinksViewMode::Timeline,
                                        LinksViewMode::Timeline => LinksViewMode::ByDomain,
                                    };
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child(if by_domain {
                                lang.t("⊞ Domain", "⊞ 域名")
                            } else {
                                lang.t("⇅ Recent", "⇅ 时间")
                            }),
                    )
                    .when(links_total > 0, |d| {
                        d.child(
                            div()
                                .px_1()
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .text_size(px(9.5))
                                .text_color(palette::text_muted())
                                .hover(|s| {
                                    s.bg(palette::surface_hover())
                                        .text_color(palette::status_danger())
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _w, cx| {
                                        this.clear_active_session_links(cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(lang.t("Clear", "清空")),
                        )
                    }),
            )
    }

    // ─── Tab 1: Changes (Tree / Flat + Bulk Select + Separate REF Section) ───────────────

    fn render_changes_tab(
        &self,
        artifacts: &SessionArtifactsSnapshot,
        filter_q: &str,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let mut col = div().flex().flex_col().gap_1p5();
        let is_git = self.workspace_activity.is_git_repo;
        let is_ssh = self
            .active_session_info()
            .is_some_and(|s| s.target.is_ssh());
        let is_local_git = is_git && !is_ssh;
        let status_filter = self.changes_status_filter;
        let is_tree = self.changes_view_mode == ChangesViewMode::Tree;

        let git_lookup: HashMap<&str, (&str, ChangeKind)> = self
            .workspace_activity
            .git_changes
            .iter()
            .map(|c| (c.abs_path.as_str(), (c.rel_path.as_str(), c.kind)))
            .collect();

        let session_fs: Vec<GitFileChange> = self
            .workspace_activity
            .session_fs_files
            .iter()
            .filter(|c| {
                matches_status_filter(c.kind, status_filter)
                    && (filter_q.is_empty()
                        || c.rel_path.to_lowercase().contains(filter_q)
                        || c.status.to_lowercase().contains(filter_q))
            })
            .cloned()
            .collect();

        let session_abs: HashSet<String> = self
            .workspace_activity
            .session_fs_files
            .iter()
            .map(|c| c.abs_path.clone())
            .collect();

        let other_files: Vec<GitFileChange> = if is_git {
            self.workspace_activity
                .git_changes
                .iter()
                .filter(|c| {
                    !session_abs.contains(&c.abs_path)
                        && matches_status_filter(c.kind, status_filter)
                        && (filter_q.is_empty()
                            || c.rel_path.to_lowercase().contains(filter_q)
                            || c.status.to_lowercase().contains(filter_q))
                })
                .cloned()
                .collect()
        } else {
            self.workspace_activity
                .recent_folder_files
                .iter()
                .filter(|c| {
                    !session_abs.contains(&c.abs_path)
                        && (filter_q.is_empty() || c.rel_path.to_lowercase().contains(filter_q))
                })
                .cloned()
                .collect()
        };

        let ref_files: Vec<CapturedFile> = artifacts
            .mentioned_files
            .iter()
            .filter(|f| {
                !session_abs.contains(&f.path)
                    && !git_lookup.contains_key(f.path.as_str())
                    && (filter_q.is_empty() || f.display.to_lowercase().contains(filter_q))
            })
            .cloned()
            .collect();

        // 1) This Session (expanded by default)
        let sess_selectable: Vec<String> = if is_local_git {
            session_fs
                .iter()
                .filter(|c| git_lookup.contains_key(c.abs_path.as_str()))
                .map(|c| c.rel_path.clone())
                .collect()
        } else {
            Vec::new()
        };
        let sess_collapsed = self.collapsed_right_sections.contains("session_changes");
        col = col.child(self.collapsible_section_header_with_bulk(
            "session_changes",
            lang.t("This Session", "本次会话"),
            if is_git {
                IconKind::GitDiff
            } else {
                IconKind::FileDoc
            },
            session_fs.len(),
            palette::diff_amber(),
            palette::diff_amber_soft(),
            sess_collapsed,
            sess_selectable,
            cx,
        ));

        if !sess_collapsed {
            if session_fs.is_empty() {
                let msg = if is_ssh {
                    self.remote_activity_notice.as_deref().unwrap_or(lang.t(
                        "Remote SSH · Clean working tree, or connect terminal & click ↻.",
                        "远程 SSH · 工作区暂无变更，或连接终端后点击 ↻ 刷新。",
                    ))
                } else if is_git {
                    if !other_files.is_empty() {
                        lang.t(
                            "No edits in this session yet (see Other Git Changes below).",
                            "本次会话尚无新修改（下方有其他未提交变更）。",
                        )
                    } else {
                        lang.t(
                            "Working tree is clean. Edits in this session appear here.",
                            "工作区干净。本次会话中的代码修改将显示在这里。",
                        )
                    }
                } else {
                    lang.t(
                        "Not a Git repo · Files modified in this session appear here.",
                        "非 Git 仓库 · 本次会话中修改的文件将显示在这里。",
                    )
                };
                col = col.child(empty_hint_owned(msg.to_string()));
            } else {
                col = col.child(self.render_change_file_collection(
                    "sess",
                    &session_fs,
                    is_tree,
                    is_git,
                    &git_lookup,
                    cx,
                ));
            }
        }

        // 2) Other Git Changes (or Recent in Folder for non-Git)
        if !other_files.is_empty() {
            let other_selectable: Vec<String> = if is_local_git {
                other_files.iter().map(|c| c.rel_path.clone()).collect()
            } else {
                Vec::new()
            };
            // Auto-expand Other Git Changes when This Session is empty so user never wonders where their edits are
            let other_collapsed =
                self.collapsed_right_sections.contains("other_changes") && !session_fs.is_empty();
            col = col.child(div().mt_0p5().h(px(1.0)).w_full().bg(chrome.border));
            col = col.child(self.collapsible_section_header_with_bulk(
                "other_changes",
                if is_git {
                    lang.t("Other Git Changes", "其他 Git 变更")
                } else {
                    lang.t("Recent in Folder", "目录近期文件")
                },
                if is_git {
                    IconKind::GitDiff
                } else {
                    IconKind::Folder
                },
                other_files.len(),
                palette::text_muted(),
                palette::surface(),
                other_collapsed,
                other_selectable,
                cx,
            ));

            if !other_collapsed {
                col = col.child(self.render_change_file_collection(
                    "other",
                    &other_files,
                    is_tree,
                    is_git,
                    &git_lookup,
                    cx,
                ));
            }
        }

        // 3) Mentioned Only (REF) — strictly separated & collapsed by default so reading 40 files never floods Git changes
        if !ref_files.is_empty() {
            let ref_collapsed = self.collapsed_right_sections.contains("ref_files");
            col = col.child(div().mt_0p5().h(px(1.0)).w_full().bg(chrome.border));
            col = col.child(self.collapsible_section_header(
                "ref_files",
                lang.t("Mentioned Only (REF)", "仅提及未修改 (REF)"),
                IconKind::FileDoc,
                ref_files.len(),
                palette::ref_purple(),
                palette::ref_purple_soft(),
                ref_collapsed,
                cx,
            ));
            if !ref_collapsed {
                let mut list = div().flex().flex_col().gap(px(1.0));
                for f in &ref_files {
                    list = list.child(self.render_compact_ref_file_row(f, None, cx));
                }
                col = col.child(list);
            }
        }

        col
    }

    fn render_change_file_collection(
        &self,
        scope: &str,
        files: &[GitFileChange],
        is_tree: bool,
        is_git: bool,
        git_lookup: &HashMap<&str, (&str, ChangeKind)>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_ssh = self
            .active_session_info()
            .is_some_and(|s| s.target.is_ssh());
        let mut list = div().flex().flex_col().gap(px(1.0));

        if !is_tree {
            for ch in files {
                let is_git_file = is_git && git_lookup.contains_key(ch.abs_path.as_str());
                list = list.child(self.render_compact_file_row(ch, is_git_file, false, cx));
            }
            return list;
        }

        let groups = group_changes_by_dir(files);
        for (dir_part, dir_files) in groups {
            if dir_part.is_empty() {
                for ch in &dir_files {
                    let is_git_file = is_git && git_lookup.contains_key(ch.abs_path.as_str());
                    list = list.child(self.render_compact_file_row(ch, is_git_file, false, cx));
                }
                continue;
            }

            let dir_key = format!("{scope}:{dir_part}");
            let collapsed = self.collapsed_change_dirs.contains(&dir_key);
            let dir_git_paths: Vec<String> = if is_git && !is_ssh {
                dir_files
                    .iter()
                    .filter(|c| git_lookup.contains_key(c.abs_path.as_str()))
                    .map(|c| c.rel_path.clone())
                    .collect()
            } else {
                Vec::new()
            };
            let checked_in_dir = dir_git_paths
                .iter()
                .filter(|p| self.selected_commit_paths.contains(p.as_str()))
                .count();
            let all_checked = !dir_git_paths.is_empty() && checked_in_dir == dir_git_paths.len();
            let some_checked = checked_in_dir > 0 && checked_in_dir < dir_git_paths.len();
            let dir_key_toggle = dir_key.clone();
            let paths_toggle = dir_git_paths.clone();

            let dir_row = div()
                .h(px(23.0))
                .px_1p5()
                .rounded(px(4.5))
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .cursor_pointer()
                .hover(|s| s.bg(palette::surface_hover()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _w, cx| {
                        if !this.collapsed_change_dirs.remove(&dir_key_toggle) {
                            this.collapsed_change_dirs.insert(dir_key_toggle.clone());
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .min_w_0()
                        .flex_1()
                        .when(!dir_git_paths.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(12.5))
                                    .h(px(12.5))
                                    .rounded(px(3.0))
                                    .border_1()
                                    .border_color(if all_checked || some_checked {
                                        palette::accent()
                                    } else {
                                        palette::border_strong()
                                    })
                                    .bg(if all_checked || some_checked {
                                        palette::accent_soft()
                                    } else {
                                        gpui::rgba(0x00000000)
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(8.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette::accent())
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _w, cx| {
                                            this.set_commit_paths_selected(
                                                &paths_toggle,
                                                !all_checked,
                                                cx,
                                            );
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(if all_checked {
                                        "✓"
                                    } else if some_checked {
                                        "−"
                                    } else {
                                        ""
                                    }),
                            )
                        })
                        .child(
                            div()
                                .w(px(8.0))
                                .text_size(px(9.0))
                                .text_color(palette::text_muted())
                                .child(if collapsed { "▸" } else { "▾" }),
                        )
                        .child(icon(
                            if collapsed {
                                IconKind::Folder
                            } else {
                                IconKind::FolderOpen
                            },
                            11.5,
                            palette::folder_amber(),
                        ))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette::text_secondary())
                                .truncate()
                                .child(format!("{dir_part}/")),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(9.5))
                        .text_color(palette::text_muted())
                        .child(format!("{}", dir_files.len())),
                );

            list = list.child(dir_row);

            if !collapsed {
                for ch in &dir_files {
                    let is_git_file = is_git && git_lookup.contains_key(ch.abs_path.as_str());
                    list = list.child(self.render_compact_file_row(ch, is_git_file, true, cx));
                }
            }
        }

        list
    }

    // ─── Fixed Bottom Sticky Git Dock (NEVER scrolled away!) ─────────────────────────────

    fn render_sticky_git_dock(
        &self,
        active_info: Option<&crate::models::SessionInfo>,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let sel_count = self.selected_commit_paths.len();
        let total_git = self.workspace_activity.git_changes.len();
        let ahead = self.git_repo_status.ahead;
        let is_worktree = active_info.is_some_and(|s| s.worktree_branch.is_some());
        let draft_msg = self.commit_msg_input.read(cx).text().to_string();
        let amend = self.commit_amend;
        let cmd_preview = git_ops::preview_commit_command(sel_count, &draft_msg, amend);
        let running = self.git_op_running;

        let mut dock = div()
            .flex_shrink_0()
            .px_2()
            .py(px(7.0))
            .bg(chrome.topbar_bg)
            .border_t_1()
            .border_color(chrome.border)
            .flex()
            .flex_col()
            .gap_1p5();

        // Inline Discard Confirmation Bar (safety guard for destructive discard)
        if let Some(ref pending) = self.pending_discard {
            let prompt = if lang.is_zh() {
                format!("确认永久丢弃 {} 的本地修改？", pending.label)
            } else {
                format!("Permanently discard changes in {}?", pending.label)
            };
            dock = dock.child(
                div()
                    .p_1p5()
                    .rounded(px(5.5))
                    .bg(gpui::rgba(0xef444418))
                    .border_1()
                    .border_color(palette::status_danger())
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette::status_danger())
                            .child(prompt),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.5))
                                    .rounded(px(4.0))
                                    .bg(palette::status_danger())
                                    .cursor_pointer()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::app_bg())
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _w, cx| {
                                            this.confirm_git_discard(cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(lang.t("Discard", "确认丢弃")),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.5))
                                    .rounded(px(4.0))
                                    .bg(chrome.surface)
                                    .border_1()
                                    .border_color(chrome.border)
                                    .cursor_pointer()
                                    .text_size(px(10.0))
                                    .text_color(palette::text_secondary())
                                    .hover(|s| s.bg(palette::surface_hover()))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _w, cx| {
                                            this.pending_discard = None;
                                            cx.notify();
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(lang.t("Cancel", "取消")),
                            ),
                    ),
            );
        }

        if total_git > 0 || amend {
            let can_commit = !running && (sel_count > 0 || amend);
            let commit_lbl = if running {
                lang.t("Running…", "执行中…").to_string()
            } else if amend {
                if lang.is_zh() {
                    format!("修改提交 ({sel_count})")
                } else {
                    format!("Amend ({sel_count})")
                }
            } else if lang.is_zh() {
                format!("提交 ({sel_count})")
            } else {
                format!("Commit ({sel_count})")
            };
            let push_lbl = if ahead > 0 {
                format!("{} ↑{ahead}", lang.t("Push", "推送"))
            } else {
                lang.t("Push", "推送").to_string()
            };

            dock = dock
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.commit_msg_input.clone()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px_1p5()
                                .py(px(3.0))
                                .rounded(px(4.5))
                                .bg(if amend {
                                    palette::accent_soft()
                                } else {
                                    chrome.surface
                                })
                                .border_1()
                                .border_color(if amend {
                                    palette::accent_border()
                                } else {
                                    chrome.border
                                })
                                .cursor_pointer()
                                .text_size(px(9.5))
                                .font_weight(if amend {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if amend {
                                    palette::accent()
                                } else {
                                    palette::text_muted()
                                })
                                .hover(|s| s.bg(palette::surface_hover()))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _w, cx| {
                                        this.commit_amend = !this.commit_amend;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }),
                                )
                                .child("Amend"),
                        ),
                )
                .child(
                    div()
                        .font_family(self.font_family.clone())
                        .text_size(px(9.5))
                        .text_color(palette::text_muted())
                        .truncate()
                        .child(format!("$ {cmd_preview}")),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .py_1()
                                .px_2()
                                .rounded(px(5.0))
                                .bg(if can_commit {
                                    palette::accent()
                                } else {
                                    palette::surface_hover()
                                })
                                .cursor_pointer()
                                .flex()
                                .justify_center()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if can_commit {
                                    palette::app_bg()
                                } else {
                                    palette::text_muted()
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _w, cx| {
                                        this.run_git_commit(cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(commit_lbl),
                        )
                        .child(
                            div()
                                .px_2()
                                .py_1()
                                .rounded(px(5.0))
                                .bg(chrome.surface)
                                .border_1()
                                .border_color(if ahead > 0 {
                                    palette::accent_border()
                                } else {
                                    chrome.border
                                })
                                .cursor_pointer()
                                .text_size(px(10.5))
                                .font_weight(if ahead > 0 {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if ahead > 0 {
                                    palette::accent()
                                } else {
                                    palette::text_secondary()
                                })
                                .hover(|s| {
                                    s.bg(palette::surface_hover())
                                        .text_color(palette::text_primary())
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _w, cx| {
                                        this.run_git_push(cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(push_lbl),
                        )
                        .child(
                            div()
                                .px_2()
                                .py_1()
                                .rounded(px(5.0))
                                .bg(chrome.surface)
                                .border_1()
                                .border_color(chrome.border)
                                .cursor_pointer()
                                .text_size(px(10.5))
                                .text_color(palette::text_secondary())
                                .hover(|s| {
                                    s.bg(palette::surface_hover())
                                        .text_color(palette::text_primary())
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _w, cx| {
                                        this.run_gh_pr(cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child("PR"),
                        ),
                );
        } else {
            // Working tree is clean — compact 1-row Ship bar (Push / PR / Merge Worktree)
            let push_lbl = if ahead > 0 {
                format!("{} ↑{ahead}", lang.t("Push", "推送"))
            } else {
                lang.t("Push", "推送").to_string()
            };
            let mut ship_row = div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .flex_1()
                        .px_2()
                        .py_1()
                        .rounded(px(5.0))
                        .bg(if ahead > 0 {
                            palette::accent()
                        } else {
                            chrome.surface
                        })
                        .border_1()
                        .border_color(if ahead > 0 {
                            palette::accent()
                        } else {
                            chrome.border
                        })
                        .cursor_pointer()
                        .flex()
                        .justify_center()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if ahead > 0 {
                            palette::app_bg()
                        } else {
                            palette::text_secondary()
                        })
                        .hover(|s| s.opacity(0.9))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _w, cx| {
                                this.run_git_push(cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(push_lbl),
                )
                .child(
                    div()
                        .flex_1()
                        .px_2()
                        .py_1()
                        .rounded(px(5.0))
                        .bg(chrome.surface)
                        .border_1()
                        .border_color(chrome.border)
                        .cursor_pointer()
                        .flex()
                        .justify_center()
                        .text_size(px(10.5))
                        .text_color(palette::text_secondary())
                        .hover(|s| {
                            s.bg(palette::surface_hover())
                                .text_color(palette::text_primary())
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _w, cx| {
                                this.run_gh_pr(cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(lang.t("Create PR", "创建 PR")),
                );
            if is_worktree {
                ship_row = ship_row.child(
                    div()
                        .px_2()
                        .py_1()
                        .rounded(px(5.0))
                        .bg(palette::ref_purple_soft())
                        .border_1()
                        .border_color(chrome.border)
                        .cursor_pointer()
                        .flex()
                        .justify_center()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette::ref_purple())
                        .hover(|s| s.bg(palette::surface_hover()))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _w, cx| {
                                this.run_git_merge_worktree(cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(lang.t("Merge", "合并")),
                );
            }
            dock = dock.child(ship_row);
        }

        // 3-State Inline Transparent Result Strip (never auto-opens Companion Shell;
        // on failure offers 1-click Fix in Agent OR Continue in Companion Shell)
        if let Some(ref op) = self.last_git_op {
            let status_color = if op.success {
                palette::status_running()
            } else {
                palette::status_danger()
            };
            let summary = if op.success {
                if let Some(ref sha) = op.commit_sha {
                    if lang.is_zh() {
                        format!("✓ 已提交 {sha}")
                    } else {
                        format!("✓ Committed {sha}")
                    }
                } else if op.pr_url.is_some() {
                    lang.t("✓ Pull Request created", "✓ 已创建 Pull Request")
                        .to_string()
                } else {
                    lang.t("✓ Command succeeded", "✓ 执行成功").to_string()
                }
            } else if lang.is_zh() {
                format!("✕ 执行失败 (exit {})", op.exit_code)
            } else {
                format!("✕ Failed (exit {})", op.exit_code)
            };

            let log_text = op.combined_log();
            let err_copy = format!("$ {}\n{}", op.command_display, log_text);
            let pr_url_opt = op.pr_url.clone();

            let mut right_btns = div().flex_shrink_0().flex().items_center().gap_1();
            if let Some(url) = pr_url_opt {
                right_btns = right_btns.child(
                    div()
                        .px_1p5()
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(palette::link_blue_soft())
                        .cursor_pointer()
                        .text_size(px(9.5))
                        .text_color(palette::link_blue())
                        .on_mouse_down(MouseButton::Left, move |_, _w, cx| {
                            open_url_in_browser(&url);
                            cx.stop_propagation();
                        })
                        .child(lang.t("Open PR ↗", "打开 PR ↗")),
                );
            }
            right_btns = right_btns.child(
                div()
                    .px_1()
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .text_size(px(9.5))
                    .text_color(palette::text_muted())
                    .hover(|s| s.bg(palette::surface_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _w, cx| {
                            this.git_log_expanded = !this.git_log_expanded;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(if self.git_log_expanded {
                        lang.t("Hide", "收起")
                    } else {
                        lang.t("Output", "输出")
                    }),
            );

            dock = dock.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(status_color)
                            .truncate()
                            .child(summary),
                    )
                    .child(right_btns),
            );

            if self.git_log_expanded {
                let mut log_panel = div()
                    .p_1p5()
                    .rounded(px(5.0))
                    .bg(palette::app_bg())
                    .border_1()
                    .border_color(if op.success {
                        chrome.border
                    } else {
                        palette::status_danger()
                    })
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .font_family(self.font_family.clone())
                            .text_size(px(9.5))
                            .text_color(palette::text_muted())
                            .child(format!("$ {}", op.command_display)),
                    );

                if !log_text.is_empty() {
                    log_panel = log_panel.child(
                        div()
                            .id("right-git-log-scroll")
                            .max_h(px(110.0))
                            .overflow_y_scroll()
                            .font_family(self.font_family.clone())
                            .text_size(px(10.0))
                            .text_color(if op.success {
                                palette::text_secondary()
                            } else {
                                palette::status_danger()
                            })
                            .child(log_text),
                    );
                }

                if !op.success {
                    log_panel = log_panel.child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_1()
                            .pt_0p5()
                            .child(
                                div()
                                    .px_1p5()
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(palette::accent_soft())
                                    .border_1()
                                    .border_color(palette::accent_border())
                                    .cursor_pointer()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette::accent())
                                    .hover(|s| s.bg(palette::surface_hover()))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.send_git_error_to_active_agent(window, cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(lang.t("Fix in Agent →", "发给 Agent 修复 →")),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(chrome.surface)
                                    .border_1()
                                    .border_color(chrome.border)
                                    .cursor_pointer()
                                    .text_size(px(9.5))
                                    .text_color(palette::text_primary())
                                    .hover(|s| s.bg(palette::surface_hover()))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.open_companion_shell_with_command(
                                                None, window, cx,
                                            );
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(lang.t("In Shell ⌘⇧\\", "在副终端处理")),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(chrome.surface)
                                    .border_1()
                                    .border_color(chrome.border)
                                    .cursor_pointer()
                                    .text_size(px(9.5))
                                    .text_color(palette::text_muted())
                                    .hover(|s| s.bg(palette::surface_hover()))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _w, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                err_copy.clone(),
                                            ));
                                            let msg =
                                                this.t("Error copied", "已复制报错").to_string();
                                            this.set_toast(msg, false, cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(lang.t("Copy", "复制")),
                            ),
                    );
                }
                dock = dock.child(log_panel);
            }
        }

        dock
    }

    // ─── Tab 2: Links (Pinned + Domain-Grouped Folding + 2-Line Cards) ───────────────────

    fn render_links_tab(
        &self,
        artifacts: &SessionArtifactsSnapshot,
        filter_q: &str,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let cat_filter = self.links_category_filter;
        let links: Vec<CapturedLink> = artifacts
            .links
            .iter()
            .filter(|l| {
                let cat_ok = match cat_filter {
                    LinksCategoryFilter::All => true,
                    LinksCategoryFilter::Output => l.category == LinkCategory::Output,
                    LinksCategoryFilter::Reference => l.category == LinkCategory::Reference,
                };
                cat_ok
                    && (filter_q.is_empty()
                        || l.host.to_lowercase().contains(filter_q)
                        || l.url.to_lowercase().contains(filter_q))
            })
            .cloned()
            .collect();

        let mut col = div().flex().flex_col().gap_1p5();

        if links.is_empty() {
            return col.child(empty_hint(lang.t(
                "No matching URLs captured in this session yet.",
                "本次会话暂未捕获到匹配的链接。",
            )));
        }

        // 1) Pinned Links (always at top)
        let pinned: Vec<&CapturedLink> = links
            .iter()
            .filter(|l| self.pinned_links.contains(&l.url))
            .collect();
        if !pinned.is_empty() {
            col = col.child(
                div()
                    .px_1p5()
                    .py(px(2.5))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::diff_amber())
                            .child(lang.t("★ Pinned", "★ 已置顶")),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(palette::text_muted())
                            .child(format!("{}", pinned.len())),
                    ),
            );
            let mut pin_list = div().flex().flex_col().gap(px(2.0));
            for link in &pinned {
                pin_list = pin_list.child(self.render_link_card(link, true, chrome, cx));
            }
            col = col.child(pin_list);
            col = col.child(div().my_0p5().h(px(1.0)).w_full().bg(chrome.border));
        }

        let unpinned: Vec<CapturedLink> = links
            .into_iter()
            .filter(|l| !self.pinned_links.contains(&l.url))
            .collect();
        if unpinned.is_empty() {
            return col;
        }

        // 2) Live Local Dev Servers (`localhost:*`, `127.0.0.1:*`, `0.0.0.0:*`, `*.local`) pinned prominently at top
        let (dev_servers, remaining): (Vec<CapturedLink>, Vec<CapturedLink>) = unpinned
            .into_iter()
            .partition(|l| is_local_dev_server_host(&l.host));
        if !dev_servers.is_empty() {
            col = col.child(
                div()
                    .px_1p5()
                    .py(px(2.5))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(palette::status_running()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette::status_running())
                                    .child(lang.t("Dev Server", "本地开发服务")),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(palette::text_muted())
                            .child(format!("{}", dev_servers.len())),
                    ),
            );
            let mut dev_list = div().flex().flex_col().gap(px(2.0));
            for link in &dev_servers {
                dev_list = dev_list.child(self.render_link_card(link, false, chrome, cx));
            }
            col = col.child(dev_list);
            if !remaining.is_empty() {
                col = col.child(div().my_0p5().h(px(1.0)).w_full().bg(chrome.border));
            }
        }
        if remaining.is_empty() {
            return col;
        }

        match self.links_view_mode {
            LinksViewMode::ByDomain => {
                let groups = group_links_by_domain(&remaining);
                for g in groups {
                    let host_key = g.host.to_ascii_lowercase();
                    // Determine collapse state: explicit user override beats smart default
                    let is_collapsed = if self.expanded_link_domains.contains(&host_key) {
                        false
                    } else if self.collapsed_link_domains.contains(&host_key) {
                        true
                    } else if !filter_q.is_empty() {
                        false
                    } else {
                        g.default_collapsed()
                    };

                    let host_toggle = host_key.clone();
                    let was_collapsed = is_collapsed;
                    let accent_fg = if g.has_output {
                        palette::link_blue()
                    } else {
                        palette::text_secondary()
                    };
                    let accent_bg = if g.has_output {
                        palette::link_blue_soft()
                    } else {
                        palette::surface()
                    };

                    let header = div()
                        .h(px(24.0))
                        .px_1p5()
                        .rounded(px(4.5))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .cursor_pointer()
                        .hover(|s| s.bg(palette::surface_hover()))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _w, cx| {
                                if was_collapsed {
                                    this.collapsed_link_domains.remove(&host_toggle);
                                    this.expanded_link_domains.insert(host_toggle.clone());
                                } else {
                                    this.expanded_link_domains.remove(&host_toggle);
                                    this.collapsed_link_domains.insert(host_toggle.clone());
                                }
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .w(px(8.0))
                                        .text_size(px(9.0))
                                        .text_color(palette::text_muted())
                                        .child(if is_collapsed { "▸" } else { "▾" }),
                                )
                                .child(icon(
                                    if g.has_output {
                                        IconKind::Link
                                    } else {
                                        IconKind::ExternalLink
                                    },
                                    11.0,
                                    accent_fg,
                                ))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(accent_fg)
                                        .truncate()
                                        .child(g.host.clone()),
                                ),
                        )
                        .child(
                            div()
                                .px_1p5()
                                .py(px(0.5))
                                .rounded(px(99.0))
                                .bg(accent_bg)
                                .text_size(px(9.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(accent_fg)
                                .child(format!("{}", g.links.len())),
                        );

                    col = col.child(header);
                    if !is_collapsed {
                        let mut list = div().pl_2().flex().flex_col().gap(px(2.0));
                        for link in &g.links {
                            list = list.child(self.render_link_card(link, false, chrome, cx));
                        }
                        col = col.child(list);
                    }
                }
            }
            LinksViewMode::Timeline => {
                let mut sorted = remaining;
                sorted.sort_by_key(|a| std::cmp::Reverse(a.last_seen_seq));
                let mut list = div().flex().flex_col().gap(px(2.0));
                for link in &sorted {
                    list = list.child(self.render_link_card(link, false, chrome, cx));
                }
                col = col.child(list);
            }
        }

        col
    }

    /// Tab 3: Files — clean lazy directory tree browser.
    fn render_files_tab(
        &self,
        root_cwd: Option<&str>,
        filter_q: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let Some(root) = root_cwd else {
            return div()
                .p_3()
                .text_size(px(11.0))
                .text_color(palette::text_muted())
                .child(lang.t(
                    "Open a project or task to browse files.",
                    "打开项目或任务后即可浏览文件目录。",
                ));
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        self.collect_file_tree_rows(root, 0, filter_q, &mut rows, cx);

        let mut list = div().flex().flex_col().gap(px(1.0));
        if rows.is_empty() {
            list = list.child(empty_hint(if filter_q.is_empty() {
                lang.t("Empty folder", "空目录")
            } else {
                lang.t(
                    "No matching files in expanded folders",
                    "已展开目录中没有匹配的文件",
                )
            }));
        } else {
            let truncated = rows.len() >= 300;
            for r in rows {
                list = list.child(r);
            }
            if truncated {
                list = list.child(
                    div()
                        .px_2()
                        .py_1p5()
                        .text_size(px(10.0))
                        .text_color(palette::text_muted())
                        .child(lang.t(
                            "Showing first 300 items — use filter above to narrow",
                            "仅显示前 300 项 — 可使用上方搜索框缩小范围",
                        )),
                );
            }
        }
        list
    }

    // ─── Compact Row Renderers ───────────────────────────────────────────────────────────

    fn render_compact_file_row(
        &self,
        ch: &GitFileChange,
        open_as_diff: bool,
        indented_in_tree: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (badge_txt, st_fg, st_bg) = match ch.kind {
            ChangeKind::Added => ("A", palette::status_running(), gpui::rgba(0x22c55e24)),
            ChangeKind::Deleted => ("D", palette::status_danger(), gpui::rgba(0xef444424)),
            ChangeKind::Renamed => ("R", palette::ref_purple(), palette::ref_purple_soft()),
            ChangeKind::Modified => ("M", palette::diff_amber(), palette::diff_amber_soft()),
        };
        let ft_color = file_type_color(&ch.filename);
        let rel_click = ch.rel_path.clone();
        let rel_chk = ch.rel_path.clone();
        let rel_discard = ch.rel_path.clone();
        let fname_discard = ch.filename.clone();
        let abs_click = ch.abs_path.clone();
        let abs_open = ch.abs_path.clone();
        let kind = ch.kind;
        let is_ssh = self
            .active_session_info()
            .is_some_and(|s| s.target.is_ssh());
        let show_git_controls = open_as_diff && !is_ssh;
        let checked = show_git_controls && self.selected_commit_paths.contains(&ch.rel_path);

        div()
            .h(px(25.0))
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .pl(if indented_in_tree { px(18.0) } else { px(6.0) })
            .pr_1p5()
            .rounded(px(4.5))
            .cursor_pointer()
            .hover(|s| s.bg(palette::surface_hover()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _w, cx| {
                    if open_as_diff {
                        this.open_git_diff_preview(&rel_click, &abs_click, kind, cx);
                    } else {
                        this.open_file_preview(&abs_click, cx);
                    }
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .flex_1()
                    .when(show_git_controls, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .w(px(12.5))
                                .h(px(12.5))
                                .rounded(px(3.0))
                                .border_1()
                                .border_color(if checked {
                                    palette::accent()
                                } else {
                                    palette::border_strong()
                                })
                                .bg(if checked {
                                    palette::accent_soft()
                                } else {
                                    gpui::rgba(0x00000000)
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(8.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette::accent())
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _w, cx| {
                                        this.toggle_commit_file_path(&rel_chk, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(if checked { "✓" } else { "" }),
                        )
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(16.0))
                            .py(px(0.5))
                            .rounded(px(3.5))
                            .bg(st_bg)
                            .flex()
                            .justify_center()
                            .text_size(px(8.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(st_fg)
                            .child(badge_txt),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(5.0))
                            .h(px(5.0))
                            .rounded(px(99.0))
                            .bg(ft_color),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette::text_primary())
                            .truncate()
                            .child(ch.filename.clone()),
                    )
                    .when(!indented_in_tree && !ch.dir_part.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(10.0))
                                .text_color(palette::text_muted())
                                .truncate()
                                .child(short_dir_tail(&ch.dir_part)),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(2.0))
                    .when(show_git_controls, |d| {
                        d.child(
                            div()
                                .w(px(18.0))
                                .h(px(18.0))
                                .rounded(px(4.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(10.5))
                                .text_color(palette::text_muted())
                                .hover(|s| {
                                    s.bg(gpui::rgba(0xef444422))
                                        .text_color(palette::status_danger())
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _w, cx| {
                                        this.request_git_discard(
                                            fname_discard.clone(),
                                            vec![(rel_discard.clone(), kind)],
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    }),
                                )
                                .child("↺"),
                        )
                    })
                    .when(kind != ChangeKind::Deleted, |d| {
                        d.child(
                            div()
                                .w(px(18.0))
                                .h(px(18.0))
                                .rounded(px(4.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|s| s.bg(palette::surface_active()))
                                .on_mouse_down(MouseButton::Left, move |_, _w, cx| {
                                    open_path_in_system(&abs_open);
                                    cx.stop_propagation();
                                })
                                .child(icon(IconKind::ExternalLink, 10.0, palette::text_muted())),
                        )
                    }),
            )
    }

    fn render_compact_ref_file_row(
        &self,
        f: &CapturedFile,
        git_entry: Option<(&str, ChangeKind)>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ft_color = file_type_color(&f.filename);
        let p_prev = f.path.clone();
        let p_open = f.path.clone();
        let git_diff_target = git_entry.map(|(rel, k)| (rel.to_string(), k));

        div()
            .h(px(24.0))
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .px_1p5()
            .rounded(px(4.5))
            .cursor_pointer()
            .hover(|s| s.bg(palette::surface_hover()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _w, cx| {
                    if let Some((ref rel, kind)) = git_diff_target {
                        this.open_git_diff_preview(rel, &p_prev, kind, cx);
                    } else {
                        this.open_file_preview(&p_prev, cx);
                    }
                    cx.stop_propagation();
                }),
            )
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
                            .w(px(5.0))
                            .h(px(5.0))
                            .rounded(px(99.0))
                            .bg(ft_color),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette::text_secondary())
                            .truncate()
                            .child(f.filename.clone()),
                    )
                    .when(!f.dir_part.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(10.0))
                                .text_color(palette::text_muted())
                                .truncate()
                                .child(short_dir_tail(&f.dir_part)),
                        )
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(18.0))
                    .h(px(18.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(palette::surface_active()))
                    .on_mouse_down(MouseButton::Left, move |_, _w, cx| {
                        open_path_in_system(&p_open);
                        cx.stop_propagation();
                    })
                    .child(icon(IconKind::ExternalLink, 10.0, palette::text_muted())),
            )
    }

    fn render_link_card(
        &self,
        link: &CapturedLink,
        is_pinned: bool,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_output = link.category == LinkCategory::Output;
        let url_open = link.url.clone();
        let url_copy = link.url.clone();
        let url_pin = link.url.clone();
        let headline = if link.path_summary.is_empty() || link.path_summary == "/" {
            link.host.clone()
        } else {
            link.path_summary.clone()
        };

        div()
            .px_1p5()
            .py(px(4.5))
            .rounded(px(5.0))
            .bg(if is_output {
                chrome.surface
            } else {
                gpui::rgba(0x00000000)
            })
            .border_1()
            .border_color(if is_output {
                chrome.border
            } else {
                gpui::rgba(0x00000000)
            })
            .cursor_pointer()
            .hover(|s| s.bg(palette::surface_hover()))
            .on_mouse_down(MouseButton::Left, move |_, _w, cx| {
                open_url_in_browser(&url_open);
                cx.stop_propagation();
            })
            .flex()
            .flex_col()
            .gap(px(1.5))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.0))
                            .font_weight(if is_output || is_pinned {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if is_output {
                                palette::link_blue()
                            } else {
                                palette::text_primary()
                            })
                            .truncate()
                            .child(headline),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .px_1()
                                    .rounded(px(3.5))
                                    .text_size(px(10.0))
                                    .text_color(if is_pinned {
                                        palette::diff_amber()
                                    } else {
                                        palette::text_muted()
                                    })
                                    .hover(|s| s.bg(palette::surface_active()))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _w, cx| {
                                            this.toggle_pin_link(&url_pin, cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(if is_pinned { "★" } else { "☆" }),
                            )
                            .child(
                                div()
                                    .px_1()
                                    .rounded(px(3.5))
                                    .text_size(px(9.5))
                                    .text_color(palette::text_muted())
                                    .hover(|s| {
                                        s.bg(palette::surface_active())
                                            .text_color(palette::text_primary())
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _w, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                url_copy.clone(),
                                            ));
                                            let msg = this.t("Link copied", "已复制链接");
                                            this.set_toast(msg, false, cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(self.config.language.t("Copy", "复制")),
                            ),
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
                            .text_size(px(9.5))
                            .text_color(palette::text_muted())
                            .truncate()
                            .child(link.host.clone()),
                    )
                    .when(link.seen_count > 1, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(9.0))
                                .text_color(palette::text_muted())
                                .child(format!("×{}", link.seen_count)),
                        )
                    }),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn collapsible_section_header_with_bulk(
        &self,
        section_key: &'static str,
        title: &'static str,
        kind: IconKind,
        count: usize,
        accent_fg: Rgba,
        accent_bg: Rgba,
        collapsed: bool,
        selectable_paths: Vec<String>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let has_bulk = !selectable_paths.is_empty();
        let selected_in_sec = selectable_paths
            .iter()
            .filter(|p| self.selected_commit_paths.contains(p.as_str()))
            .count();
        let all_selected = has_bulk && selected_in_sec == selectable_paths.len();

        div()
            .px_1p5()
            .py(px(3.5))
            .rounded(px(5.0))
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .cursor_pointer()
            .hover(|s| s.bg(palette::surface_hover()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _w, cx| {
                    if !this.collapsed_right_sections.remove(section_key) {
                        this.collapsed_right_sections.insert(section_key);
                    }
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .child(
                        div()
                            .w(px(9.0))
                            .text_size(px(9.5))
                            .text_color(palette::text_muted())
                            .child(if collapsed { "▸" } else { "▾" }),
                    )
                    .child(icon(kind, 11.5, accent_fg))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::text_secondary())
                            .truncate()
                            .child(title),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .when(has_bulk, |d| {
                        d.child(
                            div()
                                .px_1()
                                .py(px(0.5))
                                .rounded(px(3.5))
                                .text_size(px(9.0))
                                .text_color(palette::text_muted())
                                .hover(|s| {
                                    s.bg(palette::surface_active())
                                        .text_color(palette::accent())
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _w, cx| {
                                        this.set_commit_paths_selected(
                                            &selectable_paths,
                                            !all_selected,
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(if all_selected {
                                    lang.t("None", "取消")
                                } else {
                                    lang.t("All", "全选")
                                }),
                        )
                    })
                    .child(
                        div()
                            .px_1p5()
                            .py(px(0.5))
                            .rounded(px(99.0))
                            .bg(accent_bg)
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(accent_fg)
                            .child(format!("{count}")),
                    ),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn collapsible_section_header(
        &self,
        section_key: &'static str,
        title: &'static str,
        kind: IconKind,
        count: usize,
        accent_fg: Rgba,
        accent_bg: Rgba,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.collapsible_section_header_with_bulk(
            section_key,
            title,
            kind,
            count,
            accent_fg,
            accent_bg,
            collapsed,
            Vec::new(),
            cx,
        )
    }

    fn collect_file_tree_rows(
        &self,
        dir_path: &str,
        depth: usize,
        filter_q: &str,
        out: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        if depth > 6 || out.len() >= 300 {
            return;
        }
        let Some(entries) = self.dir_cache.get(dir_path) else {
            return;
        };
        for entry in entries {
            if out.len() >= 300 {
                break;
            }
            let is_dir = entry.is_dir;
            let expanded = is_dir && self.expanded_dirs.contains(&entry.path);
            let name_matches = filter_q.is_empty() || entry.name.to_lowercase().contains(filter_q);

            if !name_matches && !expanded {
                continue;
            }

            let indent = px((depth as f32) * 13.0 + 4.0);
            let path_clone = entry.path.clone();
            let file_col = file_type_color(&entry.name);

            if name_matches || is_dir {
                let row = div()
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .pl(indent)
                    .pr_1p5()
                    .rounded(px(4.5))
                    .cursor_pointer()
                    .hover(|s| s.bg(palette::surface_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _w, cx| {
                            if is_dir {
                                this.toggle_dir_expanded(&path_clone, cx);
                            } else {
                                this.open_file_preview(&path_clone, cx);
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .w(px(9.0))
                            .text_size(px(9.0))
                            .text_color(palette::text_muted())
                            .child(if is_dir {
                                if expanded {
                                    "▾"
                                } else {
                                    "▸"
                                }
                            } else {
                                ""
                            }),
                    )
                    .child(if is_dir {
                        icon(
                            if expanded {
                                IconKind::FolderOpen
                            } else {
                                IconKind::Folder
                            },
                            12.5,
                            palette::folder_amber(),
                        )
                    } else {
                        icon(IconKind::FileDoc, 11.5, file_col)
                    })
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(if is_dir {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if is_dir {
                                palette::text_primary()
                            } else {
                                palette::text_secondary()
                            })
                            .truncate()
                            .child(entry.name.clone()),
                    )
                    .into_any_element();
                out.push(row);
            }

            if expanded {
                self.collect_file_tree_rows(&entry.path, depth + 1, filter_q, out, cx);
            }
        }
    }
}

fn mini_filter_pill(
    label: &'static str,
    active: bool,
    fg: Rgba,
    bg: Rgba,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .px_1p5()
        .py(px(1.5))
        .rounded(px(4.0))
        .cursor_pointer()
        .bg(if active { bg } else { gpui::rgba(0x00000000) })
        .hover(|s| s.bg(palette::surface_hover()))
        .text_size(px(9.5))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(if active { fg } else { palette::text_muted() })
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label)
}

fn more_menu_item(
    label: &'static str,
    color: Rgba,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    more_menu_item_owned(label.to_string(), color, on_click)
}

fn more_menu_item_owned(
    label: String,
    color: Rgba,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .h(px(24.0))
        .px_1p5()
        .rounded(px(4.0))
        .flex()
        .items_center()
        .cursor_pointer()
        .text_size(px(10.5))
        .text_color(color)
        .hover(|s| s.bg(palette::surface_hover()))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label)
}

fn empty_hint(text: &'static str) -> impl IntoElement {
    div()
        .px_2p5()
        .py_1p5()
        .text_size(px(10.5))
        .text_color(palette::text_muted())
        .child(text)
}

fn empty_hint_owned(text: String) -> impl IntoElement {
    div()
        .px_2p5()
        .py_1p5()
        .text_size(px(10.5))
        .text_color(palette::text_muted())
        .child(text)
}

fn short_dir_tail(dir: &str) -> String {
    platform::short_path_tail(dir)
}

fn tab_btn(
    label: &'static str,
    badge: Option<usize>,
    active: bool,
    accent_fg: Rgba,
    accent_bg: Rgba,
    highlight_badge: bool,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .px_1p5()
        .py(px(3.5))
        .rounded(px(5.0))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap_1()
        .bg(if active {
            accent_bg
        } else {
            gpui::rgba(0x00000000)
        })
        .hover(|s| s.bg(palette::surface_hover()))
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
                    accent_fg
                } else {
                    palette::text_secondary()
                })
                .child(label),
        )
        .when_some(badge, |d, n| {
            let bright = active || highlight_badge;
            d.child(
                div()
                    .px_1()
                    .rounded(px(99.0))
                    .bg(if bright {
                        accent_bg
                    } else {
                        palette::surface()
                    })
                    .text_size(px(9.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if bright {
                        accent_fg
                    } else {
                        palette::text_muted()
                    })
                    .child(format!("{n}")),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_change(rel: &str, kind: ChangeKind) -> GitFileChange {
        let (dir_part, filename) = match rel.rsplit_once('/') {
            Some((d, f)) => (d.to_string(), f.to_string()),
            None => (String::new(), rel.to_string()),
        };
        GitFileChange {
            status: "M".into(),
            kind,
            rel_path: rel.into(),
            filename,
            dir_part,
            abs_path: format!("/repo/{rel}"),
            mtime_secs: 0,
        }
    }

    fn mk_link(url: &str, host: &str, cat: LinkCategory, seq: u64) -> CapturedLink {
        CapturedLink {
            url: url.into(),
            host: host.into(),
            path_summary: "/p".into(),
            category: cat,
            seen_count: 1,
            last_seen_seq: seq,
        }
    }

    #[test]
    fn groups_changes_by_directory_sorted_cleanly() {
        let items = vec![
            mk_change("src/ui/workspace.rs", ChangeKind::Modified),
            mk_change("Cargo.toml", ChangeKind::Modified),
            mk_change("src/core/git_ops.rs", ChangeKind::Added),
            mk_change("src/ui/right_panel.rs", ChangeKind::Modified),
        ];
        let grouped = group_changes_by_dir(&items);
        assert_eq!(grouped.len(), 3);
        assert_eq!(grouped[0].0, "");
        assert_eq!(grouped[1].0, "src/core");
        assert_eq!(grouped[2].0, "src/ui");
        assert_eq!(grouped[2].1[0].filename, "right_panel.rs");
        assert_eq!(grouped[2].1[1].filename, "workspace.rs");
    }

    #[test]
    fn groups_links_by_domain_prioritizing_outputs_and_collapsing_large_ref_groups() {
        let links = vec![
            mk_link("https://docs.rs/a", "docs.rs", LinkCategory::Reference, 10),
            mk_link("https://docs.rs/b", "docs.rs", LinkCategory::Reference, 11),
            mk_link("https://docs.rs/c", "docs.rs", LinkCategory::Reference, 12),
            mk_link("https://docs.rs/d", "docs.rs", LinkCategory::Reference, 13),
            mk_link(
                "http://localhost:3000/app",
                "localhost:3000",
                LinkCategory::Output,
                5,
            ),
            mk_link(
                "https://crates.io/crates/gpui",
                "crates.io",
                LinkCategory::Reference,
                2,
            ),
        ];
        let groups = group_links_by_domain(&links);
        assert_eq!(groups[0].host, "localhost:3000");
        assert!(!groups[0].default_collapsed());
        assert_eq!(groups[1].host, "docs.rs");
        assert!(groups[1].default_collapsed());
        assert_eq!(groups[2].host, "crates.io");
        assert!(!groups[2].default_collapsed());
    }
}
