use crate::iterm_profile::{default_iterm_ansi, ItermVisualProfile};
pub use alacritty_terminal::vte::ansi::Rgb;
use alacritty_terminal::vte::ansi::{Color, NamedColor};
use gpui::Rgba;

pub const MATCH_ITERM2_ID: &str = "match-iterm2";

#[derive(Debug, Clone, Copy)]
pub struct TerminalTheme {
    pub id: &'static str,
    pub name: &'static str,
    pub bg: Rgb,
    pub fg: Rgb,
    pub cursor: Rgb,
    pub selection_rgba: u32,
    pub ansi: [Rgb; 16],
    // Harmonized app chrome colors
    #[allow(dead_code)]
    pub chrome_bg: Rgb,
    #[allow(dead_code)]
    pub sidebar_bg: Rgb,
    pub surface: Rgb,
    #[allow(dead_code)]
    pub border: Rgb,
    pub accent: Rgb,
}

const fn rgb(hex: u32) -> Rgb {
    Rgb {
        r: ((hex >> 16) & 0xff) as u8,
        g: ((hex >> 8) & 0xff) as u8,
        b: (hex & 0xff) as u8,
    }
}

pub fn rgb_to_rgba(c: Rgb) -> Rgba {
    Rgba {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a: 1.0,
    }
}

pub fn rgb_with_alpha(c: Rgb, a: f32) -> Rgba {
    Rgba {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a,
    }
}

