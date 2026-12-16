use crate::models::{LaunchMode, SessionInfo, SessionStatus};
use crate::ui::icons::{icon, IconKind};
use crate::ui::workspace::{
    ActiveModal, BresoWorkspace, MissionFilter, SettingsTab, WorkspaceViewMode,
};
use crate::ui::{living_agent_glyph, palette, ThemeChrome};
use gpui::{
    div, prelude::*, px, rgba, Context, FontWeight, IntoElement, MouseButton, MouseDownEvent,
    Window, WindowControlArea,
};

/// Extracts up to `max_lines` non-empty trailing lines from a live terminal snapshot
/// for crisp mini-terminal previews inside Mission Control Bento cards.
pub(crate) fn summarize_terminal_tail(raw: &str, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = raw
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let trimmed = l.trim_start();
            if trimmed.chars().count() > 74 {
                let s: String = trimmed.chars().take(73).collect();
                format!("{s}…")
            } else {
                trimmed.to_string()
            }
        })
        .collect();
    if lines.len() > max_lines {
        lines.drain(0..(lines.len() - max_lines));
    }
    lines
}

impl BresoWorkspace {
    /// Ultra-clean 48px Left Icon Rail (OpenBot-inspired 2-level navigation):
    /// decouples global views (Workspace / Mission Control / Waiting Inbox / Settings)
    /// from the focused project-and-task list.
    pub(crate) fn render_left_rail(
        &self,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let all_sessions = self.all_session_infos();
        let running_count = all_sessions
            .iter()
            .filter(|s| s.status == SessionStatus::Running)
            .count();
        let waiting_count = all_sessions
            .iter()
            .filter(|s| s.status == SessionStatus::Attention)
            .count();
        let mode = self.view_mode;

        // Plan A seamless 38px top-left titlebar zone: matches adjacent Sidebar (or Topbar when collapsed)
        // with NO vertical seam slicing macOS traffic lights, and a continuous 1px bottom baseline.
        let top_header_bg = if self.sidebar_open {
            chrome.sidebar_bg
        } else {
            chrome.topbar_bg
        };
        let top_drag = div()
            .flex_shrink_0()
            .h(px(38.0))
            .w_full()
            .bg(top_header_bg)
            .border_b_1()
            .border_color(chrome.border)
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |ev: &MouseDownEvent, window, cx| {
                if ev.click_count == 2 {
                    window.titlebar_double_click();
                    cx.stop_propagation();
                }
            });

