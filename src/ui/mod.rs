pub mod code_highlight;
pub mod demo_app;
pub mod icons;
pub mod mission_control;
pub mod modals;
pub mod remote_modal;
pub mod right_panel;
pub mod sidebar;
pub mod subagents;
pub mod teams;
pub mod terminal_view;
pub mod text_input;
pub mod topbar;
pub mod workspace;

use crate::models::{AppSkin, SessionStatus};
use crate::themes::TerminalTheme;
use gpui::{
    div, prelude::*, px, rgba, FontWeight, IntoElement, MouseButton, Rgba, WindowControlArea,
};

/// Semantic status tokens shared by fleet cards, docks and chrome (skin-aware, never hardcoded).
#[derive(Clone, Copy)]
pub struct StatusTokens {
    pub running: Rgba,
    pub attention: Rgba,
    pub attention_soft: Rgba,
    pub attention_border: Rgba,
    /// Starting is intentionally cyan-blue so it never reads as Attention amber.
    pub starting: Rgba,
    pub idle: Rgba,
    pub stopped: Rgba,
}

impl ThemeChrome {
    pub fn status_tokens(&self) -> StatusTokens {
        if self.is_light {
            StatusTokens {
                running: rgba(0x15803dff),
                attention: rgba(0xb45309ff),
                attention_soft: rgba(0xb4530918),
                attention_border: rgba(0xb4530966),
                starting: rgba(0x0369a1ff),
                idle: self.text_secondary,
                stopped: self.text_muted,
            }
        } else if self.skin == AppSkin::WarmObsidian {
            // Warm skin: shift Attention toward orange-red so it separates from chrome accent.
            StatusTokens {
                running: rgba(0x34d399ff),
                attention: rgba(0xfb923cff),
                attention_soft: rgba(0xfb923c22),
                attention_border: rgba(0xfb923c73),
                starting: rgba(0x38bdf8ff),
                idle: self.text_secondary,
                stopped: self.text_muted,
            }
        } else {
            StatusTokens {
                running: rgba(0x22c55eff),
                attention: rgba(0xf59e0bff),
                attention_soft: rgba(0xf59e0b22),
                attention_border: rgba(0xf59e0b73),
                starting: rgba(0x38bdf8ff),
                idle: self.text_secondary,
                stopped: self.text_muted,
            }
        }
    }
}

/// Full semantic chrome palette derived from `AppSkin` so Left Rail, Sidebar, Topbar,
/// Mission Control Bento Grid, Welcome Canvas, and Right Panel share a tactile, harmonious visual identity.
#[derive(Clone, Copy)]
pub struct ThemeChrome {
    pub rail_bg: Rgba,
    pub app_bg: Rgba,
    pub stage_bg: Rgba,
    pub sidebar_bg: Rgba,
    pub topbar_bg: Rgba,
    pub surface: Rgba,
    pub surface_raised: Rgba,
    pub surface_hover: Rgba,
    pub surface_active: Rgba,
    pub border: Rgba,
    pub border_strong: Rgba,
    pub rim_light: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub accent: Rgba,
    pub accent_fg: Rgba,
    pub accent_soft: Rgba,
    pub accent_border: Rgba,
    pub cta_bg: Rgba,
    pub cta_fg: Rgba,
    pub is_light: bool,
    pub skin: AppSkin,
}