pub const THEMES: &[TerminalTheme] = &[
    // Default: authentic macOS iTerm2 + Oh My Zsh dark palette (true deep cobalt blue, crisp emerald/gold/crimson)
    TerminalTheme {
        id: "iterm-dark",
        name: "iTerm2 Dark (OMZ)",
        bg: rgb(0x0e1116),
        fg: rgb(0xe2e8f0),
        cursor: rgb(0x3b82f6),
        selection_rgba: 0x3b82f642,
        ansi: [
            rgb(0x1e222a), // black
            rgb(0xe05252), // red (OMZ git branch)
            rgb(0x34b354), // green (OMZ arrow ➜)
            rgb(0xd4a72c), // yellow (OMZ dirty ✗)
            rgb(0x2f6fed), // deep blue (OMZ git:() & CLI links/annotations)
            rgb(0x9d65db), // magenta
            rgb(0x1ea8b0), // teal cyan (OMZ current dir)
            rgb(0xd0d7de), // white
            rgb(0x636e7b), // bright black
            rgb(0xf47067), // bright red
            rgb(0x4ac26b), // bright green
            rgb(0xe3b341), // bright yellow
            rgb(0x4d8dff), // bright blue (true medium-deep blue, not pale sky-blue)
            rgb(0xb083f0), // bright magenta
            rgb(0x39c5cf), // bright cyan
            rgb(0xf0f6fc), // bright white
        ],
        chrome_bg: rgb(0x0b0d11),
        sidebar_bg: rgb(0x11141a),
        surface: rgb(0x191e27),
        border: rgb(0x252c38),
        accent: rgb(0x3b82f6),
    },
    // Authentic pure-black iTerm2 Classic Default (matches stock iTerm2 dark background)
    TerminalTheme {
        id: "iterm-classic",
        name: "iTerm2 Classic Black",
        bg: rgb(0x000000),
        fg: rgb(0xd9d9d9),
        cursor: rgb(0xc7c7c7),
        selection_rgba: 0x2563eb55,
        ansi: [
            rgb(0x000000),
            rgb(0xc91b00),
            rgb(0x00c200),
            rgb(0xc7c400),
            rgb(0x2b6be6), // classic iTerm2 deep blue (legible on pure black)
            rgb(0xca30c7),
            rgb(0x00c5c7),
            rgb(0xc7c7c7),
            rgb(0x686868),
            rgb(0xff6e67),
            rgb(0x5ffa68),
            rgb(0xfffc67),
            rgb(0x528bff),
            rgb(0xff77ff),
            rgb(0x60fdff),
            rgb(0xffffff),
        ],
        chrome_bg: rgb(0x0a0a0c),
        sidebar_bg: rgb(0x101114),
        surface: rgb(0x1a1c22),
        border: rgb(0x262932),
        accent: rgb(0x3b82f6),
    },
    // One Dark (calibrated with true deep blue instead of washed-out baby blue)
    TerminalTheme {
        id: "one-dark",
        name: "One Dark",
        bg: rgb(0x1c2028),
        fg: rgb(0xd8dee9),
        cursor: rgb(0x3b82f6),
        selection_rgba: 0x3b82f644,
        ansi: [
            rgb(0x282c34),
            rgb(0xe06c75),
            rgb(0x46b462),
            rgb(0xd9a959),
            rgb(0x3574f0), // true rich blue
            rgb(0xb668d8),
            rgb(0x2eaab5),
            rgb(0xabb2bf),
            rgb(0x5c6370),
            rgb(0xf07a82),
            rgb(0x67cc7f),
            rgb(0xebbf72),
            rgb(0x548af7), // crisp medium blue
            rgb(0xc882e8),
            rgb(0x4bc0ca),
            rgb(0xf2f5f9),
        ],
        chrome_bg: rgb(0x14171d),
        sidebar_bg: rgb(0x181c23),
        surface: rgb(0x232833),
        border: rgb(0x2f3644),
        accent: rgb(0x3b82f6),
    },
    TerminalTheme {
        id: "tokyo-night",
        name: "Tokyo Night",
        bg: rgb(0x1a1b26),
        fg: rgb(0xc0caf5),
        cursor: rgb(0x547cf7),
        selection_rgba: 0x3d59a166,
        ansi: [
            rgb(0x15161e),
            rgb(0xf7768e),
            rgb(0x9ece6a),
            rgb(0xe0af68),
            rgb(0x3d73dd),
            rgb(0xbb9af7),
            rgb(0x2ac3de),
            rgb(0xa9b1d6),
            rgb(0x414868),
            rgb(0xf7768e),
            rgb(0x9ece6a),
            rgb(0xe0af68),
            rgb(0x5c8ef7),
            rgb(0xbb9af7),
            rgb(0x56cfe1),
            rgb(0xc0caf5),
        ],
        chrome_bg: rgb(0x13141c),
        sidebar_bg: rgb(0x161722),
        surface: rgb(0x202231),
        border: rgb(0x2c2f44),
        accent: rgb(0x547cf7),
    },
    TerminalTheme {
        id: "catppuccin-mocha",
        name: "Catppuccin Mocha",
        bg: rgb(0x1e1e2e),
        fg: rgb(0xcdd6f4),
        cursor: rgb(0x548af7),
        selection_rgba: 0x548af744,
        ansi: [
            rgb(0x45475a),
            rgb(0xf38ba8),
            rgb(0xa6e3a1),
            rgb(0xf9e2af),
            rgb(0x4b7bec),
            rgb(0xcba6f7),
            rgb(0x74c7ec),
            rgb(0xbac2de),
            rgb(0x585b70),
            rgb(0xf38ba8),
            rgb(0xa6e3a1),
            rgb(0xf9e2af),
            rgb(0x6c9ef8),
            rgb(0xf5c2e7),
            rgb(0x94e2d5),
            rgb(0xa6adc8),
        ],
        chrome_bg: rgb(0x161622),
        sidebar_bg: rgb(0x181825),
        surface: rgb(0x252538),
        border: rgb(0x313244),
        accent: rgb(0x548af7),
    },
    TerminalTheme {
        id: "dracula",
        name: "Dracula",
        bg: rgb(0x21222c),
        fg: rgb(0xf8f8f2),
        cursor: rgb(0xbd93f9),
        selection_rgba: 0x44475a99,
        ansi: [
            rgb(0x21222c),
            rgb(0xff5555),
            rgb(0x50fa7b),
            rgb(0xf1fa8c),
            rgb(0x6272e4),
            rgb(0xff79c6),
            rgb(0x5bc8d8),
            rgb(0xf8f8f2),
            rgb(0x6272a4),
            rgb(0xff6e6e),
            rgb(0x69ff94),
            rgb(0xffffa5),
            rgb(0x8896ff),
            rgb(0xff92df),
            rgb(0x8be9fd),
            rgb(0xffffff),
        ],
        chrome_bg: rgb(0x191a22),
        sidebar_bg: rgb(0x1c1d26),
        surface: rgb(0x282a36),
        border: rgb(0x383b4d),
        accent: rgb(0x7c8cf8),
    },
    TerminalTheme {
        id: "solarized-dark",
        name: "Solarized Dark",
        bg: rgb(0x002b36),
        fg: rgb(0x93a1a1),
        cursor: rgb(0x268bd2),
        selection_rgba: 0x268bd244,
        ansi: [
            rgb(0x073642),
            rgb(0xdc322f),
            rgb(0x859900),
            rgb(0xb58900),
            rgb(0x268bd2),
            rgb(0xd33682),
            rgb(0x2aa198),
            rgb(0xeee8d5),
            rgb(0x586e75),
            rgb(0xcb4b16),
            rgb(0x859900),
            rgb(0xb58900),
            rgb(0x4aa3df),
            rgb(0x6c71c4),
            rgb(0x93a1a1),
            rgb(0xfdf6e3),
        ],
        chrome_bg: rgb(0x00212b),
        sidebar_bg: rgb(0x002530),
        surface: rgb(0x073642),
        border: rgb(0x134a58),
        accent: rgb(0x268bd2),
    },
    TerminalTheme {
        id: "github-dark",
        name: "GitHub Dark",
        bg: rgb(0x0d1117),
        fg: rgb(0xe6edf3),
        cursor: rgb(0x2f81f7),
        selection_rgba: 0x2f81f744,
        ansi: [
            rgb(0x484f58),
            rgb(0xf85149),
            rgb(0x3fb950),
            rgb(0xd29922),
            rgb(0x2f81f7),
            rgb(0xa371f7),
            rgb(0x2da4a8),
            rgb(0xb1bac4),
            rgb(0x6e7681),
            rgb(0xff7b72),
            rgb(0x56d364),
            rgb(0xe3b341),
            rgb(0x58a6ff),
            rgb(0xd2a8ff),
            rgb(0x56d4dd),
            rgb(0xf0f6fc),
        ],
        chrome_bg: rgb(0x090c10),
        sidebar_bg: rgb(0x10151d),
        surface: rgb(0x161b22),
        border: rgb(0x28303b),
        accent: rgb(0x2f81f7),
    },
];

