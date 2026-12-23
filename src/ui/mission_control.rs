use crate::models::{
    AttentionKind, LaunchMode, SessionDigest, SessionInfo, SessionStatus, UiLanguage,
};
use crate::session_manager::now_epoch_ms;
use crate::themes::{self, TerminalTheme};
use crate::ui::icons::{agent_logo, icon, IconKind};
use crate::ui::workspace::{
    ActiveModal, BresoWorkspace, MissionFilter, MissionSort, SettingsTab, WorkspaceViewMode,
};
use crate::ui::{
    agent_badge_colors_with_accent, living_agent_glyph, palette, render_team_kind_tag,
    team_kind_colors, team_kind_from_agent_id, StatusTokens, ThemeChrome,
};
use gpui::{
    div, prelude::*, px, rgba, Context, FontWeight, IntoElement, MouseButton, MouseDownEvent, Rgba,
    Window, WindowControlArea,
};
use std::cmp::Ordering;
use std::collections::HashMap;

fn rgb_parts_to_rgba(r: u8, g: u8, b: u8) -> Rgba {
    rgba(((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | 0xff)
}

/// Compact relative age label (`now`, `3s`, `2m`, `1h`, `2d`).
pub(crate) fn format_age_short(age_ms: u64) -> String {
    if age_ms < 1_000 {
        "now".to_string()
    } else if age_ms < 60_000 {
        format!("{}s", age_ms / 1_000)
    } else if age_ms < 3_600_000 {
        format!("{}m", age_ms / 60_000)
    } else if age_ms < 86_400_000 {
        format!("{}h", age_ms / 3_600_000)
    } else {
        format!("{}d", age_ms / 86_400_000)
    }
}

/// Shared Mission Control / Waiting Inbox filtering (stable project/task ordering preserved).
pub(crate) fn filter_mission_sessions(
    all_sessions: Vec<SessionInfo>,
    filter: MissionFilter,
    waiting_only: bool,
) -> Vec<SessionInfo> {
    all_sessions
        .into_iter()
        .filter(|s| {
            if waiting_only {
                s.status == SessionStatus::Attention
            } else {
                match filter {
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
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MissionSectionKind {
    NeedsYou,
    Working,
    Ready,
    Sleeping,
}

impl MissionSectionKind {
    fn from_session(s: &SessionInfo) -> Self {
        match s.status {
            SessionStatus::Attention => Self::NeedsYou,
            SessionStatus::Running | SessionStatus::Starting => Self::Working,
            SessionStatus::Idle if s.is_live => Self::Ready,
            _ => Self::Sleeping,
        }
    }

    fn rank(self) -> u8 {
        match self {
            Self::NeedsYou => 0,
            Self::Working => 1,
            Self::Ready => 2,
            Self::Sleeping => 3,
        }
    }
}

/// One visual group on the Mission Control wall: a status lane or a project lane.
#[derive(Clone, Debug)]
pub(crate) enum MissionBoardSection {
    Status {
        kind: MissionSectionKind,
        sessions: Vec<SessionInfo>,
    },
    Project {
        project_name: String,
        sessions: Vec<SessionInfo>,
    },
}

impl MissionBoardSection {
    pub(crate) fn into_sessions(self) -> Vec<SessionInfo> {
        match self {
            Self::Status { sessions, .. } | Self::Project { sessions, .. } => sessions,
        }
    }
}

fn stable_cmp(a: &SessionInfo, b: &SessionInfo) -> Ordering {
    a.created_at
        .cmp(&b.created_at)
        .then_with(|| a.id.cmp(&b.id))
}

fn attention_kind_rank(kind: Option<AttentionKind>) -> u8 {
    match kind {
        Some(AttentionKind::Approval) => 0,
        Some(AttentionKind::TurnFinished) => 1,
        _ => 2,
    }
}

fn compare_attention(
    a: &SessionInfo,
    b: &SessionInfo,
    digests: &HashMap<String, SessionDigest>,
) -> Ordering {
    let da = digests.get(&a.id);
    let db = digests.get(&b.id);
    attention_kind_rank(da.and_then(|d| d.attention_kind))
        .cmp(&attention_kind_rank(db.and_then(|d| d.attention_kind)))
        .then_with(|| {
            let sa = da.map(|d| d.status_since_ms).unwrap_or(u64::MAX);
            let sb = db.map(|d| d.status_since_ms).unwrap_or(u64::MAX);
            sa.cmp(&sb)
        })
}

fn working_rank(s: &SessionInfo) -> u8 {
    if s.status == SessionStatus::Running {
        0
    } else {
        1
    }
}

fn sort_mission_group(
    sessions: &mut [SessionInfo],
    digests: &HashMap<String, SessionDigest>,
    kind: MissionSectionKind,
) {
    sessions.sort_by(|a, b| {
        let primary = match kind {
            MissionSectionKind::NeedsYou => compare_attention(a, b, digests),
            MissionSectionKind::Working => working_rank(a).cmp(&working_rank(b)),
            MissionSectionKind::Ready | MissionSectionKind::Sleeping => Ordering::Equal,
        };
        primary.then_with(|| stable_cmp(a, b))
    });
}

/// Build the grouped Mission Control board in rendered order.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_mission_board(
    all_sessions: Vec<SessionInfo>,
    digests: &HashMap<String, SessionDigest>,
    filter: MissionFilter,
    waiting_only: bool,
    sort: MissionSort,
    project_order: &[String],
    project_names: &HashMap<String, String>,
) -> Vec<MissionBoardSection> {
    let filtered = filter_mission_sessions(all_sessions, filter, waiting_only);
    // Waiting Inbox and the "Waiting" filter are explicit triage views: one priority queue
    // (approval before finished turns, oldest waiting first) regardless of the grid grouping.
    if waiting_only || filter == MissionFilter::Waiting {
        let mut sessions = filtered;
        if sessions.is_empty() {
            return Vec::new();
        }
        sort_mission_group(&mut sessions, digests, MissionSectionKind::NeedsYou);
        return vec![MissionBoardSection::Status {
            kind: MissionSectionKind::NeedsYou,
            sessions,
        }];
    }
    if filtered.is_empty() {
        return Vec::new();
    }
    if sort == MissionSort::Project {
        let mut by_project: HashMap<String, Vec<SessionInfo>> = HashMap::new();
        for s in filtered {
            by_project.entry(s.project_id.clone()).or_default().push(s);
        }
        // Project lanes are the default, steady cockpit: project order follows the configured
        // project order (unknown projects appended alphabetically) and tasks stay in creation
        // order. Status changes update a card in place and never move it.
        let mut ordered: Vec<String> = Vec::new();
        for pid in project_order {
            if by_project.contains_key(pid) && !ordered.contains(pid) {
                ordered.push(pid.clone());
            }
        }
        let mut rest: Vec<String> = by_project
            .keys()
            .filter(|pid| !ordered.contains(*pid))
            .cloned()
            .collect();
        rest.sort();
        ordered.extend(rest);
        let mut sections = Vec::new();
        for pid in ordered {
            let Some(mut sessions) = by_project.remove(&pid) else {
                continue;
            };
            sessions.sort_by(stable_cmp);
            let name = project_names
                .get(&pid)
                .cloned()
                .unwrap_or_else(|| pid.clone());
            sections.push(MissionBoardSection::Project {
                project_name: name,
                sessions,
            });
        }
        return sections;
    }
    let mut buckets: [Vec<SessionInfo>; 4] = Default::default();
    for s in filtered {
        let kind = MissionSectionKind::from_session(&s);
        buckets[kind.rank() as usize].push(s);
    }
    let mut sections = Vec::new();
    for (idx, kind) in [
        MissionSectionKind::NeedsYou,
        MissionSectionKind::Working,
        MissionSectionKind::Ready,
        MissionSectionKind::Sleeping,
    ]
    .into_iter()
    .enumerate()
    {
        let mut sessions = std::mem::take(&mut buckets[idx]);
        if sessions.is_empty() {
            continue;
        }
        sort_mission_group(&mut sessions, digests, kind);
        sections.push(MissionBoardSection::Status { kind, sessions });
    }
    sections
}

pub(crate) const MISSION_CARD_GAP: f32 = 12.0;

/// Responsive card columns for the available width inside a section lane.
pub(crate) fn mission_grid_columns(inner_width: f32) -> usize {
    const MIN_CARD_WIDTH: f32 = 260.0;
    let usable = (inner_width + MISSION_CARD_GAP).max(0.0);
    ((usable / (MIN_CARD_WIDTH + MISSION_CARD_GAP)).floor() as usize).clamp(1, 4)
}

pub(crate) fn mission_card_width(inner_width: f32, cols: usize) -> f32 {
    let cols = cols.max(1) as f32;
    ((inner_width - MISSION_CARD_GAP * (cols - 1.0)) / cols)
        .floor()
        .max(0.0)
}

pub(crate) fn status_label(
    lang: UiLanguage,
    status: &SessionStatus,
    attention_kind: Option<AttentionKind>,
) -> &'static str {
    match status {
        SessionStatus::Attention => match attention_kind {
            Some(AttentionKind::Approval) => lang.t("Needs Approval", "等你确认"),
            Some(AttentionKind::TurnFinished) => lang.t("Turn Finished", "已完成一轮"),
            _ => lang.t("Needs You", "等你处理"),
        },
        SessionStatus::Running => lang.t("Working", "运行中"),
        SessionStatus::Starting => lang.t("Starting", "启动中"),
        SessionStatus::Idle => lang.t("Ready", "就绪"),
        SessionStatus::Stopped => lang.t("Sleeping", "待唤醒"),
        SessionStatus::Exited => lang.t("Exited", "已退出"),
    }
}

pub(crate) fn agent_colors(agent_id: &str, accent_hex: Option<&str>) -> (Rgba, Rgba) {
    agent_badge_colors_with_accent(agent_id, accent_hex)
}

/// Darken bright brand hues on light skins so agent pills and labels stay readable.
fn readable_agent_fg(fg: Rgba, chrome: ThemeChrome) -> Rgba {
    if chrome.is_light {
        Rgba {
            r: fg.r * 0.62,
            g: fg.g * 0.62,
            b: fg.b * 0.68,
            a: 1.0,
        }
    } else {
        fg
    }
}

fn mix_color(a: Rgba, b: Rgba, t: f32) -> Rgba {
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: 1.0,
    }
}

/// Sober agent accent: brand hue is kept for fast recognition but desaturated on dark skins so
/// it reads as a precise terminal signal instead of a bright badge fill.
pub(crate) fn softened_agent_color(fg: Rgba, chrome: ThemeChrome) -> Rgba {
    let base = readable_agent_fg(fg, chrome);
    if chrome.is_light {
        base
    } else {
        mix_color(base, chrome.text_secondary, 0.28)
    }
}

pub(crate) fn lighten_color(c: Rgba, amount: f32) -> Rgba {
    Rgba {
        r: c.r + (1.0 - c.r) * amount,
        g: c.g + (1.0 - c.g) * amount,
        b: c.b + (1.0 - c.b) * amount,
        a: 1.0,
    }
}

fn relative_luma(c: Rgba) -> f32 {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}

/// Pick a readable marker color and a whisper-quiet highlight tint for a line drawn on the
/// terminal preview well.
pub(crate) fn preview_highlight(
    status: &SessionStatus,
    agent_fg: Rgba,
    tokens: StatusTokens,
    well_bg: Rgba,
) -> (Rgba, Rgba) {
    let well_dark = relative_luma(well_bg) < 0.5;
    let (base, bright) = match status {
        SessionStatus::Attention => (tokens.attention, rgba(0xfbbf24ff)),
        SessionStatus::Running => (tokens.running, rgba(0x34d399ff)),
        SessionStatus::Starting => (tokens.starting, rgba(0x38bdf8ff)),
        SessionStatus::Idle => (agent_fg, lighten_color(agent_fg, 0.32)),
        _ => (tokens.stopped, lighten_color(agent_fg, 0.32)),
    };
    let marker = if well_dark { bright } else { base };
    (marker.alpha(0.12), marker)
}

/// Minimal **Agent Sigil**: a crisp square terminal badge carrying only the agent's geometric
/// totem glyph, a hairline border and a single corner tell when attention is needed. No mascot
/// face, no motion: identity is emoji-free, scanner-friendly and matched to Breso's geek desk-tool
/// positioning.
pub(crate) fn render_agent_sigil(
    agent_id: &str,
    accent_hex: Option<&str>,
    status: &SessionStatus,
    is_live: bool,
    size: f32,
    chrome: ThemeChrome,
    tokens: StatusTokens,
) -> impl IntoElement {
    let (fg, _) = agent_colors(agent_id, accent_hex);
    let accent = softened_agent_color(fg, chrome);
    let (glyph, border, bg) = match status {
        SessionStatus::Attention => (accent, tokens.attention.alpha(0.75), chrome.surface_raised),
        SessionStatus::Running => (accent, accent.alpha(0.55), chrome.surface_raised),
        SessionStatus::Starting => (accent, tokens.starting.alpha(0.45), chrome.surface_raised),
        SessionStatus::Idle if is_live => (
            accent.alpha(0.82),
            accent.alpha(0.26),
            chrome.surface_raised,
        ),
        _ => (
            accent.alpha(0.38),
            chrome.border,
            chrome.surface.alpha(0.55),
        ),
    };
    let glyph_size = (size * 0.56).max(10.0);
    div()
        .relative()
        .flex_shrink_0()
        .w(px(size))
        .h(px(size))
        .rounded(px(8.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .flex()
        .items_center()
        .justify_center()
        .child(agent_logo(agent_id, glyph_size, glyph))
        .when(*status == SessionStatus::Attention, |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(-3.0))
                    .right(px(-3.0))
                    .w(px(7.0))
                    .h(px(7.0))
                    .rounded_full()
                    .bg(tokens.attention)
                    .border_1()
                    .border_color(chrome.surface),
            )
        })
}

/// Inline agent tag: totem glyph + monospace name in the softened agent hue. No filled pill.
pub(crate) fn render_agent_pill(
    agent_id: &str,
    accent_hex: Option<&str>,
    agent_name: &str,
    font_family: &str,
    chrome: ThemeChrome,
) -> impl IntoElement {
    let (fg, _) = agent_colors(agent_id, accent_hex);
    let fg = softened_agent_color(fg, chrome);
    div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .child(agent_logo(agent_id, 12.0, fg))
        .child(
            div()
                .font_family(font_family.to_string())
                .text_size(px(9.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg)
                .child(agent_name.to_string()),
        )
}

/// Static monospace status token: tiny square dot + label, no filled pill and no animation.
/// Only Attention uses a saturated semantic color; everything else stays quiet grey.
pub(crate) fn render_status_chip(
    label: &str,
    status: &SessionStatus,
    is_live: bool,
    font_family: &str,
    chrome: ThemeChrome,
    tokens: StatusTokens,
) -> impl IntoElement {
    let (fg, dot, weight) = match status {
        SessionStatus::Attention => (tokens.attention, tokens.attention, FontWeight::SEMIBOLD),
        SessionStatus::Running => (chrome.text_secondary, tokens.running, FontWeight::SEMIBOLD),
        SessionStatus::Starting => (chrome.text_secondary, tokens.starting, FontWeight::MEDIUM),
        SessionStatus::Idle if is_live => {
            (chrome.text_secondary, chrome.text_muted, FontWeight::MEDIUM)
        }
        _ => (chrome.text_muted, tokens.stopped, FontWeight::MEDIUM),
    };
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(5.0))
        .child(
            div()
                .w(px(5.0))
                .h(px(5.0))
                .rounded(px(1.0))
                .bg(dot.alpha(0.95)),
        )
        .child(
            div()
                .font_family(font_family.to_string())
                .text_size(px(9.5))
                .font_weight(weight)
                .text_color(fg)
                .child(label.to_string()),
        )
}

/// Terminal preview well that highlights the newest output line with a marker.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_preview_well(
    rows: Vec<Vec<(String, Rgba)>>,
    well_bg: Rgba,
    font_family: &str,
    empty_text: String,
    highlight_bg: Rgba,
    marker_color: Rgba,
    chrome: ThemeChrome,
    height: f32,
    font_size: f32,
) -> impl IntoElement {
    let last_idx = rows.len().saturating_sub(1);
    let mut body = div()
        .flex()
        .flex_col()
        .justify_end()
        .gap(px(2.0))
        .overflow_hidden();
    if rows.is_empty() {
        body = body.child(
            div()
                .font_family(font_family.to_string())
                .text_size(px(font_size))
                .text_color(chrome.text_muted)
                .child(empty_text),
        );
    } else {
        for (idx, spans) in rows.iter().enumerate() {
            let is_last = idx == last_idx;
            let mut row = div()
                .flex()
                .items_center()
                .w_full()
                .overflow_hidden()
                .when(is_last, |r| {
                    r.bg(highlight_bg).rounded(px(3.0)).px(px(3.0)).py(px(1.0))
                });
            if is_last {
                row = row.child(
                    div()
                        .flex_shrink_0()
                        .mr(px(4.0))
                        .font_family(font_family.to_string())
                        .text_size(px(font_size))
                        .font_weight(FontWeight::BOLD)
                        .text_color(marker_color)
                        .child("▸"),
                );
            }
            for (text, color) in spans {
                row = row.child(
                    div()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .font_family(font_family.to_string())
                        .text_size(px(font_size))
                        .line_height(px(font_size + 3.0))
                        .text_color(*color)
                        .child(text.clone()),
                );
            }
            body = body.child(row);
        }
    }
    div()
        .w_full()
        .h(px(height))
        .p(px(9.0))
        .rounded(px(8.0))
        .bg(well_bg)
        .border_1()
        .border_color(chrome.border)
        .overflow_hidden()
        .flex()
        .flex_col()
        .justify_end()
        .child(body)
}

/// Lane header shared by Mission Control sections (and the demo): a tiny status square, a
/// monospace title with zero-padded count, a hairline rule and a quiet right-aligned caption.
pub(crate) fn render_section_header(
    accent: Rgba,
    title: String,
    count: usize,
    desc: String,
    font_family: &str,
    chrome: ThemeChrome,
) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .flex_shrink_0()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(1.5))
                .bg(accent.alpha(0.85)),
        )
        .child(
            div()
                .flex_shrink_0()
                .font_family(font_family.to_string())
                .text_size(px(10.5))
                .font_weight(FontWeight::BOLD)
                .text_color(chrome.text_primary)
                .child(title),
        )
        .child(
            div()
                .flex_shrink_0()
                .font_family(font_family.to_string())
                .text_size(px(9.5))
                .text_color(chrome.text_muted)
                .child(format!("{count:02}")),
        )
        .child(div().flex_1().min_w(px(8.0)).h(px(1.0)).bg(chrome.border))
        .when(!desc.is_empty(), |d| {
            d.child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(font_family.to_string())
                    .text_size(px(9.0))
                    .text_color(chrome.text_muted)
                    .child(desc),
            )
        })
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

        // Unified 3-item Left Rail navigation: Terminal (`>_`), Mission Control Grid, Waiting Inbox
        // All 3 share identical 34x34 geometry, 16.5px GPU vector strokes, spacing, and active indicator.
        let nav_top = div()
            .flex()
            .flex_col()
            .items_center()
            .gap_1p5()
            .pt_2p5()
            .child(rail_nav_btn(
                IconKind::Terminal,
                mode == WorkspaceViewMode::Terminal,
                None,
                chrome.accent,
                chrome,
                cx.listener(|this, _, window, cx| {
                    this.switch_view_mode(WorkspaceViewMode::Terminal, window, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(rail_nav_btn(
                IconKind::BentoGrid,
                mode == WorkspaceViewMode::MissionControl,
                (running_count > 0).then_some(running_count),
                palette::status_running(),
                chrome,
                cx.listener(|this, _, window, cx| {
                    let next = if this.view_mode == WorkspaceViewMode::MissionControl {
                        WorkspaceViewMode::Terminal
                    } else {
                        WorkspaceViewMode::MissionControl
                    };
                    this.switch_view_mode(next, window, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(rail_nav_btn(
                IconKind::Inbox,
                mode == WorkspaceViewMode::WaitingInbox,
                (waiting_count > 0).then_some(waiting_count),
                palette::diff_amber(),
                chrome,
                cx.listener(|this, _, window, cx| {
                    let next = if this.view_mode == WorkspaceViewMode::WaitingInbox {
                        WorkspaceViewMode::Terminal
                    } else {
                        WorkspaceViewMode::WaitingInbox
                    };
                    this.switch_view_mode(next, window, cx);
                    cx.stop_propagation();
                }),
            ));

        // Clean single global utility at bottom: Settings (⌘,).
        // Add Folder / Remote SSH live directly on the Sidebar PROJECTS bar; Search lives on Topbar (⌘F) & ⌘K.
        let nav_bottom = div()
            .flex()
            .flex_col()
            .items_center()
            .gap_1p5()
            .pb_2p5()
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
        stage_width: f32,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let mono = self.font_family.as_str();
        let all_sessions = self.all_session_infos();
        let board = self.mission_board();
        let digests = self.sessions.digests(None);
        let now_ms = now_epoch_ms();
        let term_theme = self.resolved_theme();
        let status_tokens = chrome.status_tokens();

        let peek_session = self
            .peek_session_id
            .as_deref()
            .and_then(|id| all_sessions.iter().find(|s| s.id == id).cloned());

        let running_total = all_sessions
            .iter()
            .filter(|s| s.status == SessionStatus::Running)
            .count();
        let waiting_total = all_sessions
            .iter()
            .filter(|s| s.status == SessionStatus::Attention)
            .count();
        let ready_total = all_sessions
            .iter()
            .filter(|s| s.is_live && s.status == SessionStatus::Idle)
            .count();
        let sleeping_total = all_sessions
            .iter()
            .filter(|s| {
                !matches!(
                    s.status,
                    SessionStatus::Attention | SessionStatus::Running | SessionStatus::Starting
                ) && !(s.is_live && s.status == SessionStatus::Idle)
            })
            .count();
        let heading = if waiting_only {
            lang.t("Needs Your Attention", "待处理队列")
        } else {
            lang.t("Mission Control", "并行总览")
        };
        let mut controls_row = div().flex().flex_wrap().items_center().gap_1p5().w_full();
        if !waiting_only {
            controls_row = controls_row
                .child(mission_filter_pill(
                    lang.t("Active", "活跃"),
                    self.mission_filter == MissionFilter::Active,
                    mono,
                    chrome,
                    cx.listener(|this, _, _w, cx| {
                        this.mission_filter = MissionFilter::Active;
                        this.ensure_mission_focus_visible(cx);
                        cx.notify();
                        cx.stop_propagation();
                    }),
                ))
                .child(mission_filter_pill(
                    lang.t("Waiting", "待处理"),
                    self.mission_filter == MissionFilter::Waiting,
                    mono,
                    chrome,
                    cx.listener(|this, _, _w, cx| {
                        this.mission_filter = MissionFilter::Waiting;
                        this.ensure_mission_focus_visible(cx);
                        cx.notify();
                        cx.stop_propagation();
                    }),
                ))
                .child(mission_filter_pill(
                    lang.t("All", "全部"),
                    self.mission_filter == MissionFilter::All,
                    mono,
                    chrome,
                    cx.listener(|this, _, _w, cx| {
                        this.mission_filter = MissionFilter::All;
                        this.ensure_mission_focus_visible(cx);
                        cx.notify();
                        cx.stop_propagation();
                    }),
                ))
                .when(self.mission_filter != MissionFilter::Waiting, |d| {
                    d.child(div().w(px(1.0)).h(px(13.0)).bg(chrome.border).mx(px(2.0)))
                        .child(mission_filter_pill(
                            lang.t("By project", "按项目"),
                            self.mission_sort == MissionSort::Project,
                            mono,
                            chrome,
                            cx.listener(|this, _, _w, cx| {
                                this.mission_sort = MissionSort::Project;
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        ))
                        .child(mission_filter_pill(
                            lang.t("By status", "按状态"),
                            self.mission_sort == MissionSort::Status,
                            mono,
                            chrome,
                            cx.listener(|this, _, _w, cx| {
                                this.mission_sort = MissionSort::Status;
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        ))
                });
        }

        let selected_count = self.mission_selected_ids.len();
        if selected_count > 0 {
            controls_row = controls_row
                .child(
                    div()
                        .px_2()
                        .py(px(3.0))
                        .rounded(px(5.0))
                        .border_1()
                        .border_color(chrome.accent_border)
                        .font_family(mono.to_string())
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(chrome.accent)
                        .child(if lang.is_zh() {
                            format!("已选 {selected_count}")
                        } else {
                            format!("{selected_count} selected")
                        }),
                )
                .child(
                    div()
                        .px_2p5()
                        .py(px(3.0))
                        .rounded(px(5.0))
                        .bg(chrome.accent)
                        .cursor_pointer()
                        .font_family(mono.to_string())
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(chrome.accent_fg)
                        .hover(|st| st.opacity(0.88))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.open_broadcast_modal(window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(lang.t("Broadcast…", "广播…")),
                )
                .child(
                    div()
                        .px_1p5()
                        .py(px(3.0))
                        .rounded(px(5.0))
                        .cursor_pointer()
                        .font_family(mono.to_string())
                        .text_size(px(10.0))
                        .text_color(chrome.text_muted)
                        .hover(|st| st.bg(chrome.surface_hover).text_color(chrome.text_primary))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.mission_selected_ids.clear();
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        )
                        .child(lang.t("Clear", "清空")),
                );
        }

        // Four compact stat tiles summarize the fleet; Needs You / Working filter it.
        let needs_active = waiting_only || self.mission_filter == MissionFilter::Waiting;
        let working_active = !waiting_only && self.mission_filter == MissionFilter::Active;

        let needs_tile = stat_tile(
            lang.t("NEEDS YOU", "待你处理").to_string(),
            waiting_total,
            if waiting_total > 0 {
                status_tokens.attention
            } else {
                chrome.text_muted
            },
            needs_active,
            true,
            mono,
            chrome,
            cx.listener(|this, _, window, cx| {
                if this.view_mode != WorkspaceViewMode::MissionControl
                    && this.view_mode != WorkspaceViewMode::WaitingInbox
                {
                    this.switch_view_mode(WorkspaceViewMode::MissionControl, window, cx);
                }
                this.mission_filter = MissionFilter::Waiting;
                this.ensure_mission_focus_visible(cx);
                cx.notify();
                cx.stop_propagation();
            }),
        );
        let working_tile = stat_tile(
            lang.t("WORKING", "运行中").to_string(),
            running_total,
            if running_total > 0 {
                status_tokens.running
            } else {
                chrome.text_muted
            },
            working_active,
            true,
            mono,
            chrome,
            cx.listener(|this, _, window, cx| {
                if this.view_mode == WorkspaceViewMode::WaitingInbox {
                    this.switch_view_mode(WorkspaceViewMode::MissionControl, window, cx);
                }
                this.mission_filter = MissionFilter::Active;
                this.ensure_mission_focus_visible(cx);
                cx.notify();
                cx.stop_propagation();
            }),
        );
        let ready_tile = stat_tile(
            lang.t("READY", "就绪").to_string(),
            ready_total,
            if ready_total > 0 {
                chrome.text_secondary
            } else {
                chrome.text_muted
            },
            false,
            false,
            mono,
            chrome,
            |_, _, _| {},
        );
        let sleeping_tile = stat_tile(
            lang.t("SLEEPING", "待唤醒").to_string(),
            sleeping_total,
            if sleeping_total > 0 {
                chrome.text_secondary
            } else {
                chrome.text_muted
            },
            false,
            false,
            mono,
            chrome,
            |_, _, _| {},
        );

        let back_btn = div()
            .flex_shrink_0()
            .px_2()
            .py(px(3.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(chrome.border)
            .cursor_pointer()
            .font_family(mono.to_string())
            .text_size(px(9.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(chrome.text_secondary)
            .hover(|s| s.bg(chrome.surface_hover).text_color(chrome.text_primary))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.switch_view_mode(WorkspaceViewMode::Terminal, window, cx);
                    cx.stop_propagation();
                }),
            )
            .child(lang.t("← Terminal", "← 返回终端"));

        let title_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .w_full()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .font_family(mono.to_string())
                            .text_size(px(13.0))
                            .text_color(chrome.text_muted)
                            .child("▸"),
                    )
                    .child(
                        div()
                            .text_size(px(16.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(chrome.text_primary)
                            .child(heading),
                    ),
            )
            .child(back_btn);

        let top_bar = div()
            .flex_shrink_0()
            .px_4()
            .pt_3()
            .pb_2p5()
            .border_b_1()
            .border_color(chrome.border)
            .flex()
            .flex_col()
            .gap_2()
            .child(title_row)
            .child(controls_row)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1p5()
                    .w_full()
                    .child(needs_tile)
                    .child(working_tile)
                    .child(ready_tile)
                    .child(sleeping_tile),
            );

        let section_inner = (stage_width - 32.0).max(0.0);
        let cols = mission_grid_columns(section_inner);
        let card_w = mission_card_width(section_inner, cols);

        let mut scroll = div()
            .id("mission-control-bento-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_4();

        if board.is_empty() {
            let empty_title = if waiting_only {
                lang.t("All caught up", "全部处理完毕")
            } else {
                lang.t("No matching tasks yet", "暂无匹配的任务")
            };
            scroll = scroll.child(
                div()
                    .flex_shrink_0()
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
                                            cx.listener(|this, _, window, cx| {
                                                this.switch_view_mode(
                                                    WorkspaceViewMode::MissionControl,
                                                    window,
                                                    cx,
                                                );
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
                                        cx.listener(|this, _, window, cx| {
                                            this.switch_view_mode(
                                                WorkspaceViewMode::Terminal,
                                                window,
                                                cx,
                                            );
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(lang.t("Back to Terminal", "返回终端")),
                            ),
                    ),
            );
        } else {
            for section in &board {
                let (accent, title, desc, sessions) = match section {
                    MissionBoardSection::Status { kind, sessions } => {
                        let (accent, title, desc) = match kind {
                            MissionSectionKind::NeedsYou => (
                                status_tokens.attention,
                                lang.t("NEEDS YOU", "待你处理").to_string(),
                                String::new(),
                            ),
                            MissionSectionKind::Working => (
                                status_tokens.running,
                                lang.t("WORKING", "运行中").to_string(),
                                String::new(),
                            ),
                            MissionSectionKind::Ready => (
                                status_tokens.idle,
                                lang.t("READY", "就绪").to_string(),
                                String::new(),
                            ),
                            MissionSectionKind::Sleeping => (
                                status_tokens.stopped,
                                lang.t("SLEEPING", "待唤醒").to_string(),
                                String::new(),
                            ),
                        };
                        (accent, title, desc, sessions.as_slice())
                    }
                    MissionBoardSection::Project {
                        project_name,
                        sessions,
                        ..
                    } => {
                        let waiting = sessions
                            .iter()
                            .filter(|s| s.status == SessionStatus::Attention)
                            .count();
                        let running = sessions
                            .iter()
                            .filter(|s| s.status == SessionStatus::Running)
                            .count();
                        let starting = sessions
                            .iter()
                            .filter(|s| s.status == SessionStatus::Starting)
                            .count();
                        let ready = sessions
                            .iter()
                            .filter(|s| s.is_live && s.status == SessionStatus::Idle)
                            .count();
                        let mut parts: Vec<String> = Vec::new();
                        if waiting > 0 {
                            parts.push(if lang.is_zh() {
                                format!("{waiting} 待处理")
                            } else {
                                format!("{waiting} waiting")
                            });
                        }
                        if running > 0 {
                            parts.push(if lang.is_zh() {
                                format!("{running} 运行中")
                            } else {
                                format!("{running} running")
                            });
                        }
                        if starting > 0 {
                            parts.push(if lang.is_zh() {
                                format!("{starting} 启动中")
                            } else {
                                format!("{starting} starting")
                            });
                        }
                        if ready > 0 {
                            parts.push(if lang.is_zh() {
                                format!("{ready} 就绪")
                            } else {
                                format!("{ready} ready")
                            });
                        }
                        if parts.is_empty() {
                            parts.push(lang.t("sleeping", "待唤醒").to_string());
                        }
                        let accent = if waiting > 0 {
                            status_tokens.attention
                        } else if running > 0 {
                            status_tokens.running
                        } else if starting > 0 {
                            status_tokens.starting
                        } else {
                            chrome.text_muted
                        };
                        (
                            accent,
                            project_name.clone(),
                            parts.join(" · "),
                            sessions.as_slice(),
                        )
                    }
                };
                let count = sessions.len();
                let mut grid = div().flex().flex_wrap().gap(px(MISSION_CARD_GAP));
                for s in sessions {
                    grid = grid.child(self.render_mission_card(
                        s,
                        digests.get(&s.id),
                        now_ms,
                        &term_theme,
                        chrome,
                        card_w,
                        cx,
                    ));
                }
                scroll = scroll.child(
                    div()
                        .flex_shrink_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap_2p5()
                        .child(render_section_header(
                            accent, title, count, desc, mono, chrome,
                        ))
                        .child(grid),
                );
            }
        }

        let mut container = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(chrome.stage_bg)
            .flex()
            .flex_col()
            .child(top_bar)
            .child(scroll);
        if let Some(ps) = peek_session {
            let digest = self
                .sessions
                .get(&ps.id)
                .map(|sess| sess.digest())
                .or_else(|| digests.get(&ps.id).cloned());
            container = container.child(self.render_peek_overlay(
                &ps,
                digest.as_ref(),
                now_ms,
                &term_theme,
                chrome,
                cx,
            ));
        }
        container
    }

    fn render_peek_overlay(
        &self,
        s: &SessionInfo,
        digest: Option<&SessionDigest>,
        now_ms: u64,
        term_theme: &TerminalTheme,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let mono = self.font_family.as_str();
        let tokens = chrome.status_tokens();
        let attention_kind = digest.and_then(|d| d.attention_kind);
        let status_lbl = status_label(lang, &s.status, attention_kind);
        let accent_hex = self
            .config
            .agents
            .iter()
            .find(|a| a.id == s.agent_id)
            .and_then(|a| a.accent_color.as_deref());
        let (agent_fg, _) = agent_colors(&s.agent_id, accent_hex);
        let agent_surface = softened_agent_color(agent_fg, chrome);
        let proj_name = self
            .config
            .projects
            .iter()
            .find(|p| p.id == s.project_id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Workspace".to_string());
        let rows = self.styled_preview_rows(&s.id, term_theme, 36, 94, 12);
        let well_bg = rgb_parts_to_rgba(term_theme.bg.r, term_theme.bg.g, term_theme.bg.b);
        let sid_enter = s.id.clone();
        let sid_dismiss = s.id.clone();
        let age_label = digest
            .and_then(|d| d.last_output_at_ms)
            .map(|ts| {
                format!(
                    "{} {}",
                    lang.t("out", "输出"),
                    format_age_short(now_ms.saturating_sub(ts))
                )
            })
            .unwrap_or_default();
        let (highlight_bg, marker_color) = preview_highlight(&s.status, agent_fg, tokens, well_bg);
        let well = render_preview_well(
            rows,
            well_bg,
            &self.font_family,
            lang.t("no output", "暂无输出").to_string(),
            highlight_bg,
            marker_color,
            chrome,
            232.0,
            10.5,
        );

        div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h_full()
            .occlude()
            .p_3()
            .bg(rgba(0x050508cc))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.peek_session_id = None;
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .max_w(px(760.0))
                    .rounded(px(10.0))
                    .bg(chrome.surface)
                    .border_1()
                    .border_color(if s.status == SessionStatus::Attention {
                        tokens.attention.alpha(0.45)
                    } else {
                        chrome.border_strong
                    })
                    .shadow_md()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(4.0))
                            .bottom(px(0.0))
                            .left(px(0.0))
                            .w(px(2.0))
                            .bg(agent_surface.alpha(0.75)),
                    )
                    .child(
                        div()
                            .px_4()
                            .pl_5()
                            .py_3p5()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .border_b_1()
                            .border_color(chrome.border)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .min_w_0()
                                    .flex_1()
                                    .child(render_agent_sigil(
                                        &s.agent_id,
                                        accent_hex,
                                        &s.status,
                                        s.is_live,
                                        36.0,
                                        chrome,
                                        tokens,
                                    ))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .min_w_0()
                                            .flex_1()
                                            .child(
                                                div()
                                                    .text_size(px(14.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(chrome.text_primary)
                                                    .truncate()
                                                    .child(s.title.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .child(render_agent_pill(
                                                        &s.agent_id,
                                                        accent_hex,
                                                        &s.agent_name,
                                                        mono,
                                                        chrome,
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_size(px(10.0))
                                                            .text_color(chrome.text_secondary)
                                                            .child(proj_name),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(10.0))
                                                            .text_color(chrome.text_muted)
                                                            .child(format!(
                                                                "⎇ {}",
                                                                s.git_branch
                                                                    .clone()
                                                                    .unwrap_or_else(|| s
                                                                        .cwd
                                                                        .clone())
                                                            )),
                                                    )
                                                    .when(!age_label.is_empty(), |d| {
                                                        d.child(
                                                            div()
                                                                .text_size(px(10.0))
                                                                .text_color(chrome.text_muted)
                                                                .child(age_label.clone()),
                                                        )
                                                    }),
                                            ),
                                    ),
                            )
                            .child(render_status_chip(
                                status_lbl, &s.status, s.is_live, mono, chrome, tokens,
                            )),
                    )
                    .child(div().p_4().child(well))
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .border_t_1()
                            .border_color(chrome.border)
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .when(
                                        s.status == SessionStatus::Attention
                                            && self.can_dismiss_session_attention(&s.id),
                                        |d| {
                                            d.child(
                                                div()
                                                    .px_2p5()
                                                    .py(px(4.0))
                                                    .rounded(px(5.0))
                                                    .border_1()
                                                    .border_color(tokens.attention.alpha(0.5))
                                                    .cursor_pointer()
                                                    .font_family(mono.to_string())
                                                    .text_size(px(10.0))
                                                    .text_color(tokens.attention)
                                                    .hover(|st| st.bg(tokens.attention_soft))
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(move |this, _, _, cx| {
                                                            this.peek_session_id = None;
                                                            this.dismiss_session_attention(
                                                                &sid_dismiss,
                                                                cx,
                                                            );
                                                            cx.stop_propagation();
                                                        }),
                                                    )
                                                    .child(lang.t("Dismiss (d)", "已处理 (d)")),
                                            )
                                        },
                                    )
                                    .child(
                                        div()
                                            .px_2p5()
                                            .py(px(4.0))
                                            .rounded(px(5.0))
                                            .border_1()
                                            .border_color(chrome.border)
                                            .cursor_pointer()
                                            .font_family(mono.to_string())
                                            .text_size(px(10.0))
                                            .text_color(chrome.text_secondary)
                                            .hover(|st| {
                                                st.bg(chrome.surface_hover)
                                                    .text_color(chrome.text_primary)
                                            })
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    this.peek_session_id = None;
                                                    cx.notify();
                                                    cx.stop_propagation();
                                                }),
                                            )
                                            .child(lang.t("Close (Esc)", "关闭 (Esc)")),
                                    )
                                    .child(
                                        div()
                                            .px_2p5()
                                            .py(px(4.0))
                                            .rounded(px(5.0))
                                            .bg(chrome.accent)
                                            .cursor_pointer()
                                            .font_family(mono.to_string())
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(chrome.accent_fg)
                                            .hover(|st| st.opacity(0.88))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, window, cx| {
                                                    this.select_session(&sid_enter, window, cx);
                                                    cx.stop_propagation();
                                                }),
                                            )
                                            .child(
                                                lang.t(
                                                    "Enter terminal (Enter)",
                                                    "进入终端 (Enter)",
                                                ),
                                            ),
                                    ),
                            ),
                    ),
            )
    }

    fn team_preview_rows(
        &self,
        run: &crate::team::TeamRun,
        term_theme: &TerminalTheme,
        max_cols: usize,
        max_rows: usize,
    ) -> Vec<Vec<(String, Rgba)>> {
        let lang = self.config.language;
        let fg = rgb_parts_to_rgba(term_theme.fg.r, term_theme.fg.g, term_theme.fg.b);
        let max_cols = max_cols.max(12);
        let fit = |s: String| -> String {
            if s.chars().count() <= max_cols {
                s
            } else {
                let mut out: String = s.chars().take(max_cols.saturating_sub(1)).collect();
                out.push('…');
                out
            }
        };
        let mut lines: Vec<String> = Vec::new();
        match run.kind {
            crate::team::TeamKind::Workflow => {
                lines.push(format!(
                    "{} · {} {}",
                    lang.t("Workflow", "Workflow"),
                    run.stages.len(),
                    lang.t("stages", "阶段")
                ));
                for i in 0..run.stages.len() {
                    let cfg = run.stages.get(i);
                    let member = run.stage_member(i);
                    let status = if run.status == crate::team::TeamStatus::Completed
                        || i < run.current_stage
                        || member.is_some_and(|m| m.handoff_written)
                    {
                        "done"
                    } else if i == run.current_stage {
                        match run.status {
                            crate::team::TeamStatus::Running => "run ",
                            crate::team::TeamStatus::Waiting => "wait",
                            crate::team::TeamStatus::Failed => "fail",
                            _ => "stop",
                        }
                    } else {
                        "que "
                    };
                    let agent = cfg.map(|c| c.agent_id.as_str()).unwrap_or("-");
                    let model = cfg
                        .map(|c| c.model.as_str())
                        .filter(|m| !m.is_empty())
                        .map(|m| format!(" · {m}"))
                        .unwrap_or_default();
                    lines.push(format!(
                        "[{status}] {}. {:<7} {}{}",
                        i + 1,
                        crate::team::stage_label(i),
                        agent,
                        model
                    ));
                    if let Some(h) = run
                        .handoffs
                        .iter()
                        .find(|h| h.label == crate::team::stage_label(i))
                    {
                        if !h.summary.is_empty() {
                            lines.push(format!("      ↳ {}", h.summary));
                        }
                    }
                }
            }
            crate::team::TeamKind::Swarm => {
                let members = run.members.len();
                let workers = run.worker_members().len();
                lines.push(format!(
                    "{} · {} {} · {} {}",
                    lang.t("Swarm", "Swarm"),
                    members,
                    lang.t("members", "个成员"),
                    workers,
                    lang.t("workers/verifiers", "Worker/Verifier")
                ));
                for member in run.members.iter().take(4) {
                    let st = self
                        .session_info_by_id(&member.task_id)
                        .map(|i| match i.status {
                            SessionStatus::Running | SessionStatus::Starting => "run ",
                            SessionStatus::Attention => "wait",
                            SessionStatus::Idle => "idle",
                            _ => "stop",
                        })
                        .unwrap_or("qu  ");
                    lines.push(format!(
                        "[{st}] {} · {} · {}{}",
                        member.handle,
                        member.role,
                        member.agent_id,
                        if member.model.is_empty() {
                            String::new()
                        } else {
                            format!(" · {}", member.model)
                        }
                    ));
                }
                if let Some(post) = run.board.last() {
                    lines.push(format!("{}: {}", post.author, post.text));
                }
            }
        }
        let (kind_fg, _) = team_kind_colors(run.kind);
        let mut rows: Vec<Vec<(String, Rgba)>> = Vec::new();
        // Notice is the actionable line for Waiting Inbox / attention cards: never let tail
        // truncation hide it behind stage or member rows.
        if let Some(notice) = run.notice.as_ref() {
            rows.push(vec![(fit(format!("! {notice}")), rgba(0xf59e0bff))]);
        }
        let budget = max_rows.saturating_sub(rows.len());
        if budget > 0 && !lines.is_empty() {
            let mut content: Vec<(String, Rgba)> = lines
                .into_iter()
                .enumerate()
                .map(|(i, line)| (fit(line), if i == 0 { kind_fg } else { fg }))
                .collect();
            if content.len() > budget {
                if budget == 1 {
                    content.truncate(1);
                } else {
                    // Keep the kind header plus the most recent rows.
                    let tail_start = content.len() - (budget - 1);
                    let mut selected = vec![content[0].clone()];
                    selected.extend_from_slice(&content[tail_start..]);
                    content = selected;
                }
            }
            rows.extend(content.into_iter().map(|(line, color)| vec![(line, color)]));
        }
        rows
    }

    /// Resolve bounded styled tail rows against the active terminal theme.
    fn styled_preview_rows(
        &self,
        session_id: &str,
        term_theme: &TerminalTheme,
        max_lines: usize,
        max_cols: usize,
        max_rows: usize,
    ) -> Vec<Vec<(String, Rgba)>> {
        if let Some(run) = self.team_runs.iter().find(|r| r.id == session_id) {
            return self.team_preview_rows(run, term_theme, max_cols, max_rows);
        }
        let rows: Vec<Vec<(String, Rgba)>> = self
            .sessions
            .get(session_id)
            .map(|sess| {
                let preview = sess.tail_styled(max_lines, max_cols);
                preview
                    .lines
                    .iter()
                    .filter(|spans| !spans.is_empty())
                    .map(|spans| {
                        spans
                            .iter()
                            .take(24)
                            .map(|span| {
                                let resolved = if span.inverse {
                                    themes::resolve_color(term_theme, span.bg, false)
                                } else {
                                    themes::resolve_color(term_theme, span.fg, span.dim)
                                };
                                (
                                    span.text.clone(),
                                    rgb_parts_to_rgba(resolved.r, resolved.g, resolved.b),
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect()
            })
            .unwrap_or_default();
        if rows.len() > max_rows {
            rows[rows.len() - max_rows..].to_vec()
        } else {
            rows
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_mission_card(
        &self,
        s: &SessionInfo,
        digest: Option<&SessionDigest>,
        now_ms: u64,
        term_theme: &TerminalTheme,
        chrome: ThemeChrome,
        card_w: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let mono = self.font_family.as_str();
        let tokens = chrome.status_tokens();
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
        let (agent_fg, _) = agent_colors(&s.agent_id, accent_hex);
        let agent_surface = softened_agent_color(agent_fg, chrome);
        let attention_kind = digest.and_then(|d| d.attention_kind);
        let status_lbl = status_label(lang, &s.status, attention_kind);
        let well_bg = rgb_parts_to_rgba(term_theme.bg.r, term_theme.bg.g, term_theme.bg.b);
        let max_cols = (((card_w - 64.0).max(0.0) / 6.05).floor() as usize).clamp(12, 84);
        let preview_lines = self.styled_preview_rows(&s.id, term_theme, 22, max_cols, 6);

        let is_active = self.active_session_id.as_deref() == Some(s.id.as_str());
        let is_focused = self.mission_focus_id.as_deref() == Some(s.id.as_str());
        let is_selected = self
            .mission_selected_ids
            .iter()
            .any(|id| id == s.id.as_str());
        let is_attention = s.status == SessionStatus::Attention;

        let card_border = if is_selected || is_focused {
            chrome.accent
        } else if is_attention {
            tokens.attention.alpha(0.42)
        } else if is_active {
            chrome.border_strong
        } else {
            chrome.border
        };

        let state_age = digest
            .filter(|d| d.status_since_ms > 0)
            .map(|d| format_age_short(now_ms.saturating_sub(d.status_since_ms)));
        let out_age = digest
            .and_then(|d| d.last_output_at_ms)
            .map(|ts| format_age_short(now_ms.saturating_sub(ts)));

        let mut status_group = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(render_status_chip(
                status_lbl, &s.status, s.is_live, mono, chrome, tokens,
            ));
        if let Some(age) = state_age {
            status_group = status_group.child(
                div()
                    .font_family(mono.to_string())
                    .text_size(px(8.5))
                    .text_color(chrome.text_muted)
                    .child(age),
            );
        }
        let out_meta = out_age
            .map(|a| format!("{} {a}", lang.t("out", "输出")))
            .unwrap_or_default();
        let preview_header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(status_group)
            .when(!out_meta.is_empty(), |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .font_family(mono.to_string())
                        .text_size(px(8.5))
                        .text_color(chrome.text_muted)
                        .child(out_meta),
                )
            });

        let (highlight_bg, marker_color) = preview_highlight(&s.status, agent_fg, tokens, well_bg);
        let empty_text = lang.t("no output", "暂无输出").to_string();
        let well = render_preview_well(
            preview_lines,
            well_bg,
            &self.font_family,
            empty_text,
            highlight_bg,
            marker_color,
            chrome,
            116.0,
            10.0,
        );

        let sid_open = s.id.clone();
        let sid_primary = s.id.clone();
        let sid_comp = s.id.clone();
        let sid_dismiss = s.id.clone();

        let selected_badge = div()
            .w(px(16.0))
            .h(px(16.0))
            .rounded(px(4.0))
            .bg(chrome.cta_bg)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(9.5))
            .font_weight(FontWeight::BOLD)
            .text_color(chrome.cta_fg)
            .child("✓");

        let team_kind = team_kind_from_agent_id(&s.agent_id);
        let meta_row = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .h(px(13.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(5.0))
                    .when_some(team_kind, |d, kind| {
                        d.child(render_team_kind_tag(kind, mono)).child(
                            div()
                                .text_size(px(9.0))
                                .text_color(chrome.text_muted)
                                .child("·"),
                        )
                    })
                    .child(render_agent_pill(
                        &s.agent_id,
                        accent_hex,
                        &s.agent_name,
                        mono,
                        chrome,
                    ))
                    .child(
                        div()
                            .text_size(px(9.0))
                            .text_color(chrome.text_muted)
                            .child("·"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(9.5))
                            .text_color(chrome.text_secondary)
                            .child(proj_name),
                    ),
            )
            .child(
                div()
                    .h(px(13.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(6.0))
                    .font_family(mono.to_string())
                    .text_size(px(8.5))
                    .text_color(chrome.text_muted)
                    .when_some(s.git_branch.clone(), |d, br| {
                        d.child(div().max_w(px(150.0)).truncate().child(format!("⎇ {br}")))
                    })
                    .when(s.worktree_branch.is_some(), |d| {
                        d.child(
                            div()
                                .px(px(3.0))
                                .rounded(px(3.0))
                                .border_1()
                                .border_color(chrome.border)
                                .child("wt"),
                        )
                    })
                    .when(s.target.is_ssh(), |d| {
                        d.child(
                            div()
                                .px(px(3.0))
                                .rounded(px(3.0))
                                .border_1()
                                .border_color(chrome.border)
                                .child("ssh"),
                        )
                    }),
            );

        let header_row = div()
            .flex()
            .items_start()
            .gap_2p5()
            .child(render_agent_sigil(
                &s.agent_id,
                accent_hex,
                &s.status,
                s.is_live,
                36.0,
                chrome,
                tokens,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap_1p5()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .h(px(34.0))
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .line_height(px(17.0))
                                    .text_color(chrome.text_primary)
                                    .line_clamp(2)
                                    .child(s.title.clone()),
                            )
                            .when(is_selected, |d| d.child(selected_badge)),
                    )
                    .child(meta_row),
            );

        let is_team_card = team_kind.is_some();
        let mut actions = div().flex().items_center().gap_1p5();
        if !is_team_card {
            actions = actions.child(
                div()
                    .px_1p5()
                    .py(px(2.5))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(rgba(0x00000000))
                    .cursor_pointer()
                    .font_family(mono.to_string())
                    .text_size(px(9.0))
                    .text_color(chrome.text_muted)
                    .hover(|st| {
                        st.bg(chrome.surface_hover)
                            .border_color(chrome.border)
                            .text_color(chrome.text_primary)
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.select_session(&sid_comp, window, cx);
                            this.open_companion_shell_with_command(None, window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(lang.t("Shell", "副终端")),
            );
        }
        let team_done_allowed = self.can_dismiss_session_attention(&s.id);
        if is_attention && team_done_allowed {
            actions = actions.child(
                div()
                    .px_2()
                    .py(px(2.5))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(tokens.attention.alpha(0.55))
                    .cursor_pointer()
                    .font_family(mono.to_string())
                    .text_size(px(9.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens.attention)
                    .hover(|st| st.bg(tokens.attention_soft))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.dismiss_session_attention(&sid_dismiss, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(lang.t("✓ Done", "✓ 已处理")),
            );
        }
        actions = actions.child(
            div()
                .px_2p5()
                .py(px(3.0))
                .rounded(px(5.0))
                .bg(chrome.accent)
                .cursor_pointer()
                .font_family(mono.to_string())
                .text_size(px(9.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(chrome.accent_fg)
                .hover(|st| st.opacity(0.88))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.select_session(&sid_primary, window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(if s.is_live || is_team_card {
                    lang.t("Open →", "打开 →")
                } else {
                    lang.t("Wake →", "唤醒 →")
                }),
        );
        let footer_row = div()
            .flex()
            .items_center()
            .justify_end()
            .gap_1p5()
            .child(actions);

        div()
            .relative()
            .w(px(card_w))
            .rounded(px(10.0))
            .bg(chrome.surface)
            .border_1()
            .border_color(card_border)
            .overflow_hidden()
            .cursor_pointer()
            .hover(|st| {
                st.bg(chrome.surface_raised)
                    .border_color(chrome.border_strong)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _window, cx| {
                    if ev.modifiers.shift || ev.modifiers.platform || ev.modifiers.control {
                        this.toggle_mission_selection(&sid_open, cx);
                    } else {
                        // Card body click only focuses the card; the explicit Open/Wake
                        // button (or Enter in Peek/keyboard navigation) enters the terminal.
                        this.mission_focus_id = Some(sid_open.clone());
                        cx.notify();
                    }
                    cx.stop_propagation();
                }),
            )
            .flex()
            .flex_col()
            .child(
                div()
                    .absolute()
                    .top(px(0.0))
                    .bottom(px(0.0))
                    .left(px(0.0))
                    .w(px(2.0))
                    .bg(if s.is_live {
                        agent_surface.alpha(0.8)
                    } else {
                        agent_surface.alpha(0.32)
                    }),
            )
            .child(
                div()
                    .relative()
                    .p_3()
                    .pl(px(14.0))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(header_row)
                    .child(preview_header)
                    .child(well)
                    .child(footer_row),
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
                    .child(lang.t("No projects", "暂无项目")),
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
                                        palette::ssh_cyan()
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
                                    Vec::new(),
                                    true,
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
            if !self.env_probe_done {
                agents_card = agents_card.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(chrome.text_muted)
                        .child(lang.t("Probing…", "探测中…")),
                );
            } else {
                agents_card = agents_card.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(chrome.text_muted)
                                .child(lang.t(
                                    "No CLI agents detected in PATH yet — install one or start with Shell.",
                                    "暂未在 PATH 中检测到 CLI Agent，可先安装或直接打开 Shell。",
                                )),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px_2()
                                .py(px(3.0))
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(chrome.border)
                                .cursor_pointer()
                                .text_size(px(10.5))
                                .text_color(chrome.text_primary)
                                .hover(|s| s.bg(chrome.surface_hover))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _w, cx| {
                                        this.add_project_via_picker(cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(lang.t("Open Folder", "打开项目")),
                        ),
                );
            }
        } else {
            agents_card = agents_card.child(agent_chips);
        }

        // Card 3: Precision Shortcuts (OS-aware and synced with actual workspace bindings)
        let shortcuts: [(&str, &str); 5] = if cfg!(target_os = "macos") {
            [
                ("⌘P", lang.t("Quick Switcher", "快速切换项目与任务")),
                ("⌘T", lang.t("New Agent Task", "新建 Agent 任务")),
                ("⌘⇧M", lang.t("Mission Control Grid", "并行总览 Bento 墙")),
                (
                    "⌘⇧\\",
                    lang.t("Per-Task Companion Shell", "当前任务伴随终端"),
                ),
                ("⌘[ / ⌘]", lang.t("Cycle Tasks", "切换上下任务")),
            ]
        } else {
            [
                (
                    "Ctrl+Shift+P",
                    lang.t("Quick Switcher", "快速切换项目与任务"),
                ),
                ("Ctrl+Shift+T", lang.t("New Agent Task", "新建 Agent 任务")),
                (
                    "Ctrl+Shift+M",
                    lang.t("Mission Control Grid", "并行总览 Bento 墙"),
                ),
                (
                    "Ctrl+Shift+J",
                    lang.t("Per-Task Companion Shell", "当前任务伴随终端"),
                ),
                ("Ctrl+Shift+[ / ]", lang.t("Cycle Tasks", "切换上下任务")),
            ]
        };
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
                                div().flex().flex_col().gap(px(2.0)).child(
                                    div()
                                        .text_size(px(22.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(chrome.text_primary)
                                        .child("Breso"),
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
    font_family: &str,
    chrome: ThemeChrome,
    on_click: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .px_1p5()
        .pt(px(2.5))
        .pb(px(3.0))
        .cursor_pointer()
        .border_b_1()
        .border_color(if active {
            chrome.accent
        } else {
            rgba(0x00000000)
        })
        .font_family(font_family.to_string())
        .text_size(px(9.5))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(if active {
            chrome.text_primary
        } else {
            chrome.text_secondary
        })
        .hover(|s| s.text_color(chrome.text_primary))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label)
}

#[allow(clippy::too_many_arguments)]
fn stat_tile(
    label: String,
    count: usize,
    accent: Rgba,
    highlight: bool,
    interactive: bool,
    font_family: &str,
    chrome: ThemeChrome,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let mut tile = div()
        .flex_1()
        .min_w(px(122.0))
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(6.0))
        .bg(if highlight {
            chrome.surface_raised
        } else {
            rgba(0x00000000)
        })
        .border_1()
        .border_color(if highlight {
            accent.alpha(0.5)
        } else {
            chrome.border
        });
    if interactive {
        tile = tile
            .cursor_pointer()
            .hover(|st| st.bg(chrome.surface_hover).border_color(accent.alpha(0.5)))
            .on_mouse_down(MouseButton::Left, on_click);
    }
    tile.flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .flex_shrink_0()
                .w(px(5.0))
                .h(px(5.0))
                .rounded(px(1.0))
                .bg(accent.alpha(if count > 0 { 0.9 } else { 0.4 })),
        )
        .child(
            div()
                .font_family(font_family.to_string())
                .text_size(px(17.0))
                .font_weight(FontWeight::BOLD)
                .line_height(px(19.0))
                .text_color(if count == 0 {
                    chrome.text_muted
                } else if highlight {
                    accent
                } else {
                    chrome.text_primary
                })
                .child(count.to_string()),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_family(font_family.to_string())
                .text_size(px(8.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if highlight {
                    accent
                } else {
                    chrome.text_secondary
                })
                .child(label),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_relative_ages_compactly() {
        assert_eq!(format_age_short(0), "now");
        assert_eq!(format_age_short(999), "now");
        assert_eq!(format_age_short(3_400), "3s");
        assert_eq!(format_age_short(125_000), "2m");
        assert_eq!(format_age_short(7_200_000), "2h");
        assert_eq!(format_age_short(2 * 86_400_000), "2d");
    }

    fn test_session_info(id: &str, status: SessionStatus, is_live: bool) -> SessionInfo {
        let mut info = crate::models::PersistedTask {
            id: id.into(),
            project_id: "p1".into(),
            agent_id: "claude".into(),
            agent_name: "Claude Code".into(),
            title: id.into(),
            custom_title: false,
            cwd: "/tmp".into(),
            target: crate::models::WorkspaceTarget::Local,
            worktree_path: None,
            worktree_branch: None,
            pinned_cwd: None,
            proxy_mode: crate::models::ProxyMode::Direct,
            created_at: 0,
            last_active_at: 0,
        }
        .to_stopped_session_info();
        info.status = status;
        info.is_live = is_live;
        info
    }

    #[test]
    fn filter_mission_sessions_preserves_stable_order_and_waiting_mode() {
        let all = vec![
            test_session_info("sleeping", SessionStatus::Stopped, false),
            test_session_info("running", SessionStatus::Running, true),
            test_session_info("waiting", SessionStatus::Attention, true),
            test_session_info("idle", SessionStatus::Idle, true),
        ];
        let active = filter_mission_sessions(all.clone(), MissionFilter::Active, false);
        assert_eq!(
            active.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            vec!["running", "waiting", "idle"]
        );
        let waiting_all = filter_mission_sessions(all.clone(), MissionFilter::All, true);
        assert_eq!(waiting_all.len(), 1);
        assert_eq!(waiting_all[0].id, "waiting");
        let everything = filter_mission_sessions(all, MissionFilter::All, false);
        assert_eq!(
            everything.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            vec!["sleeping", "running", "waiting", "idle"]
        );
    }

    #[test]
    fn status_tokens_separate_starting_from_attention_across_skins() {
        let theme = crate::themes::resolve_theme("carbon", None);
        for skin in [
            crate::models::AppSkin::Carbon,
            crate::models::AppSkin::WarmObsidian,
            crate::models::AppSkin::VibrantStudio,
            crate::models::AppSkin::SwissPaper,
        ] {
            let tokens = ThemeChrome::from_skin(skin, &theme).status_tokens();
            assert_ne!(tokens.starting, tokens.attention);
            assert_ne!(tokens.running, tokens.attention);
        }
    }
    fn test_digest(
        last_output: Option<u64>,
        status_since: u64,
        kind: Option<AttentionKind>,
    ) -> SessionDigest {
        SessionDigest {
            last_output_at_ms: last_output,
            status_since_ms: status_since,
            attention_kind: kind,
        }
    }

    #[test]
    fn mission_board_groups_lanes_and_sorts_by_urgency() {
        let wait_old = {
            let mut s = test_session_info("wait_approval_old", SessionStatus::Attention, true);
            s.created_at = 1;
            s
        };
        let wait_new = {
            let mut s = test_session_info("wait_approval_new", SessionStatus::Attention, true);
            s.created_at = 2;
            s
        };
        let wait_done = {
            let mut s = test_session_info("wait_turn_done", SessionStatus::Attention, true);
            s.created_at = 0;
            s
        };
        let run_old = {
            let mut s = test_session_info("run_old", SessionStatus::Running, true);
            s.created_at = 4;
            s
        };
        let run_recent = {
            let mut s = test_session_info("run_recent", SessionStatus::Running, true);
            s.created_at = 5;
            s
        };
        let starting = {
            let mut s = test_session_info("starting", SessionStatus::Starting, true);
            s.created_at = 0;
            s
        };
        let ready_a = {
            let mut s = test_session_info("ready_a", SessionStatus::Idle, true);
            s.created_at = 7;
            s
        };
        let ready_b = {
            let mut s = test_session_info("ready_b", SessionStatus::Idle, true);
            s.created_at = 8;
            s
        };
        let mut stopped = test_session_info("stopped", SessionStatus::Stopped, false);
        stopped.created_at = 9;
        let mut exited = test_session_info("exited", SessionStatus::Exited, false);
        exited.created_at = 10;

        let mut digests = HashMap::new();
        digests.insert(
            "wait_approval_old".into(),
            test_digest(None, 1_000, Some(AttentionKind::Approval)),
        );
        digests.insert(
            "wait_approval_new".into(),
            test_digest(None, 5_000, Some(AttentionKind::Approval)),
        );
        digests.insert(
            "wait_turn_done".into(),
            test_digest(None, 500, Some(AttentionKind::TurnFinished)),
        );
        // Output timestamps and status ages are deliberately "newest first" in reverse: lane order
        // must stay stable (creation order) and never reshuffle while output streams.
        digests.insert("run_old".into(), test_digest(Some(9_000), 1, None));
        digests.insert("run_recent".into(), test_digest(Some(1_000), 1, None));
        digests.insert("starting".into(), test_digest(None, 1, None));
        digests.insert("ready_a".into(), test_digest(Some(2_000), 3_000, None));
        digests.insert("ready_b".into(), test_digest(Some(1_000), 8_000, None));

        let all = vec![
            stopped.clone(),
            run_old,
            ready_b,
            wait_done,
            starting,
            ready_a,
            wait_new,
            run_recent,
            exited,
            wait_old,
        ];
        let board = build_mission_board(
            all,
            &digests,
            MissionFilter::All,
            false,
            MissionSort::Status,
            &[],
            &HashMap::new(),
        );
        let kinds: Vec<MissionSectionKind> = board
            .iter()
            .map(|sec| match sec {
                MissionBoardSection::Status { kind, .. } => *kind,
                _ => panic!("expected status lane"),
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                MissionSectionKind::NeedsYou,
                MissionSectionKind::Working,
                MissionSectionKind::Ready,
                MissionSectionKind::Sleeping,
            ]
        );
        let ids = |idx: usize| -> Vec<String> {
            board[idx]
                .clone()
                .into_sessions()
                .into_iter()
                .map(|s| s.id)
                .collect()
        };
        assert_eq!(
            ids(0),
            vec!["wait_approval_old", "wait_approval_new", "wait_turn_done"]
        );
        assert_eq!(ids(1), vec!["run_old", "run_recent", "starting"]);
        assert_eq!(ids(2), vec!["ready_a", "ready_b"]);
        assert_eq!(ids(3), vec!["stopped", "exited"]);

        // Active filter hides sleeping lanes; waiting inbox is a single Needs You lane.
        let active = build_mission_board(
            vec![
                test_session_info("stopped", SessionStatus::Stopped, false),
                test_session_info("run", SessionStatus::Running, true),
            ],
            &digests,
            MissionFilter::Active,
            false,
            MissionSort::Status,
            &[],
            &HashMap::new(),
        );
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].clone().into_sessions()[0].id, "run");
    }

    #[test]
    fn mission_board_project_sort_keeps_fixed_projects_and_creation_order() {
        let mut p1_ready = test_session_info("p1_ready", SessionStatus::Idle, true);
        p1_ready.project_id = "p1".into();
        p1_ready.created_at = 10;
        let mut p2_wait = test_session_info("p2_wait", SessionStatus::Attention, true);
        p2_wait.project_id = "p2".into();
        p2_wait.created_at = 1;
        let mut p2_run = test_session_info("p2_run", SessionStatus::Running, true);
        p2_run.project_id = "p2".into();
        p2_run.created_at = 2;
        let mut p2_stop = test_session_info("p2_stop", SessionStatus::Stopped, false);
        p2_stop.project_id = "p2".into();
        p2_stop.created_at = 3;
        let mut digests = HashMap::new();
        digests.insert(
            "p2_wait".into(),
            test_digest(None, 1_000, Some(AttentionKind::Approval)),
        );
        digests.insert("p2_run".into(), test_digest(Some(5_000), 2, None));
        let mut names = HashMap::new();
        names.insert("p1".into(), "alpha".into());
        names.insert("p2".into(), "beta".into());
        let board = build_mission_board(
            vec![p1_ready, p2_stop, p2_run, p2_wait],
            &digests,
            MissionFilter::All,
            false,
            MissionSort::Project,
            &["p1".into(), "p2".into()],
            &names,
        );
        // Project order follows the configured order (alpha then beta) even though beta has
        // an Attention card; tasks inside a project stay in creation order regardless of status
        // or output timestamps, so status changes never move a card.
        assert_eq!(board.len(), 2);
        match &board[0] {
            MissionBoardSection::Project {
                project_name,
                sessions,
            } => {
                assert_eq!(project_name, "alpha");
                let ids: Vec<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
                assert_eq!(ids, vec!["p1_ready"]);
            }
            _ => panic!("expected project lane"),
        }
        match &board[1] {
            MissionBoardSection::Project {
                project_name,
                sessions,
            } => {
                assert_eq!(project_name, "beta");
                let ids: Vec<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
                assert_eq!(ids, vec!["p2_wait", "p2_run", "p2_stop"]);
            }
            _ => panic!("expected project lane"),
        }

        // Unknown projects append after configured ones in stable alphabetical order.
        let mut p3 = test_session_info("p3", SessionStatus::Running, true);
        p3.project_id = "p3".into();
        let mut p0 = test_session_info("p0", SessionStatus::Running, true);
        p0.project_id = "p0".into();
        let board = build_mission_board(
            vec![p3, p0],
            &digests,
            MissionFilter::Active,
            false,
            MissionSort::Project,
            &["p1".into(), "p2".into()],
            &names,
        );
        let names_out: Vec<&str> = board
            .iter()
            .map(|s| match s {
                MissionBoardSection::Project { project_name, .. } => project_name.as_str(),
                _ => panic!("expected project lane"),
            })
            .collect();
        assert_eq!(names_out, vec!["p0", "p3"]);
    }

    #[test]
    fn waiting_filter_is_a_priority_queue_in_any_grouping() {
        let mut a_late = test_session_info("a_late", SessionStatus::Attention, true);
        a_late.project_id = "p1".into();
        a_late.created_at = 2;
        let mut b_early = test_session_info("b_early", SessionStatus::Attention, true);
        b_early.project_id = "p2".into();
        b_early.created_at = 1;
        let mut run = test_session_info("run", SessionStatus::Running, true);
        run.project_id = "p1".into();
        let mut digests = HashMap::new();
        digests.insert(
            "a_late".into(),
            test_digest(None, 9_000, Some(AttentionKind::Approval)),
        );
        digests.insert(
            "b_early".into(),
            test_digest(None, 1_000, Some(AttentionKind::TurnFinished)),
        );
        let mut names = HashMap::new();
        names.insert("p1".into(), "one".into());
        names.insert("p2".into(), "two".into());
        let board = build_mission_board(
            vec![a_late, b_early, run],
            &digests,
            MissionFilter::Waiting,
            false,
            MissionSort::Project,
            &["p1".into(), "p2".into()],
            &names,
        );
        assert_eq!(board.len(), 1);
        match &board[0] {
            MissionBoardSection::Status { kind, sessions } => {
                assert_eq!(*kind, MissionSectionKind::NeedsYou);
                // Approval (a_late) before finished turn (b_early), oldest waiting first.
                let ids: Vec<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
                assert_eq!(ids, vec!["a_late", "b_early"]);
            }
            _ => panic!("expected priority NeedsYou lane"),
        }
    }

    #[test]
    fn mission_grid_columns_fill_available_width() {
        assert_eq!(mission_grid_columns(200.0), 1);
        assert_eq!(mission_grid_columns(260.0), 1);
        assert_eq!(mission_grid_columns(540.0), 2);
        assert_eq!(mission_grid_columns(566.0), 2);
        assert_eq!(mission_grid_columns(886.0), 3);
        assert_eq!(mission_grid_columns(1182.0), 4);
        assert_eq!(mission_grid_columns(4000.0), 4);
        assert_eq!(mission_card_width(566.0, 2), 277.0);
        assert_eq!(mission_card_width(886.0, 3), 287.0);
        let inner = 566.0;
        let cols = mission_grid_columns(inner);
        let w = mission_card_width(inner, cols);
        assert!(w * cols as f32 + MISSION_CARD_GAP * (cols as f32 - 1.0) <= inner);
    }
    #[test]
    fn mission_card_width_never_exceeds_narrow_inner_width() {
        assert_eq!(mission_card_width(200.0, 1), 200.0);
        assert_eq!(mission_card_width(56.0, 1), 56.0);
        assert_eq!(mission_grid_columns(56.0), 1);
        let inner = 60.0;
        let cols = mission_grid_columns(inner);
        let w = mission_card_width(inner, cols);
        assert!(w * cols as f32 + MISSION_CARD_GAP * (cols as f32 - 1.0) <= inner);
    }

    #[test]
    fn waiting_inbox_ignores_project_sort_and_uses_waiting_order() {
        let mut a = test_session_info("a_late", SessionStatus::Attention, true);
        a.project_id = "p1".into();
        a.created_at = 2;
        let mut b = test_session_info("b_early", SessionStatus::Attention, true);
        b.project_id = "p2".into();
        b.created_at = 1;
        let mut digests = HashMap::new();
        digests.insert(
            "a_late".into(),
            test_digest(None, 9_000, Some(AttentionKind::Approval)),
        );
        digests.insert(
            "b_early".into(),
            test_digest(None, 1_000, Some(AttentionKind::Approval)),
        );
        let mut names = HashMap::new();
        names.insert("p1".into(), "one".into());
        names.insert("p2".into(), "two".into());
        for sort in [MissionSort::Status, MissionSort::Project] {
            let board = build_mission_board(
                vec![a.clone(), b.clone()],
                &digests,
                MissionFilter::Active,
                true,
                sort,
                &["p1".into(), "p2".into()],
                &names,
            );
            assert_eq!(board.len(), 1);
            let sessions = board[0].clone().into_sessions();
            let ids: Vec<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
            assert_eq!(ids, vec!["b_early", "a_late"]);
        }
    }

    #[test]
    fn preview_highlight_stays_readable_on_dark_terminal_well() {
        let theme = crate::themes::resolve_theme("carbon", None);
        let tokens =
            ThemeChrome::from_skin(crate::models::AppSkin::SwissPaper, &theme).status_tokens();
        let well_bg = rgba(0x0b0e13ff);
        let (bg, marker) =
            preview_highlight(&SessionStatus::Running, rgba(0x22c55eff), tokens, well_bg);
        // Bright emerald rather than the dark green token used for light chrome.
        assert_ne!(marker, tokens.running);
        assert!(marker.g > 0.6);
        assert!(bg.a > 0.1);
    }
}