impl ThemeChrome {
    pub fn from_skin(skin: AppSkin, _t: &TerminalTheme) -> Self {
        match skin {
            // Default: Matte Neutral Obsidian Craft + Crisp Paper CTA + Breso Emerald live indicator
            AppSkin::Carbon => Self {
                rail_bg: rgba(0x0a0a0cff),
                app_bg: rgba(0x0e0e11ff),
                stage_bg: rgba(0x141418ff),
                sidebar_bg: rgba(0x111114ff),
                topbar_bg: rgba(0x0e0e11ff),
                surface: rgba(0x1a1a1fff),
                surface_raised: rgba(0x222228ff),
                surface_hover: rgba(0x282830ff),
                surface_active: rgba(0x2e2e37ff),
                border: rgba(0xffffff0e),
                border_strong: rgba(0xffffff1f),
                rim_light: rgba(0xffffff1c),
                text_primary: rgba(0xf4f4f6ff),
                text_secondary: rgba(0xa1a1aaff),
                text_muted: rgba(0x6c6c76ff),
                accent: rgba(0x22c55eff),
                accent_fg: rgba(0x08130cff),
                accent_soft: rgba(0x22c55e1e),
                accent_border: rgba(0x22c55e59),
                cta_bg: rgba(0xf2f2f5ff),
                cta_fg: rgba(0x111114ff),
                is_light: false,
                skin,
            },
            // Warm Tactile Charcoal + Amber
            AppSkin::WarmObsidian => Self {
                rail_bg: rgba(0x0e0d0cff),
                app_bg: rgba(0x131210ff),
                stage_bg: rgba(0x191715ff),
                sidebar_bg: rgba(0x151412ff),
                topbar_bg: rgba(0x131210ff),
                surface: rgba(0x211f1cff),
                surface_raised: rgba(0x2a2622ff),
                surface_hover: rgba(0x312c27ff),
                surface_active: rgba(0x38322bff),
                border: rgba(0xfff4e610),
                border_strong: rgba(0xfff4e624),
                rim_light: rgba(0xfff4e61e),
                text_primary: rgba(0xf6f1eaff),
                text_secondary: rgba(0xb5a99bff),
                text_muted: rgba(0x7c7267ff),
                accent: rgba(0xf59e0bff),
                accent_fg: rgba(0x1c1304ff),
                accent_soft: rgba(0xf59e0b22),
                accent_border: rgba(0xf59e0b60),
                cta_bg: rgba(0xf6f1eaff),
                cta_fg: rgba(0x161412ff),
                is_light: false,
                skin,
            },
            // Deep Indigo Studio + Electric Violet
            AppSkin::VibrantStudio => Self {
                rail_bg: rgba(0x0b0c14ff),
                app_bg: rgba(0x0f111cff),
                stage_bg: rgba(0x151826ff),
                sidebar_bg: rgba(0x121420ff),
                topbar_bg: rgba(0x0f111cff),
                surface: rgba(0x1b1f32ff),
                surface_raised: rgba(0x232840ff),
                surface_hover: rgba(0x2a304dff),
                surface_active: rgba(0x313859ff),
                border: rgba(0xc4d0ff12),
                border_strong: rgba(0xc4d0ff28),
                rim_light: rgba(0xc4d0ff20),
                text_primary: rgba(0xf0f2ffff),
                text_secondary: rgba(0xa1accbff),
                text_muted: rgba(0x6b7699ff),
                accent: rgba(0xa78bfaff),
                accent_fg: rgba(0x110b22ff),
                accent_soft: rgba(0xa78bfa24),
                accent_border: rgba(0xa78bfa66),
                cta_bg: rgba(0xf0f2ffff),
                cta_fg: rgba(0x111322ff),
                is_light: false,
                skin,
            },
            // Crisp Swiss Daylight Ivory + Deep Ink
            AppSkin::SwissPaper => Self {
                rail_bg: rgba(0xe8e5ddff),
                app_bg: rgba(0xf0eee8ff),
                stage_bg: rgba(0xfcfbf8ff),
                sidebar_bg: rgba(0xeeece6ff),
                topbar_bg: rgba(0xf0eee8ff),
                surface: rgba(0xffffffff),
                surface_raised: rgba(0xfaf9f6ff),
                surface_hover: rgba(0xe5e2d9ff),
                surface_active: rgba(0xddd9ceff),
                border: rgba(0x14171c16),
                border_strong: rgba(0x14171c2e),
                rim_light: rgba(0xffffffff),
                text_primary: rgba(0x141418ff),
                text_secondary: rgba(0x52525bff),
                text_muted: rgba(0x787882ff),
                accent: rgba(0x0f766eff),
                accent_fg: rgba(0xffffffff),
                accent_soft: rgba(0x0f766e18),
                accent_border: rgba(0x0f766e54),
                cta_bg: rgba(0x141418ff),
                cta_fg: rgba(0xffffffff),
                is_light: true,
                skin,
            },
        }
    }
}

