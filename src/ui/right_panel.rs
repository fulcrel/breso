use crate::artifacts::{
    format_relative_age, open_path_in_system, open_url_in_browser, reveal_in_finder, CapturedFile,
    CapturedLink, ChangeKind, GitFileChange, LinkCategory, SessionArtifactsSnapshot,
};
use crate::ui::icons::{icon, IconKind};
use crate::ui::workspace::{BresoWorkspace, LinkSortMode, RightPanelTab};
use crate::ui::{file_type_color, palette, ThemeChrome};
use gpui::{
    div, prelude::*, px, AnyElement, ClipboardItem, Context, FontWeight, IntoElement, MouseButton,
    Rgba, Window,
};
use std::collections::{HashMap, HashSet};

impl BresoWorkspace {
    pub(crate) fn render_right_panel(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.resolved_theme();
        let chrome = ThemeChrome::from_theme(&theme);
        let active_info = self.active_session_info();
        let active_cwd = active_info
            .as_ref()
            .map(|s| s.cwd.clone())
            .or_else(|| self.config.projects.first().map(|p| p.path.clone()));

        let artifacts: SessionArtifactsSnapshot = self
            .active_session_id
            .as_deref()
            .and_then(|id| self.sessions.get(id))
            .map(|s| s.artifacts_snapshot())
            .unwrap_or_default();

        // Deduplicated count of files touched or linked in THIS session
        let session_fs_set: HashSet<&str> = self
            .workspace_activity
            .session_fs_files
            .iter()
            .map(|f| f.abs_path.as_str())
            .collect();
        let extra_ref_files = artifacts
            .mentioned_files
            .iter()
            .filter(|f| !session_fs_set.contains(f.path.as_str()))
            .count();
        let session_files_total = self.workspace_activity.session_fs_files.len() + extra_ref_files;

        let links_total = artifacts.links.len();
        let has_output_links = artifacts
            .links
            .iter()
            .any(|l| l.category == LinkCategory::Output);
        let filter_q = self.right_filter.trim().to_lowercase();

        // Fixed orthogonal 3-Tab Header (never shifts between Git and non-Git folders, zero duplication):
        // Changes (This Session + collapsed Other Git / Recent) | Links (Output + Referenced) | Files (Tree)
        let header = div()
            .h(px(38.0))
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .px_2()
            .bg(chrome.topbar_bg)
            .border_b_1()
            .border_color(chrome.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .child(tab_btn(
                        "Changes",
                        if session_files_total > 0 {
                            Some(session_files_total)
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
                        "Links",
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
                        "Files",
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
                    ),
            );

        // Single-row Filter + Context Control + Finder toolbar
        let mut toolbar = div()
            .px_2()
            .py(px(6.0))
            .border_b_1()
            .border_color(chrome.border)
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.right_filter_input.clone()),
            );

        if self.right_panel_tab == RightPanelTab::Links {
            let lbl = match self.link_sort {
                LinkSortMode::Recent => "Recent",
                LinkSortMode::Host => "Domain",
            };
            toolbar = toolbar.child(
                div()
                    .h(px(24.0))
                    .px_1p5()
                    .rounded(px(5.0))
                    .bg(chrome.surface)
                    .border_1()
                    .border_color(chrome.border)
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette::text_secondary())
                    .hover(|s| {
                        s.bg(palette::surface_hover())
                            .text_color(palette::text_primary())
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _w, cx| {
                            this.link_sort = match this.link_sort {
                                LinkSortMode::Recent => LinkSortMode::Host,
                                LinkSortMode::Host => LinkSortMode::Recent,
                            };
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(format!("⇅ {lbl}")),
            );
        }

        if let Some(cwd) = active_cwd.clone() {
            toolbar = toolbar.child(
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

        div()
            .w(px(310.0))
            .h_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(chrome.sidebar_bg)
            .border_l_1()
            .border_color(chrome.border)
            .child(header)
            .child(toolbar)
            .child(
                div()
                    .id("breso-right-panel-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_1p5()
                    .py_1p5()
                    .child(body),
            )
    }

    /// Tab 1: Changes — unified, zero-duplication file changes workspace:
    /// 1) `This Session` (default expanded): files written during this session (Git, gitignored, or non-Git)
    ///    + agent-emitted `file://` / project artifacts. Git files click straight into Red/Green Diff!
    /// 2) `Other Git Changes` (Git repo) or `Recent in Folder` (non-Git) — collapsed by default so
    ///    pre-existing repo debt never floods the session view, yet 1 click away for full Review.
    fn render_changes_tab(
        &self,
        artifacts: &SessionArtifactsSnapshot,
        filter_q: &str,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut col = div().flex().flex_col().gap_2();
        let is_git = self.workspace_activity.is_git_repo;

        // Lookup table so any file in `This Session` that belongs to Git opens Red/Green Diff seamlessly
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
                filter_q.is_empty()
                    || c.rel_path.to_lowercase().contains(filter_q)
                    || c.status.to_lowercase().contains(filter_q)
            })
            .cloned()
            .collect();

        let session_abs: HashSet<String> = self
            .workspace_activity
            .session_fs_files
            .iter()
            .map(|c| c.abs_path.clone())
            .collect();

        let ref_files: Vec<CapturedFile> = artifacts
            .mentioned_files
            .iter()
            .filter(|f| {
                !session_abs.contains(&f.path)
                    && (filter_q.is_empty() || f.display.to_lowercase().contains(filter_q))
            })
            .cloned()
            .collect();

        let all_session_abs: HashSet<&str> = session_abs
            .iter()
            .map(String::as_str)
            .chain(artifacts.mentioned_files.iter().map(|f| f.path.as_str()))
            .collect();

        // 1) This Session (expanded by default)
        let session_count = session_fs.len() + ref_files.len();
        let sess_collapsed = self.collapsed_right_sections.contains("session_changes");
        col = col.child(self.collapsible_section_header(
            "session_changes",
            "This Session",
            if is_git {
                IconKind::GitDiff
            } else {
                IconKind::FileDoc
            },
            session_count,
            palette::diff_amber(),
            palette::diff_amber_soft(),
            sess_collapsed,
            cx,
        ));

        if !sess_collapsed {
            if session_count == 0 {
                col = col.child(empty_hint(if is_git {
                    "Files created, edited, or linked in this session appear here."
                } else {
                    "Not a Git repo · Files created or linked in this session appear here."
                }));
            } else {
                let mut list = div().flex().flex_col().gap(px(1.0));
                for ch in &session_fs {
                    let is_git_file = is_git && git_lookup.contains_key(ch.abs_path.as_str());
                    list = list.child(self.render_compact_file_row(ch, is_git_file, cx));
                }
                for f in &ref_files {
                    let git_entry = git_lookup.get(f.path.as_str()).copied();
                    list = list.child(self.render_compact_ref_file_row(f, git_entry, cx));
                }
                col = col.child(list);
            }
        }

        // 2) Secondary section (strictly deduplicated against Section 1, collapsed by default):
        //    - Git repo: `Other Git Changes` (click opens Red/Green Diff)
        //    - Non-Git folder: `Recent in Folder` (click opens File Preview)
        let other_files: Vec<GitFileChange> = if is_git {
            self.workspace_activity
                .git_changes
                .iter()
                .filter(|c| {
                    !all_session_abs.contains(c.abs_path.as_str())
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
                    !all_session_abs.contains(c.abs_path.as_str())
                        && (filter_q.is_empty() || c.rel_path.to_lowercase().contains(filter_q))
                })
                .cloned()
                .collect()
        };

        if !other_files.is_empty() {
            let other_collapsed = self.collapsed_right_sections.contains("other_changes");
            col = col.child(div().mt_0p5().h(px(1.0)).w_full().bg(chrome.border));
            col = col.child(self.collapsible_section_header(
                "other_changes",
                if is_git {
                    "Other Git Changes"
                } else {
                    "Recent in Folder"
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
                cx,
            ));

            if !other_collapsed {
                let mut list = div().flex().flex_col().gap(px(1.0));
                for ch in &other_files {
                    list = list.child(self.render_compact_file_row(ch, is_git, cx));
                }
                col = col.child(list);
            }
        }

        col
    }

    /// Tab 2: Links — full-viewport link organizer built to scan 30–200 URLs effortlessly:
    /// Output & Preview links (Feishu/Lark, PR/MR, localhost, previews) pinned on top,
    /// followed by Referenced URLs.
    fn render_links_tab(
        &self,
        artifacts: &SessionArtifactsSnapshot,
        filter_q: &str,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut links: Vec<CapturedLink> = artifacts
            .links
            .iter()
            .filter(|l| {
                filter_q.is_empty()
                    || l.host.to_lowercase().contains(filter_q)
                    || l.url.to_lowercase().contains(filter_q)
            })
            .cloned()
            .collect();

        match self.link_sort {
            LinkSortMode::Recent => {
                links.sort_by_key(|a| std::cmp::Reverse(a.last_seen_seq));
            }
            LinkSortMode::Host => {
                links.sort_by(|a, b| {
                    a.host
                        .to_lowercase()
                        .cmp(&b.host.to_lowercase())
                        .then_with(|| b.last_seen_seq.cmp(&a.last_seen_seq))
                });
            }
        }

        let output_links: Vec<&CapturedLink> = links
            .iter()
            .filter(|l| l.category == LinkCategory::Output)
            .collect();
        let ref_links: Vec<&CapturedLink> = links
            .iter()
            .filter(|l| l.category == LinkCategory::Reference)
            .collect();

        let mut col = div().flex().flex_col().gap_1p5();

        if links.is_empty() {
            return col.child(empty_hint(
                "No URLs captured in this session yet (supports up to 200 links).",
            ));
        }

        if !output_links.is_empty() {
            let collapsed = self.collapsed_right_sections.contains("links_out");
            col = col.child(self.collapsible_section_header(
                "links_out",
                "Output & Preview",
                IconKind::Link,
                output_links.len(),
                palette::link_blue(),
                palette::link_blue_soft(),
                collapsed,
                cx,
            ));
            if !collapsed {
                let mut list = div().flex().flex_col().gap(px(1.0));
                for link in output_links {
                    list = list.child(self.render_compact_link_row(link, true, cx));
                }
                col = col.child(list);
            }
            col = col.child(div().my_0p5().h(px(1.0)).w_full().bg(chrome.border));
        }

        let ref_collapsed = self.collapsed_right_sections.contains("links_ref");
        col = col.child(self.collapsible_section_header(
            "links_ref",
            "Referenced URLs",
            IconKind::ExternalLink,
            ref_links.len(),
            palette::ref_purple(),
            palette::ref_purple_soft(),
            ref_collapsed,
            cx,
        ));
        if !ref_collapsed {
            if ref_links.is_empty() {
                col = col.child(empty_hint("No general reference URLs."));
            } else {
                let mut list = div().flex().flex_col().gap(px(1.0));
                for link in ref_links {
                    list = list.child(self.render_compact_link_row(link, false, cx));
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
        let Some(root) = root_cwd else {
            return div()
                .p_3()
                .text_size(px(11.0))
                .text_color(palette::text_muted())
                .child("Open a project or task to browse files.");
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        self.collect_file_tree_rows(root, 0, filter_q, &mut rows, cx);

        let mut list = div().flex().flex_col().gap(px(1.0));
        if rows.is_empty() {
            list = list.child(empty_hint(if filter_q.is_empty() {
                "Empty folder"
            } else {
                "No matching files in expanded folders"
            }));
        } else {
            for r in rows {
                list = list.child(r);
            }
        }
        list
    }

    fn render_compact_file_row(
        &self,
        ch: &GitFileChange,
        open_as_diff: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (badge_txt, st_fg, st_bg) = match ch.kind {
            ChangeKind::Added => ("NEW", palette::status_running(), gpui::rgba(0x22c55e24)),
            ChangeKind::Deleted => ("DEL", palette::status_danger(), gpui::rgba(0xef444424)),
            ChangeKind::Renamed => ("REN", palette::ref_purple(), palette::ref_purple_soft()),
            ChangeKind::Modified => ("MOD", palette::diff_amber(), palette::diff_amber_soft()),
        };
        let ft_color = file_type_color(&ch.filename);
        let age = format_relative_age(ch.mtime_secs);
        let rel_click = ch.rel_path.clone();
        let abs_click = ch.abs_path.clone();
        let abs_open = ch.abs_path.clone();
        let kind = ch.kind;

        div()
            .h(px(26.0))
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .px_1p5()
            .rounded(px(5.0))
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
                    .gap_1p5()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(28.0))
                            .py(px(1.0))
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
                            .w(px(5.5))
                            .h(px(5.5))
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
                    .when(!ch.dir_part.is_empty(), |d| {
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
                    .gap_1()
                    .when(!age.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(9.5))
                                .text_color(palette::text_muted())
                                .child(age),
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
                                .child(icon(IconKind::ExternalLink, 10.5, palette::text_muted())),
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
            .h(px(25.0))
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .px_1p5()
            .rounded(px(5.0))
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
                    .gap_1p5()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(28.0))
                            .py(px(1.0))
                            .rounded(px(3.5))
                            .bg(palette::ref_purple_soft())
                            .flex()
                            .justify_center()
                            .text_size(px(8.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette::ref_purple())
                            .child("REF"),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(5.5))
                            .h(px(5.5))
                            .rounded(px(99.0))
                            .bg(ft_color),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(palette::text_primary())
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
                    .child(icon(IconKind::ExternalLink, 10.5, palette::text_muted())),
            )
    }

    fn render_compact_link_row(
        &self,
        link: &CapturedLink,
        is_output: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let url_open = link.url.clone();
        let url_copy = link.url.clone();
        let accent = if is_output {
            palette::link_blue()
        } else {
            palette::text_secondary()
        };

        div()
            .h(px(26.0))
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .px_1p5()
            .rounded(px(5.0))
            .cursor_pointer()
            .hover(|s| s.bg(palette::surface_hover()))
            .on_mouse_down(MouseButton::Left, move |_, _w, cx| {
                open_url_in_browser(&url_open);
                cx.stop_propagation();
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .flex_1()
                    .child(icon(
                        if is_output {
                            IconKind::Link
                        } else {
                            IconKind::ExternalLink
                        },
                        11.5,
                        accent,
                    ))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(if is_output {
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
                            .child(link.host.clone()),
                    )
                    .when(!link.path_summary.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(10.0))
                                .text_color(palette::text_muted())
                                .truncate()
                                .child(link.path_summary.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1()
                    .when(link.seen_count > 1, |d| {
                        d.child(
                            div()
                                .px_1()
                                .rounded(px(99.0))
                                .bg(palette::surface())
                                .text_size(px(9.0))
                                .text_color(palette::text_muted())
                                .child(format!("×{}", link.seen_count)),
                        )
                    })
                    .child(
                        div()
                            .px_1()
                            .py(px(1.0))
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
                                    this.set_toast("Link copied", false, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child("Copy"),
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
        div()
            .px_1p5()
            .py(px(4.0))
            .rounded(px(5.0))
            .flex()
            .items_center()
            .justify_between()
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
                    .child(
                        div()
                            .w(px(9.0))
                            .text_size(px(9.5))
                            .text_color(palette::text_muted())
                            .child(if collapsed { "▸" } else { "▾" }),
                    )
                    .child(icon(kind, 12.0, accent_fg))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::text_secondary())
                            .child(title),
                    ),
            )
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

fn empty_hint(text: &'static str) -> impl IntoElement {
    div()
        .px_2p5()
        .py_1p5()
        .text_size(px(10.5))
        .text_color(palette::text_muted())
        .child(text)
}

fn short_dir_tail(dir: &str) -> String {
    let parts: Vec<&str> = dir.split('/').collect();
    if parts.len() <= 2 {
        dir.to_string()
    } else {
        format!("…/{}", parts[parts.len() - 2..].join("/"))
    }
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