pub fn get_theme(id: &str) -> &'static TerminalTheme {
    THEMES.iter().find(|t| t.id == id).unwrap_or(&THEMES[0])
}

/// Resolves a theme ID into a concrete `TerminalTheme`, dynamically synthesizing
/// `match-iterm2` from the user's actual local iTerm2 Default profile when selected.
pub fn resolve_theme(id: &str, iterm: Option<&ItermVisualProfile>) -> TerminalTheme {
    if id == MATCH_ITERM2_ID {
        if let Some(p) = iterm {
            return TerminalTheme {
                id: MATCH_ITERM2_ID,
                name: "Match iTerm2",
                bg: p.bg,
                fg: p.fg,
                cursor: p.cursor,
                selection_rgba: p.selection_rgba,
                ansi: p.ansi,
                // Crisp 3-tier dark-slate chrome elevation so side panels cleanly frame a #000000 terminal
                chrome_bg: lift_chrome(p.bg, 14, 17, 23),
                sidebar_bg: lift_chrome(p.bg, 18, 22, 30),
                surface: lift_chrome(p.bg, 27, 33, 45),
                border: lift_chrome(p.bg, 41, 50, 66),
                accent: rgb(0x3b82f6),
            };
        }
        return TerminalTheme {
            id: MATCH_ITERM2_ID,
            name: "Match iTerm2",
            bg: rgb(0x000000),
            fg: rgb(0xbbbbbb),
            cursor: rgb(0xbbbbbb),
            selection_rgba: 0xb5d5ff55,
            ansi: default_iterm_ansi(),
            chrome_bg: rgb(0x0e1117),
            sidebar_bg: rgb(0x12161e),
            surface: rgb(0x1b212d),
            border: rgb(0x293242),
            accent: rgb(0x3b82f6),
        };
    }
    *get_theme(id)
}