/// Renders Breso's signature **Living Agent Glyph**:
/// a tactile rounded-square hardware badge with a crisp GPU geometric totem,
/// kinetic 3-bar pulse equalizer when `Running`, and vivid corner indicator when `Attention`.
pub fn living_agent_glyph(
    agent_id: &str,
    accent_hex: Option<&str>,
    status: SessionStatus,
    pulse_tick: u8,
    size_px: f32,
    is_active: bool,
) -> impl IntoElement {
    let (fg, soft_bg) = agent_badge_colors_with_accent(agent_id, accent_hex);
    let is_running = status == SessionStatus::Running;
    let is_attention = status == SessionStatus::Attention;
    let is_starting = status == SessionStatus::Starting;

    let border_col = if is_attention {
        palette::diff_amber()
    } else if is_running {
        fg
    } else if is_active {
        rgba(
            ((fg.r * 255.0) as u32) << 24
                | ((fg.g * 255.0) as u32) << 16
                | ((fg.b * 255.0) as u32) << 8
                | 0x88,
        )
    } else {
        palette::border_strong()
    };

    let totem_size = (size_px * 0.56).clamp(11.0, 18.0);
    let radius = (size_px * 0.28).clamp(5.0, 9.0);

    // 3-bar kinetic equalizer heights driven by `pulse_tick` (only animates when Running!)
    let phase = (pulse_tick % 6) as usize;
    let bar_heights: [f32; 3] = match phase {
        0 => [3.0, 6.5, 4.0],
        1 => [5.5, 4.0, 7.0],
        2 => [7.0, 5.5, 3.0],
        3 => [4.0, 7.0, 5.5],
        4 => [3.0, 4.5, 6.5],
        _ => [6.0, 3.0, 4.5],
    };

    div()
        .relative()
        .flex_shrink_0()
        .w(px(size_px))
        .h(px(size_px))
        .rounded(px(radius))
        .bg(soft_bg)
        .border_1()
        .border_color(border_col)
        .flex()
        .items_center()
        .justify_center()
        .child(icons::agent_logo(agent_id, totem_size, fg))
        // Running: live 3-bar kinetic pulse strip at bottom-right
        .when(is_running, |d| {
            d.child(
                div()
                    .absolute()
                    .right(px(-2.0))
                    .bottom(px(-2.0))
                    .px(px(2.0))
                    .py(px(1.5))
                    .rounded(px(4.0))
                    .bg(rgba(0x0b0e13ee))
                    .border_1()
                    .border_color(palette::status_running())
                    .flex()
                    .items_end()
                    .gap(px(1.0))
                    .child(
                        div()
                            .w(px(1.6))
                            .h(px(bar_heights[0]))
                            .rounded(px(1.0))
                            .bg(palette::status_running()),
                    )
                    .child(
                        div()
                            .w(px(1.6))
                            .h(px(bar_heights[1]))
                            .rounded(px(1.0))
                            .bg(palette::status_running()),
                    )
                    .child(
                        div()
                            .w(px(1.6))
                            .h(px(bar_heights[2]))
                            .rounded(px(1.0))
                            .bg(palette::status_running()),
                    ),
            )
        })
        // Attention: vivid amber corner pill (`!`) for instant visual pop
        .when(is_attention, |d| {
            d.child(
                div()
                    .absolute()
                    .right(px(-3.0))
                    .bottom(px(-3.0))
                    .w(px(11.0))
                    .h(px(11.0))
                    .rounded(px(99.0))
                    .bg(palette::diff_amber())
                    .border_1()
                    .border_color(palette::app_bg())
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(7.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(palette::on_amber())
                    .child("!"),
            )
        })
        // Starting: warm pulsing amber dot
        .when(is_starting, |d| {
            d.child(
                div()
                    .absolute()
                    .right(px(-2.0))
                    .bottom(px(-2.0))
                    .w(px(7.0))
                    .h(px(7.0))
                    .rounded(px(99.0))
                    .bg(palette::status_warn())
                    .border_1()
                    .border_color(rgba(0x0b0e13ff)),
            )
        })
}

/// Shared neutral/status tokens for Breso's native GPUI chrome.
/// Dynamically follows the active `AppSkin` so modals, sidebar, topbar, right panel,
/// and inputs automatically switch between dark skins and `SwissPaper` daylight ivory.
pub mod palette {
    use super::*;
    use std::sync::atomic::{AtomicU8, Ordering};

    static ACTIVE_SKIN: AtomicU8 = AtomicU8::new(0);

    pub fn set_active_skin(skin: AppSkin) {
        let id = match skin {
            AppSkin::Carbon => 0,
            AppSkin::WarmObsidian => 1,
            AppSkin::VibrantStudio => 2,
            AppSkin::SwissPaper => 3,
        };
        ACTIVE_SKIN.store(id, Ordering::Relaxed);
    }

    pub fn active_skin() -> AppSkin {
        match ACTIVE_SKIN.load(Ordering::Relaxed) {
            1 => AppSkin::WarmObsidian,
            2 => AppSkin::VibrantStudio,
            3 => AppSkin::SwissPaper,
            _ => AppSkin::Carbon,
        }
    }

    fn is_light() -> bool {
        active_skin() == AppSkin::SwissPaper
    }

    fn chrome() -> ThemeChrome {
        // ThemeChrome::from_skin ignores the TerminalTheme argument.
        let dummy = crate::themes::resolve_theme("tokyo-night", None);
        ThemeChrome::from_skin(active_skin(), &dummy)
    }

    pub fn app_bg() -> Rgba {
        chrome().app_bg
    }
    pub fn surface() -> Rgba {
        chrome().surface
    }
    pub fn surface_hover() -> Rgba {
        chrome().surface_hover
    }
    pub fn surface_active() -> Rgba {
        chrome().surface_active
    }
    pub fn modal_bg() -> Rgba {
        match active_skin() {
            AppSkin::Carbon => rgba(0x16161aff),
            AppSkin::WarmObsidian => rgba(0x1a1816ff),
            AppSkin::VibrantStudio => rgba(0x151827ff),
            AppSkin::SwissPaper => rgba(0xffffffff),
        }
    }
    pub fn modal_backdrop() -> Rgba {
        if is_light() {
            rgba(0x14171c55)
        } else {
            rgba(0x050508cc)
        }
    }
    pub fn border() -> Rgba {
        chrome().border
    }
    pub fn border_strong() -> Rgba {
        chrome().border_strong
    }
    pub fn text_primary() -> Rgba {
        chrome().text_primary
    }
    pub fn text_secondary() -> Rgba {
        chrome().text_secondary
    }
    pub fn text_muted() -> Rgba {
        chrome().text_muted
    }
    pub fn accent() -> Rgba {
        chrome().accent
    }
    pub fn accent_soft() -> Rgba {
        chrome().accent_soft
    }
    pub fn accent_border() -> Rgba {
        chrome().accent_border
    }
    pub fn status_running() -> Rgba {
        if is_light() {
            rgba(0x15803dff)
        } else {
            rgba(0x22c55eff)
        }
    }
    pub fn status_running_soft() -> Rgba {
        if is_light() {
            rgba(0x15803d1a)
        } else {
            rgba(0x22c55e24)
        }
    }
    pub fn status_attention() -> Rgba {
        if is_light() {
            rgba(0xb45309ff)
        } else {
            rgba(0xf59e0bff)
        }
    }
    pub fn status_idle() -> Rgba {
        if is_light() {
            rgba(0x64748bff)
        } else {
            rgba(0x5c6778ff)
        }
    }
    pub fn status_warn() -> Rgba {
        if is_light() {
            rgba(0xa16207ff)
        } else {
            rgba(0xeab308ff)
        }
    }
    pub fn status_danger() -> Rgba {
        if is_light() {
            rgba(0xdc2626ff)
        } else {
            rgba(0xef4444ff)
        }
    }
    pub fn status_danger_soft() -> Rgba {
        if is_light() {
            rgba(0xdc26261a)
        } else {
            rgba(0xef444424)
        }
    }
    pub fn status_danger_border() -> Rgba {
        if is_light() {
            rgba(0xdc262644)
        } else {
            rgba(0xef444444)
        }
    }
    pub fn ssh_cyan() -> Rgba {
        if is_light() {
            rgba(0x0e7490ff)
        } else {
            rgba(0x22d3eeff)
        }
    }
    pub fn ssh_cyan_soft() -> Rgba {
        if is_light() {
            rgba(0x0e74901a)
        } else {
            rgba(0x06b6d422)
        }
    }
    pub fn folder_amber() -> Rgba {
        if is_light() {
            rgba(0xb45309ff)
        } else {
            rgba(0xe5a93cff)
        }
    }
    pub fn branch_violet() -> Rgba {
        if is_light() {
            rgba(0x6d28d9ff)
        } else {
            rgba(0xa78bfaff)
        }
    }
    pub fn branch_violet_soft() -> Rgba {
        if is_light() {
            rgba(0x6d28d91a)
        } else {
            rgba(0xa78bfa22)
        }
    }
    pub fn link_blue() -> Rgba {
        if is_light() {
            rgba(0x1d4ed8ff)
        } else {
            rgba(0x60a5faff)
        }
    }
    pub fn link_blue_soft() -> Rgba {
        if is_light() {
            rgba(0x1d4ed818)
        } else {
            rgba(0x3b82f61e)
        }
    }
    pub fn diff_amber() -> Rgba {
        if is_light() {
            rgba(0xb45309ff)
        } else {
            rgba(0xf59e0bff)
        }
    }
    pub fn on_amber() -> Rgba {
        if is_light() {
            rgba(0xffffffff)
        } else {
            rgba(0x140d03ff)
        }
    }
    pub fn diff_amber_soft() -> Rgba {
        if is_light() {
            rgba(0xb4530918)
        } else {
            rgba(0xf59e0b1f)
        }
    }
    pub fn ref_purple() -> Rgba {
        if is_light() {
            rgba(0x7e22ceff)
        } else {
            rgba(0xc084fcff)
        }
    }
    pub fn ref_purple_soft() -> Rgba {
        if is_light() {
            rgba(0x7e22ce18)
        } else {
            rgba(0xa855f71f)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn swiss_paper_chrome_is_light_and_dark_skins_are_dark() {
            let dummy = crate::themes::resolve_theme("tokyo-night", None);
            for skin in AppSkin::ALL {
                let c = ThemeChrome::from_skin(*skin, &dummy);
                if *skin == AppSkin::SwissPaper {
                    assert!(c.is_light);
                    assert!(c.app_bg.r > 0.8 && c.text_primary.r < 0.2);
                } else {
                    assert!(!c.is_light);
                    assert!(c.app_bg.r < 0.2 && c.text_primary.r > 0.8);
                }
            }
        }
    }
}

/// Semantic colors for composite Team kinds `(fg, soft_bg)`.
/// Workflow (fixed pipeline) is blue; Swarm (dynamic coordinator + workers) is amber.
pub fn team_kind_colors(kind: crate::team::TeamKind) -> (Rgba, Rgba) {
    match kind {
        crate::team::TeamKind::Workflow => (rgba(0x3b82f6ff), rgba(0x3b82f626)),
        crate::team::TeamKind::Swarm => (rgba(0xf59e0bff), rgba(0xf59e0b22)),
    }
}

pub fn team_kind_from_agent_id(agent_id: &str) -> Option<crate::team::TeamKind> {
    match agent_id {
        "team-workflow" => Some(crate::team::TeamKind::Workflow),
        "team-swarm" => Some(crate::team::TeamKind::Swarm),
        _ => None,
    }
}

/// Compact WF / SW kind tag shared by Sidebar, Waiting Inbox, and Mission Control cards.
pub fn render_team_kind_tag(kind: crate::team::TeamKind, font_family: &str) -> impl IntoElement {
    let (fg, bg) = team_kind_colors(kind);
    let tag = match kind {
        crate::team::TeamKind::Workflow => "WF",
        crate::team::TeamKind::Swarm => "SW",
    };
    div()
        .flex_shrink_0()
        .px_1()
        .py(px(1.0))
        .rounded(px(4.0))
        .bg(bg)
        .font_family(font_family.to_string())
        .text_size(px(8.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .child(tag)
}

/// Distinct semantic brand colors for each CLI coding agent `(fg, soft_bg)`.
pub fn agent_badge_colors(agent_id: &str) -> (Rgba, Rgba) {
    match agent_id {
        "claude" => (rgba(0xfb923cff), rgba(0xf9731626)),
        "codex" => (rgba(0x34d399ff), rgba(0x10b98126)),
        "agy" => (rgba(0x60a5faff), rgba(0x3b82f628)),
        "gemini" => (rgba(0xa78bfaff), rgba(0x8b5cf628)),
        "opencode" => (rgba(0x22d3eeff), rgba(0x06b6d426)),
        "pi" => (rgba(0xf09082ff), rgba(0xf0908226)),
        "copilot" => (rgba(0x818cf8ff), rgba(0x6366f126)),
        "cursor" => (rgba(0x94a3b8ff), rgba(0x64748b28)),
        "qwen" => (rgba(0x6d6afcff), rgba(0x5b5bf026)),
        "amp" => (rgba(0xff6b35ff), rgba(0xff6b3526)),
        "cline" => (rgba(0x14b8a6ff), rgba(0x14b8a626)),
        "kilo" => (rgba(0xeab308ff), rgba(0xeab30826)),
        "shell" => (rgba(0x4ade80ff), rgba(0x22c55e20)),
        "team-workflow" => team_kind_colors(crate::team::TeamKind::Workflow),
        "team-swarm" => team_kind_colors(crate::team::TeamKind::Swarm),
        _ => (rgba(0x94a3b8ff), rgba(0x64748b28)),
    }
}

/// Resolve agent badge colors, honoring a declarative `#RRGGBB` accent hex if configured.
pub fn agent_badge_colors_with_accent(agent_id: &str, accent_hex: Option<&str>) -> (Rgba, Rgba) {
    if let Some(hex) = accent_hex.and_then(parse_hex_rgb) {
        let fg = rgba((hex << 8) | 0xff);
        let bg = rgba((hex << 8) | 0x26);
        return (fg, bg);
    }
    agent_badge_colors(agent_id)
}

fn parse_hex_rgb(input: &str) -> Option<u32> {
    let s = input.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    u32::from_str_radix(s, 16).ok()
}

/// Native-style Minimize / Maximize / Close caption controls for Windows & Linux CSD titlebars.
pub fn render_windows_caption_buttons() -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(2.0))
        .pl_1p5()
        .ml_1()
        .border_l_1()
        .border_color(palette::border())
        .child(
            div()
                .w(px(28.0))
                .h(px(24.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(11.0))
                .text_color(palette::text_secondary())
                .hover(|s| {
                    s.bg(palette::surface_hover())
                        .text_color(palette::text_primary())
                })
                .window_control_area(WindowControlArea::Min)
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.minimize_window();
                    cx.stop_propagation();
                })
                .child("—"),
        )
        .child(
            div()
                .w(px(28.0))
                .h(px(24.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(11.0))
                .text_color(palette::text_secondary())
                .hover(|s| {
                    s.bg(palette::surface_hover())
                        .text_color(palette::text_primary())
                })
                .window_control_area(WindowControlArea::Max)
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.zoom_window();
                    cx.stop_propagation();
                })
                .child("□"),
        )
        .child(
            div()
                .w(px(28.0))
                .h(px(24.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(11.0))
                .text_color(palette::text_secondary())
                .hover(|s| s.bg(palette::status_danger()).text_color(rgba(0xffffffff)))
                .window_control_area(WindowControlArea::Close)
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.remove_window();
                    cx.stop_propagation();
                })
                .child("✕"),
        )
}

/// Semantic file-type color for file tree & changed/referenced file indicators.
pub fn file_type_color(filename: &str) -> Rgba {
    let ext = filename
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "rs" => rgba(0xf97316ff),
        "ts" | "tsx" => rgba(0x60a5faff),
        "js" | "jsx" | "mjs" => rgba(0xfacc15ff),
        "py" => rgba(0x38bdf8ff),
        "go" => rgba(0x22d3eeff),
        "md" | "mdx" | "txt" => rgba(0x2dd4bfff),
        "json" | "toml" | "yaml" | "yml" => rgba(0xc084fcff),
        "sh" | "zsh" | "bash" => rgba(0x4ade80ff),
        "css" | "scss" | "html" => rgba(0xf472b6ff),
        "sql" => rgba(0xfb923cff),
        _ => rgba(0x94a3b8ff),
    }
}
