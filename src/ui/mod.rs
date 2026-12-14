pub mod icons;
pub mod modals;
pub mod right_panel;
pub mod sidebar;
pub mod terminal_view;
pub mod text_input;
pub mod topbar;
pub mod workspace;

use crate::themes::{self, TerminalTheme};
use gpui::{div, prelude::*, px, rgba, IntoElement, MouseButton, Rgba, WindowControlArea};

/// Theme-aware chrome colors so sidebar/topbar/modals harmonize with any selected iTerm2 theme.
#[derive(Clone, Copy)]
pub struct ThemeChrome {
    pub app_bg: Rgba,
    pub sidebar_bg: Rgba,
    pub topbar_bg: Rgba,
    pub surface: Rgba,
    pub border: Rgba,
    pub accent: Rgba,
    pub accent_soft: Rgba,
    pub accent_border: Rgba,
}

impl ThemeChrome {
    pub fn from_theme(t: &TerminalTheme) -> Self {
        Self {
            app_bg: themes::rgb_to_rgba(t.chrome_bg),
            sidebar_bg: themes::rgb_to_rgba(t.sidebar_bg),
            topbar_bg: themes::rgb_to_rgba(t.chrome_bg),
            surface: themes::rgb_to_rgba(t.surface),
            border: themes::rgb_to_rgba(t.border),
            accent: themes::rgb_to_rgba(t.accent),
            accent_soft: themes::rgb_with_alpha(t.accent, 0.14),
            accent_border: themes::rgb_with_alpha(t.accent, 0.45),
        }
    }
}

/// Shared neutral/status tokens for Breso's native GPUI chrome.
pub mod palette {
    use super::*;

    pub fn app_bg() -> Rgba {
        rgba(0x0c0e12ff)
    }
    pub fn surface() -> Rgba {
        rgba(0x1b2029ff)
    }
    pub fn surface_hover() -> Rgba {
        rgba(0x252c39ff)
    }
    pub fn surface_active() -> Rgba {
        rgba(0x2a3548ff)
    }
    pub fn modal_bg() -> Rgba {
        rgba(0x161a22ff)
    }
    pub fn modal_backdrop() -> Rgba {
        rgba(0x05070bcc)
    }
    pub fn border() -> Rgba {
        rgba(0x262d3aff)
    }
    pub fn border_strong() -> Rgba {
        rgba(0x364257ff)
    }
    pub fn text_primary() -> Rgba {
        rgba(0xe8edf4ff)
    }
    pub fn text_secondary() -> Rgba {
        rgba(0x9aa8baff)
    }
    pub fn text_muted() -> Rgba {
        rgba(0x667488ff)
    }
    pub fn accent() -> Rgba {
        rgba(0x3b82f6ff)
    }
    pub fn accent_soft() -> Rgba {
        rgba(0x3b82f624)
    }
    pub fn accent_border() -> Rgba {
        rgba(0x3b82f678)
    }
    pub fn status_running() -> Rgba {
        rgba(0x22c55eff)
    }
    pub fn status_attention() -> Rgba {
        rgba(0x3b82f6ff)
    }
    pub fn status_idle() -> Rgba {
        rgba(0x5c6778ff)
    }
    pub fn status_warn() -> Rgba {
        rgba(0xeab308ff)
    }
    pub fn status_danger() -> Rgba {
        rgba(0xef4444ff)
    }
    pub fn folder_amber() -> Rgba {
        rgba(0xe5a93cff)
    }
    pub fn branch_violet() -> Rgba {
        rgba(0xa78bfaff)
    }
    pub fn branch_violet_soft() -> Rgba {
        rgba(0xa78bfa22)
    }
    pub fn link_blue() -> Rgba {
        rgba(0x60a5faff)
    }
    pub fn link_blue_soft() -> Rgba {
        rgba(0x3b82f61e)
    }
    pub fn diff_amber() -> Rgba {
        rgba(0xf59e0bff)
    }
    pub fn diff_amber_soft() -> Rgba {
        rgba(0xf59e0b1f)
    }
    pub fn ref_purple() -> Rgba {
        rgba(0xc084fcff)
    }
    pub fn ref_purple_soft() -> Rgba {
        rgba(0xa855f71f)
    }
}

/// Distinct semantic brand colors for each CLI coding agent `(fg, soft_bg)`.
pub fn agent_badge_colors(agent_id: &str) -> (Rgba, Rgba) {
    match agent_id {
        "claude" => (rgba(0xfb923cff), rgba(0xf9731624)),
        "codex" => (rgba(0x34d399ff), rgba(0x10b98124)),
        "agy" => (rgba(0x60a5faff), rgba(0x3b82f626)),
        "gemini" => (rgba(0xa78bfaff), rgba(0x8b5cf626)),
        "opencode" => (rgba(0x22d3eeff), rgba(0x06b6d424)),
        "aider" => (rgba(0xfb7185ff), rgba(0xf43f5e24)),
        _ => (rgba(0x94a3b8ff), rgba(0x64748b26)),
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
///
/// Each button registers GPUI's `WindowControlArea` (enabling Windows 11 Snap Layouts on hover
/// over Maximize) AND invokes the corresponding `Window` method on left-click.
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