fn lift_chrome(bg: Rgb, r_add: u8, g_add: u8, b_add: u8) -> Rgb {
    let luma = (bg.r as u16 + bg.g as u16 + bg.b as u16) / 3;
    if luma < 40 {
        Rgb {
            r: bg.r.saturating_add(r_add),
            g: bg.g.saturating_add(g_add),
            b: bg.b.saturating_add(b_add),
        }
    } else {
        Rgb {
            r: bg.r.saturating_sub(r_add / 2),
            g: bg.g.saturating_sub(g_add / 2),
            b: bg.b.saturating_sub(b_add / 2),
        }
    }
}

/// Choose the best installed developer / Nerd Font from system font list across macOS, Windows, and Linux.
pub fn pick_best_mono_font(installed: &[String]) -> String {
    const PREFERRED: &[&str] = &[
        "MesloLGS NF",
        "MesloLGS Nerd Font",
        "MesloLGS Nerd Font Mono",
        "CaskaydiaCove Nerd Font",
        "CaskaydiaCove Nerd Font Mono",
        "Cascadia Code",
        "Cascadia Mono",
        "JetBrainsMono Nerd Font",
        "JetBrainsMono Nerd Font Mono",
        "JetBrains Mono",
        "Hack Nerd Font",
        "Hack Nerd Font Mono",
        "FiraCode Nerd Font",
        "FiraCode Nerd Font Mono",
        "Fira Code",
        "SF Mono",
        "Consolas",
        "Menlo",
        "Monaco",
        "DejaVu Sans Mono",
    ];
    for candidate in PREFERRED {
        if let Some(exact) = installed.iter().find(|f| f.eq_ignore_ascii_case(candidate)) {
            return exact.clone();
        }
    }
    if cfg!(target_os = "windows") {
        "Consolas".to_string()
    } else if cfg!(target_os = "macos") {
        "SF Mono".to_string()
    } else {
        "DejaVu Sans Mono".to_string()
    }
}

/// Curated list of available monospace/Nerd fonts installed on this machine.
pub fn filter_mono_fonts(installed: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    const KNOWN: &[&str] = &[
        "MesloLGS NF",
        "MesloLGS Nerd Font",
        "MesloLGS Nerd Font Mono",
        "CaskaydiaCove Nerd Font",
        "CaskaydiaCove Nerd Font Mono",
        "Cascadia Code",
        "Cascadia Mono",
        "JetBrainsMono Nerd Font",
        "JetBrainsMono Nerd Font Mono",
        "JetBrains Mono",
        "Hack Nerd Font",
        "Hack Nerd Font Mono",
        "FiraCode Nerd Font",
        "FiraCode Nerd Font Mono",
        "Fira Code",
        "SF Mono",
        "Consolas",
        "Menlo",
        "Monaco",
        "DejaVu Sans Mono",
        "PT Mono",
        "Courier New",
    ];
    for candidate in KNOWN {
        if let Some(found) = installed.iter().find(|f| f.eq_ignore_ascii_case(candidate)) {
            if !out.iter().any(|x| x.eq_ignore_ascii_case(found)) {
                out.push(found.clone());
            }
        }
    }
    for font in installed {
        let lower = font.to_lowercase();
        if (lower.contains("nerd")
            || lower.contains("mono")
            || lower.contains("code")
            || lower.contains("consolas"))
            && !lower.starts_with('.')
            && !out.iter().any(|x| x.eq_ignore_ascii_case(font))
        {
            out.push(font.clone());
            if out.len() >= 14 {
                break;
            }
        }
    }
    if out.is_empty() {
        if cfg!(target_os = "windows") {
            out.push("Cascadia Mono".to_string());
            out.push("Consolas".to_string());
        } else if cfg!(target_os = "macos") {
            out.push("SF Mono".to_string());
            out.push("Menlo".to_string());
        } else {
            out.push("DejaVu Sans Mono".to_string());
        }
    }
    out
}