        // Unified Breso `>_` Brand Emblem + Active Terminal Stage navigation button
        // (eliminates the duplicate `>_` icon directly below it; cleanly signals active workspace state).
        let terminal_active = mode == WorkspaceViewMode::Terminal;
        let brand_bg = if chrome.is_light {
            rgba(0x141418ff)
        } else if terminal_active {
            rgba(0x1a1d24ff)
        } else {
            rgba(0x141418ff)
        };
        let brand_border = if terminal_active {
            chrome.accent_border
        } else if chrome.is_light {
            rgba(0x00000028)
        } else {
            chrome.border_strong
        };
        let brand_mark = div()
            .relative()
            .w(px(34.0))
            .h(px(34.0))
            .rounded(px(10.0))
            .bg(brand_bg)
            .border_1()
            .border_color(brand_border)
            .shadow_sm()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(1.5))
            .cursor_pointer()
            .hover(|s| s.border_color(chrome.accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _w, cx| {
                    this.view_mode = WorkspaceViewMode::Terminal;
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .when(terminal_active, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(-7.0))
                        .top(px(8.0))
                        .bottom(px(8.0))
                        .w(px(3.0))
                        .rounded(px(99.0))
                        .bg(chrome.accent),
                )
            })
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgba(0xf8fafcff))
                    .line_height(px(13.5))
                    .child(">"),
            )
            .child(div().w(px(7.0)).h(px(2.5)).mt(px(7.0)).rounded(px(1.0)).bg(
                if terminal_active {
                    rgba(0x22c55eff)
                } else {
                    rgba(0x22c55eaa)
                },
            ));

        let nav_top = div()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .pt_2p5()
            .child(brand_mark)
            .child(div().w(px(20.0)).h(px(1.0)).my(px(1.0)).bg(chrome.border))
            .child(rail_nav_btn(
                IconKind::BentoGrid,
                mode == WorkspaceViewMode::MissionControl,
                (running_count > 0).then_some(running_count),
                palette::status_running(),
                chrome,
                cx.listener(|this, _, _w, cx| {
                    this.view_mode = if this.view_mode == WorkspaceViewMode::MissionControl {
                        WorkspaceViewMode::Terminal
                    } else {
                        WorkspaceViewMode::MissionControl
                    };
                    cx.notify();
                    cx.stop_propagation();
                }),
            ))
            .child(rail_nav_btn(
                IconKind::Inbox,
                mode == WorkspaceViewMode::WaitingInbox,
                (waiting_count > 0).then_some(waiting_count),
                palette::diff_amber(),
                chrome,
                cx.listener(|this, _, _w, cx| {
                    this.view_mode = if this.view_mode == WorkspaceViewMode::WaitingInbox {
                        WorkspaceViewMode::Terminal
                    } else {
                        WorkspaceViewMode::WaitingInbox
                    };
                    cx.notify();
                    cx.stop_propagation();
                }),
            ));

        let nav_bottom = div()
            .flex()
            .flex_col()
            .items_center()
            .gap_1p5()
            .pb_2p5()
            .child(rail_util_btn(
                IconKind::FolderPlus,
                palette::folder_amber(),
                chrome,
                cx.listener(|this, _, _w, cx| {
                    this.add_project_via_picker(cx);
                    cx.stop_propagation();
                }),
            ))
            .child(rail_util_btn(
                IconKind::RemoteHost,
                rgba(0x22d3eeff),
                chrome,
                cx.listener(|this, _, window, cx| {
                    this.open_add_ssh_modal(window, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(rail_util_btn(
                IconKind::Search,
                chrome.text_secondary,
                chrome,
                cx.listener(|this, _, window, cx| {
                    this.open_quick_switcher(window, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(rail_util_btn(
                IconKind::Sliders,
                chrome.text_secondary,
                chrome,
                cx.listener(|this, _, _w, cx| {
                    this.open_context_menu = None;
                    this.proxy_menu_open = false;
                    this.external_menu_open = false;
                    this.modal = ActiveModal::Settings {
                        tab: SettingsTab::Appearance,
                    };
                    cx.notify();
                    cx.stop_propagation();
                }),
            ));

        div()
            .flex_shrink_0()
            .w(px(48.0))
            .h_full()
            .flex()
            .flex_col()
            .child(top_drag)
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .bg(chrome.rail_bg)
                    .border_r_1()
                    .border_color(chrome.border)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_between()
                    .child(nav_top)
                    .child(nav_bottom),
            )
    }

    /// Live Multi-Agent Parallel Bento Grid (Mission Control) or focused Waiting Inbox.
    pub(crate) fn render_mission_control(
        &self,
        waiting_only: bool,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let all_sessions = self.all_session_infos();

        let running_total = all_sessions
            .iter()
            .filter(|s| s.status == SessionStatus::Running)
            .count();
        let waiting_total = all_sessions
            .iter()
            .filter(|s| s.status == SessionStatus::Attention)
            .count();
        let live_total = all_sessions.iter().filter(|s| s.is_live).count();

        let mut filtered: Vec<SessionInfo> = all_sessions
            .into_iter()
            .filter(|s| {
                if waiting_only {
                    s.status == SessionStatus::Attention
                } else {
                    match self.mission_filter {
                        MissionFilter::Active => {
                            s.is_live
                                || s.status == SessionStatus::Running
                                || s.status == SessionStatus::Attention
                        }
                        MissionFilter::Waiting => s.status == SessionStatus::Attention,
                        MissionFilter::All => true,
                    }
                }
            })
            .collect();

        // Sort: Attention first, then Running, then live Idle, then Stopped
        filtered.sort_by_key(|s| match s.status {
            SessionStatus::Attention => 0,
            SessionStatus::Running => 1,
            SessionStatus::Starting => 2,
            SessionStatus::Idle if s.is_live => 3,
            _ => 4,
        });

        let heading = if waiting_only {
            lang.t("Needs Your Attention", "待处理队列")
        } else {
            lang.t("Mission Control", "并行总览")
        };
        let subtitle = if waiting_only {
            lang.t(
                "Agents waiting for your approval, answer, or next instruction.",
                "正在等待你审批、回复或下发指令的后台 Agent。",
            )
        } else {
            lang.t(
                "Live parallel agent fleet — click any card to jump straight into its terminal.",
                "多 Agent 并行实时画布 — 点击任意卡片直接切入全屏终端。",
            )
        };

        let mut header_right = div().flex().items_center().gap_1p5();
        if !waiting_only {
            header_right = header_right
                .child(mission_filter_pill(
                    lang.t("Active", "运行中"),
                    self.mission_filter == MissionFilter::Active,
                    chrome,
                    cx.listener(|this, _, _w, cx| {
                        this.mission_filter = MissionFilter::Active;
                        cx.notify();
                        cx.stop_propagation();
                    }),
                ))
                .child(mission_filter_pill(
                    lang.t("Waiting", "待处理"),
                    self.mission_filter == MissionFilter::Waiting,
                    chrome,
                    cx.listener(|this, _, _w, cx| {
                        this.mission_filter = MissionFilter::Waiting;
                        cx.notify();
                        cx.stop_propagation();
                    }),
                ))
                .child(mission_filter_pill(
                    lang.t("All", "全部"),
                    self.mission_filter == MissionFilter::All,
                    chrome,
                    cx.listener(|this, _, _w, cx| {
                        this.mission_filter = MissionFilter::All;
                        cx.notify();
                        cx.stop_propagation();
                    }),
                ));
        }

        header_right = header_right.child(
            div()
                .px_2p5()
                .py_1()
                .rounded(px(7.0))
                .bg(chrome.surface)
                .border_1()
                .border_color(chrome.border)
                .cursor_pointer()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(chrome.text_primary)
                .hover(|s| s.bg(chrome.surface_hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _w, cx| {
                        this.view_mode = WorkspaceViewMode::Terminal;
                        cx.notify();
                        cx.stop_propagation();
                    }),
                )
                .child(lang.t("← Terminal", "← 返回终端")),
        );

        let top_bar = div()
            .flex_shrink_0()
            .px_5()
            .py_4()
            .border_b_1()
            .border_color(chrome.border)
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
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
                                    .text_size(px(16.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(chrome.text_primary)
                                    .child(heading),
                            )
                            .when(running_total > 0, |d| {
                                d.child(stat_chip(
                                    if lang.is_zh() {
                                        format!("{running_total} 运行中")
                                    } else {
                                        format!("{running_total} running")
                                    },
                                    palette::status_running(),
                                    rgba(0x22c55e20),
                                ))
                            })
                            .when(waiting_total > 0, |d| {
                                d.child(stat_chip(
                                    if lang.is_zh() {
                                        format!("{waiting_total} 待处理")
                                    } else {
                                        format!("{waiting_total} waiting")
                                    },
                                    palette::diff_amber(),
                                    palette::diff_amber_soft(),
                                ))
                            })
                            .child(stat_chip(
                                if lang.is_zh() {
                                    format!("{live_total} 在线")
                                } else {
                                    format!("{live_total} live")
                                },
                                chrome.text_secondary,
                                chrome.surface,
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(chrome.text_muted)
                            .child(subtitle),
                    ),
            )
            .child(header_right);

        let mut grid_area = div()
            .id("mission-control-bento-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_5();

        if filtered.is_empty() {
            let empty_title = if waiting_only {
                lang.t("All caught up", "全部处理完毕")
            } else {
                lang.t("No matching tasks yet", "暂无匹配的任务")
            };
            let empty_desc = if waiting_only {
                lang.t(
                    "No background agents are waiting for your input right now.",
                    "当前没有后台 Agent 在等待你的输入或审批。",
                )
            } else {
                lang.t(
                    "Start a task in any project or switch the filter to All.",
                    "可在任意项目中新建任务，或切换筛选查看全部历史任务。",
                )
            };
            grid_area = grid_area.child(
                div()
                    .w_full()
                    .py_12()
                    .rounded(px(14.0))
                    .bg(chrome.surface)
                    .border_1()
                    .border_color(chrome.border)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(icon(IconKind::Terminal, 26.0, chrome.accent))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(chrome.text_primary)
                            .child(empty_title),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(chrome.text_muted)
                            .child(empty_desc),
                    )
                    .child(
                        div()
                            .mt_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(waiting_only, |d| {
                                d.child(
                                    div()
                                        .px_3()
                                        .py_1p5()
                                        .rounded(px(8.0))
                                        .bg(chrome.accent_soft)
                                        .border_1()
                                        .border_color(chrome.accent_border)
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(chrome.accent)
                                        .hover(|s| s.bg(chrome.surface_hover))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _w, cx| {
                                                this.view_mode = WorkspaceViewMode::MissionControl;
                                                cx.notify();
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .child(lang.t("View Fleet Grid", "查看全部并行任务")),
                                )
                            })
                            .child(
                                div()
                                    .px_3()
                                    .py_1p5()
                                    .rounded(px(8.0))
                                    .bg(chrome.surface_raised)
                                    .border_1()
                                    .border_color(chrome.border)
                                    .cursor_pointer()
                                    .text_size(px(11.5))
                                    .text_color(chrome.text_primary)
                                    .hover(|s| s.bg(chrome.surface_hover))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _w, cx| {
                                            this.view_mode = WorkspaceViewMode::Terminal;
                                            cx.notify();
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(lang.t("Back to Terminal", "返回终端")),
                            ),
                    ),
            );
        } else {
            let mut grid = div().flex().flex_wrap().gap_3();
            for s in filtered {
                grid = grid.child(self.render_mission_card(&s, chrome, cx));
            }
            grid_area = grid_area.child(grid);
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(chrome.stage_bg)
            .flex()
            .flex_col()
            .child(top_bar)
            .child(grid_area)
    }

    fn render_mission_card(
        &self,
        s: &SessionInfo,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let proj_name = self
            .config
            .projects
            .iter()
            .find(|p| p.id == s.project_id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Workspace".to_string());
        let accent_hex = self
            .config
            .agents
            .iter()
            .find(|a| a.id == s.agent_id)
            .and_then(|a| a.accent_color.as_deref());

        let preview_lines: Vec<String> = self
            .sessions
            .get(&s.id)
            .map(|sess| summarize_terminal_tail(&sess.tail_plain_text(18), 4))
            .unwrap_or_default();

        let (status_lbl, status_fg, status_bg) = match s.status {
            SessionStatus::Attention => (
                lang.t("Needs You", "等你处理"),
                palette::diff_amber(),
                palette::diff_amber_soft(),
            ),
            SessionStatus::Running => (
                lang.t("Working", "运行中"),
                palette::status_running(),
                rgba(0x22c55e22),
            ),
            SessionStatus::Starting => (
                lang.t("Starting", "启动中"),
                palette::status_warn(),
                rgba(0xeab30822),
            ),
            SessionStatus::Idle if s.is_live => (
                lang.t("Ready", "就绪"),
                chrome.text_secondary,
                chrome.surface_raised,
            ),
            _ => (
                lang.t("Sleeping", "待唤醒"),
                chrome.text_muted,
                chrome.surface_raised,
            ),
        };

        let sid_open = s.id.clone();
        let sid_comp = s.id.clone();
        let is_active = self.active_session_id.as_deref() == Some(s.id.as_str());
        let card_border = if s.status == SessionStatus::Attention {
            palette::diff_amber()
        } else if is_active {
            chrome.accent_border
        } else {
            chrome.border
        };

        let mut well = div()
            .w_full()
            .h(px(92.0))
            .p_2p5()
            .rounded(px(10.0))
            .bg(if chrome.is_light {
                rgba(0x111216ff)
            } else {
                chrome.rail_bg
            })
            .border_1()
            .border_color(chrome.border)
            .overflow_hidden()
            .flex()
            .flex_col()
            .justify_between();

        let well_dots = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .pb_1()
            .child(
                div()
                    .w(px(5.0))
                    .h(px(5.0))
                    .rounded_full()
                    .bg(rgba(0xffffff22)),
            )
            .child(
                div()
                    .w(px(5.0))
                    .h(px(5.0))
                    .rounded_full()
                    .bg(rgba(0xffffff22)),
            )
            .child(
                div()
                    .w(px(5.0))
                    .h(px(5.0))
                    .rounded_full()
                    .bg(rgba(0xffffff22)),
            );

        let mut well_body = div()
            .flex()
            .flex_col()
            .justify_end()
            .gap(px(2.0))
            .overflow_hidden();
        if preview_lines.is_empty() {
            well_body = well_body.child(
                div()
                    .font_family(self.font_family.clone())
                    .text_size(px(10.0))
                    .text_color(rgba(0x71717aff))
                    .child(if s.is_live {
                        lang.t("Terminal ready…", "终端已就绪…")
                    } else {
                        lang.t("Click card to wake session…", "点击卡片立即唤醒会话…")
                    }),
            );
        } else {
            for line in preview_lines {
                well_body = well_body.child(
                    div()
                        .font_family(self.font_family.clone())
                        .text_size(px(10.0))
                        .text_color(rgba(0xe4e4e7ff))
                        .truncate()
                        .child(line),
                );
            }
        }
        well = well.child(well_dots).child(well_body);

        let top_accent = match s.status {
            SessionStatus::Attention => Some(palette::diff_amber()),
            SessionStatus::Running => Some(palette::status_running()),
            _ => None,
        };

        div()
            .w(px(336.0))
            .rounded(px(14.0))
            .bg(chrome.surface)
            .border_1()
            .border_color(card_border)
            .shadow_sm()
            .overflow_hidden()
            .cursor_pointer()
            .hover(|st| {
                st.bg(chrome.surface_raised)
                    .border_color(chrome.accent_border)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.view_mode = WorkspaceViewMode::Terminal;
                    this.select_session(&sid_open, window, cx);
                    cx.stop_propagation();
                }),
            )
            .flex()
            .flex_col()
            .when_some(top_accent, |d, col| {
                d.child(div().h(px(2.0)).w_full().bg(col))
            })
            .child(
                div()
                    .p_3p5()
                    .flex()
                    .flex_col()
                    .gap_2p5()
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
                                    .gap_2()
                                    .min_w_0()
                                    .flex_1()
                                    .child(living_agent_glyph(
                                        &s.agent_id,
                                        accent_hex,
                                        s.status.clone(),
                                        self.pulse_tick,
                                        30.0,
                                        is_active,
                                    ))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .min_w_0()
                                            .flex_1()
                                            .child(
                                                div()
                                                    .text_size(px(12.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(chrome.text_primary)
                                                    .truncate()
                                                    .child(s.title.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .text_size(px(10.5))
                                                    .text_color(chrome.text_muted)
                                                    .child(proj_name)
                                                    .when_some(s.git_branch.clone(), |d, br| {
                                                        d.child(format!("· ⎇ {br}"))
                                                    })
                                                    .when(s.worktree_branch.is_some(), |d| {
                                                        d.child(
                                                            div()
                                                                .px_1()
                                                                .rounded(px(3.5))
                                                                .bg(palette::ref_purple_soft())
                                                                .text_size(px(9.0))
                                                                .text_color(palette::ref_purple())
                                                                .child("wt"),
                                                        )
                                                    })
                                                    .when(s.target.is_ssh(), |d| {
                                                        d.child(
                                                            div()
                                                                .px_1()
                                                                .rounded(px(3.5))
                                                                .bg(rgba(0x06b6d422))
                                                                .text_size(px(9.0))
                                                                .text_color(rgba(0x22d3eeff))
                                                                .child("SSH"),
                                                        )
                                                    }),
                                            ),
                                    ),
                            )
                            .child(stat_chip(status_lbl.to_string(), status_fg, status_bg)),
                    )
                    .child(well)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(chrome.text_muted)
                                    .child(s.agent_name.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .px_2()
                                            .py(px(2.5))
                                            .rounded(px(5.0))
                                            .bg(chrome.surface_raised)
                                            .border_1()
                                            .border_color(chrome.border)
                                            .text_size(px(10.0))
                                            .text_color(chrome.text_secondary)
                                            .hover(|st| {
                                                st.bg(chrome.surface_hover)
                                                    .text_color(chrome.text_primary)
                                            })
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, window, cx| {
                                                    this.view_mode = WorkspaceViewMode::Terminal;
                                                    this.select_session(&sid_comp, window, cx);
                                                    this.open_companion_shell_with_command(
                                                        None, window, cx,
                                                    );
                                                    cx.stop_propagation();
                                                }),
                                            )
                                            .child(lang.t("Shell", "副终端")),
                                    )
                                    .child(
                                        div()
                                            .px_2()
                                            .py(px(2.5))
                                            .rounded(px(5.0))
                                            .bg(chrome.accent_soft)
                                            .border_1()
                                            .border_color(chrome.accent_border)
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(chrome.accent)
                                            .child(if s.is_live {
                                                lang.t("Focus →", "切入 →")
                                            } else {
                                                lang.t("Wake →", "唤醒 →")
                                            }),
                                    ),
                            ),
                    ),
            )
    }

    /// Signature Bento Welcome Canvas shown when no active terminal session is selected yet.
    pub(crate) fn render_welcome_bento(
        &self,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let recent_projects: Vec<_> = self.config.projects.iter().take(5).cloned().collect();
        let default_proj_id = recent_projects.first().map(|p| p.id.clone());

        let detected_agents: Vec<_> = self
            .config
            .agents
            .iter()
            .filter(|a| {
                !a.hidden
                    && a.id != "shell"
                    && self
                        .env
                        .detected_agents
                        .iter()
                        .any(|d| d.id == a.id && d.available)
            })
            .take(6)
            .cloned()
            .collect();

        // Card 1: Projects
        let mut proj_card = div()
            .flex_1()
            .min_w(px(240.0))
            .p_4()
            .rounded(px(14.0))
            .bg(chrome.surface)
            .border_1()
            .border_color(chrome.border)
            .shadow_sm()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(chrome.text_muted)
                    .child(lang.t("WORKSPACES", "项目目录")),
            );

        if recent_projects.is_empty() {
            proj_card = proj_card.child(
                div()
                    .py_3()
                    .text_size(px(11.5))
                    .text_color(chrome.text_muted)
                    .child(lang.t(
                        "Add a local folder or Remote SSH host to start running agents.",
                        "添加本地项目目录或远程 SSH 主机即可启动 Agent。",
                    )),
            );
        } else {
            for p in &recent_projects {
                let pid = p.id.clone();
                let is_ssh = p.target.is_ssh();
                proj_card = proj_card.child(
                    div()
                        .h(px(30.0))
                        .px_2()
                        .rounded(px(6.0))
                        .bg(chrome.surface_raised)
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .hover(|s| s.bg(chrome.surface_hover))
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
                                .gap_1p5()
                                .min_w_0()
                                .child(icon(
                                    if is_ssh {
                                        IconKind::RemoteHost
                                    } else {
                                        IconKind::Folder
                                    },
                                    13.0,
                                    if is_ssh {
                                        rgba(0x22d3eeff)
                                    } else {
                                        palette::folder_amber()
                                    },
                                ))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(chrome.text_primary)
                                        .truncate()
                                        .child(p.name.clone()),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(chrome.accent)
                                .child("+"),
                        ),
                );
            }
        }

        proj_card = proj_card.child(
            div()
                .mt_1()
                .flex()
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .flex_1()
                        .py_1p5()
                        .px_2p5()
                        .rounded(px(8.0))
                        .bg(chrome.cta_bg)
                        .shadow_sm()
                        .cursor_pointer()
                        .flex()
                        .justify_center()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(chrome.cta_fg)
                        .hover(|s| s.opacity(0.90))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _w, cx| {
                                this.add_project_via_picker(cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(lang.t("+ Open Folder", "+ 打开目录")),
                )
                .child(
                    div()
                        .py_1p5()
                        .px_2p5()
                        .rounded(px(7.0))
                        .bg(chrome.surface_raised)
                        .border_1()
                        .border_color(chrome.border)
                        .cursor_pointer()
                        .text_size(px(11.0))
                        .text_color(chrome.text_secondary)
                        .hover(|s| s.bg(chrome.surface_hover).text_color(chrome.text_primary))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.open_add_ssh_modal(window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child("SSH"),
                ),
        );

        // Card 2: Detected Agents Matrix
        let mut agents_card = div()
            .flex_1()
            .min_w(px(240.0))
            .p_4()
            .rounded(px(14.0))
            .bg(chrome.surface)
            .border_1()
            .border_color(chrome.border)
            .shadow_sm()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(chrome.text_muted)
                    .child(lang.t("READY AGENTS", "已就绪的 AGENT")),
            );

        let mut agent_chips = div().flex().flex_wrap().gap_2();
        for a in &detected_agents {
            let aid = a.id.clone();
            let pid_opt = default_proj_id.clone();
            agent_chips = agent_chips.child(
                div()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(8.0))
                    .bg(chrome.surface_raised)
                    .border_1()
                    .border_color(chrome.border)
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(chrome.surface_hover)
                            .border_color(chrome.accent_border)
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            if let Some(ref pid) = pid_opt {
                                this.create_task_session(
                                    pid,
                                    &aid,
                                    LaunchMode::ContinueLast,
                                    None,
                                    None,
                                    false,
                                    window,
                                    cx,
                                );
                            } else {
                                this.add_project_via_picker(cx);
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(living_agent_glyph(
                        &a.id,
                        a.accent_color.as_deref(),
                        SessionStatus::Idle,
                        0,
                        24.0,
                        false,
                    ))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(chrome.text_primary)
                            .child(a.name.clone()),
                    ),
            );
        }
        if detected_agents.is_empty() {
            agents_card = agents_card.child(
                div()
                    .text_size(px(11.5))
                    .text_color(chrome.text_muted)
                    .child(lang.t(
                        "Probing installed CLI agents (Claude Code, Codex, agy, Gemini…)",
                        "正在探测本机已安装的 CLI Agent…",
                    )),
            );
        } else {
            agents_card = agents_card.child(agent_chips);
        }

        // Card 3: Precision Shortcuts
        let shortcuts = [
            ("⌘K", lang.t("Quick Switcher", "快速切换项目与任务")),
            ("⌘N", lang.t("New Agent Task", "新建 Agent 任务")),
            ("⌘⇧M", lang.t("Mission Control Grid", "并行总览 Bento 墙")),
            (
                "⌘⇧\\",
                lang.t("Per-Task Companion Shell", "当前任务伴随终端"),
            ),
            ("⌘[ / ⌘]", lang.t("Cycle Tasks", "切换上下任务")),
        ];
        let mut sc_card = div()
            .w_full()
            .p_3p5()
            .rounded(px(14.0))
            .bg(chrome.surface)
            .border_1()
            .border_color(chrome.border)
            .shadow_sm()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3();
        for (k, desc) in shortcuts {
            sc_card = sc_card.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .px_1p5()
                            .py(px(2.0))
                            .rounded(px(4.5))
                            .bg(chrome.surface_raised)
                            .border_1()
                            .border_color(chrome.border_strong)
                            .font_family(self.font_family.clone())
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(chrome.text_primary)
                            .child(k),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(chrome.text_muted)
                            .child(desc),
                    ),
            );
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(chrome.stage_bg)
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                div()
                    .w_full()
                    .max_w(px(740.0))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3p5()
                            .child(
                                div()
                                    .w(px(48.0))
                                    .h(px(48.0))
                                    .rounded(px(14.0))
                                    .bg(rgba(0x111114ff))
                                    .border_1()
                                    .border_color(chrome.border_strong)
                                    .shadow_md()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(20.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgba(0xf8fafcff))
                                            .line_height(px(20.0))
                                            .child(">"),
                                    )
                                    .child(
                                        div()
                                            .w(px(10.0))
                                            .h(px(3.5))
                                            .mt(px(10.0))
                                            .rounded(px(1.5))
                                            .bg(rgba(0x22c55eff)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(22.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(chrome.text_primary)
                                            .child("Breso"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(chrome.text_muted)
                                            .child(lang.t(
                                                "Native 120Hz GPU command deck for parallel CLI coding agents.",
                                                "原生 120Hz GPU 多 Agent 并行终端指挥台。",
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_3()
                            .child(proj_card)
                            .child(agents_card),
                    )
                    .child(sc_card),
            )
    }
}

fn rail_nav_btn(
    kind: IconKind,
    active: bool,
    badge: Option<usize>,
    badge_color: gpui::Rgba,
    chrome: ThemeChrome,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .relative()
        .w(px(34.0))
        .h(px(34.0))
        .rounded(px(9.0))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .bg(if active {
            chrome.accent_soft
        } else {
            rgba(0x00000000)
        })
        .border_1()
        .border_color(if active {
            chrome.accent_border
        } else {
            rgba(0x00000000)
        })
        .hover(|s| {
            s.bg(if active {
                chrome.accent_soft
            } else {
                chrome.surface_hover
            })
        })
        .on_mouse_down(MouseButton::Left, on_click)
        .when(active, |d| {
            d.child(
                div()
                    .absolute()
                    .left(px(-7.0))
                    .top(px(7.0))
                    .bottom(px(7.0))
                    .w(px(3.0))
                    .rounded(px(99.0))
                    .bg(chrome.accent),
            )
        })
        .child(icon(
            kind,
            16.5,
            if active {
                chrome.accent
            } else {
                chrome.text_secondary
            },
        ))
        .when_some(badge, |d, n| {
            let txt = if n > 99 {
                "99+".to_string()
            } else {
                n.to_string()
            };
            d.child(
                div()
                    .absolute()
                    .top(px(-2.0))
                    .right(px(-3.0))
                    .min_w(px(15.0))
                    .h(px(15.0))
                    .px(px(3.5))
                    .rounded(px(99.0))
                    .bg(badge_color)
                    .border_1()
                    .border_color(chrome.rail_bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(8.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgba(0x090b0fff))
                    .child(txt),
            )
        })
}

fn rail_util_btn(
    kind: IconKind,
    fg: gpui::Rgba,
    chrome: ThemeChrome,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .w(px(32.0))
        .h(px(32.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .hover(|s| s.bg(chrome.surface_hover))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(icon(kind, 15.0, fg))
}

fn mission_filter_pill(
    label: &'static str,
    active: bool,
    chrome: ThemeChrome,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .px_2()
        .py_1()
        .rounded(px(7.0))
        .cursor_pointer()
        .bg(if active {
            chrome.accent_soft
        } else {
            rgba(0x00000000)
        })
        .border_1()
        .border_color(if active {
            chrome.accent_border
        } else {
            chrome.border
        })
        .text_size(px(10.5))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(if active {
            chrome.accent
        } else {
            chrome.text_secondary
        })
        .hover(|s| s.bg(chrome.surface_hover))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label)
}

fn stat_chip(label: String, fg: gpui::Rgba, bg: gpui::Rgba) -> impl IntoElement {
    div()
        .px_2()
        .py(px(2.0))
        .rounded(px(99.0))
        .bg(bg)
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizes_terminal_tail_ignoring_blank_lines_and_truncating_long_rows() {
        let raw = "line 1\n\n   \nline 2\nline 3\nline 4\nline 5\n";
        let tail = summarize_terminal_tail(raw, 3);
        assert_eq!(tail, vec!["line 3", "line 4", "line 5"]);

        let long = "x".repeat(120);
        let tail2 = summarize_terminal_tail(&long, 2);
        assert_eq!(tail2.len(), 1);
        assert!(tail2[0].ends_with('…'));
        assert!(tail2[0].chars().count() <= 74);
    }
}