pub fn resolve_color(theme: &TerminalTheme, color: Color, dim: bool) -> Rgb {
    let base = match color {
        Color::Spec(c) => c,
        Color::Named(named) => match named {
            NamedColor::Black | NamedColor::DimBlack => theme.ansi[0],
            NamedColor::Red | NamedColor::DimRed => theme.ansi[1],
            NamedColor::Green | NamedColor::DimGreen => theme.ansi[2],
            NamedColor::Yellow | NamedColor::DimYellow => theme.ansi[3],
            NamedColor::Blue | NamedColor::DimBlue => theme.ansi[4],
            NamedColor::Magenta | NamedColor::DimMagenta => theme.ansi[5],
            NamedColor::Cyan | NamedColor::DimCyan => theme.ansi[6],
            NamedColor::White | NamedColor::DimWhite => theme.ansi[7],
            NamedColor::BrightBlack => theme.ansi[8],
            NamedColor::BrightRed => theme.ansi[9],
            NamedColor::BrightGreen => theme.ansi[10],
            NamedColor::BrightYellow => theme.ansi[11],
            NamedColor::BrightBlue => theme.ansi[12],
            NamedColor::BrightMagenta => theme.ansi[13],
            NamedColor::BrightCyan => theme.ansi[14],
            NamedColor::BrightWhite | NamedColor::BrightForeground => theme.ansi[15],
            NamedColor::Foreground | NamedColor::DimForeground => theme.fg,
            NamedColor::Background => theme.bg,
            NamedColor::Cursor => theme.cursor,
        },
        Color::Indexed(idx) => indexed_256(theme, idx),
    };
    if dim {
        Rgb {
            r: (base.r as u16 * 2 / 3) as u8,
            g: (base.g as u16 * 2 / 3) as u8,
            b: (base.b as u16 * 2 / 3) as u8,
        }
    } else {
        base
    }
}

fn indexed_256(theme: &TerminalTheme, idx: u8) -> Rgb {
    match idx {
        0..=15 => theme.ansi[idx as usize],
        16..=231 => {
            let n = idx - 16;
            let r = n / 36;
            let g = (n % 36) / 6;
            let b = n % 6;
            let map = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Rgb {
                r: map(r),
                g: map(g),
                b: map(b),
            }
        }
        232..=255 => {
            let v = 8 + (idx - 232) * 10;
            Rgb { r: v, g: v, b: v }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_all_curated_themes_and_colors() {
        assert_eq!(THEMES.len(), 8);
        assert_eq!(get_theme("iterm-dark").name, "iTerm2 Dark (OMZ)");
        assert_eq!(get_theme("iterm-classic").name, "iTerm2 Classic Black");
        assert_eq!(get_theme("unknown-theme").id, "iterm-dark");

        let theme = get_theme("iterm-dark");
        let fg = resolve_color(theme, Color::Named(NamedColor::Foreground), false);
        let dim_fg = resolve_color(theme, Color::Named(NamedColor::Foreground), true);
        assert_eq!(fg, theme.fg);
        assert!(dim_fg.r < fg.r && dim_fg.g < fg.g && dim_fg.b < fg.b);

        let gray = resolve_color(theme, Color::Indexed(232), false);
        assert_eq!(gray, Rgb { r: 8, g: 8, b: 8 });
    }

    #[test]
    fn picks_best_nerd_or_mono_font() {
        let installed = vec![
            "Arial".to_string(),
            "Menlo".to_string(),
            "MesloLGS NF".to_string(),
            "SF Mono".to_string(),
        ];
        assert_eq!(pick_best_mono_font(&installed), "MesloLGS NF");
        let fallback = vec!["Arial".to_string(), "SF Mono".to_string()];
        assert_eq!(pick_best_mono_font(&fallback), "SF Mono");
    }
}
