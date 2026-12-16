use alacritty_terminal::vte::ansi::Rgb;
use serde_json::Value;
#[cfg(target_os = "macos")]
use std::process::Command;

/// Visual-only subset of macOS iTerm2's default Bookmark profile.
/// Strictly read-only and never touches commands, history, or credentials.
#[derive(Clone, Debug)]
pub struct ItermVisualProfile {
    pub profile_name: String,
    pub font_family: String,
    pub font_size: f32,
    pub vertical_spacing: f32,
    pub bg: Rgb,
    pub fg: Rgb,
    pub cursor: Rgb,
    pub selection_rgba: u32,
    pub ansi: [Rgb; 16],
}

/// Read the local macOS iTerm2 default bookmark's visual settings (font + 16 ANSI colors + bg/fg).
/// Returns `None` gracefully on non-macOS or if iTerm2 isn't configured.
#[cfg(target_os = "macos")]
pub fn load_iterm2_default_visual_profile() -> Option<ItermVisualProfile> {
    let home = dirs::home_dir()?;
    let plist_path = home
        .join("Library")
        .join("Preferences")
        .join("com.googlecode.iterm2.plist");
    if !plist_path.is_file() {
        return None;
    }
    let output = Command::new("/usr/bin/plutil")
        .args(["-convert", "json", "-o", "-"])
        .arg(&plist_path)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let json_text = String::from_utf8_lossy(&output.stdout);
    parse_iterm2_plist_json(&json_text)
}

#[cfg(not(target_os = "macos"))]
pub fn load_iterm2_default_visual_profile() -> Option<ItermVisualProfile> {
    None
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn parse_iterm2_plist_json(json_str: &str) -> Option<ItermVisualProfile> {
    let root: Value = serde_json::from_str(json_str).ok()?;
    let default_guid = root.get("Default Bookmark Guid").and_then(Value::as_str);
    let bookmarks = root.get("New Bookmarks")?.as_array()?;
    let bm = default_guid
        .and_then(|guid| {
            bookmarks
                .iter()
                .find(|b| b.get("Guid").and_then(Value::as_str) == Some(guid))
        })
        .or_else(|| bookmarks.first())?;

    let profile_name = bm
        .get("Name")
        .and_then(Value::as_str)
        .unwrap_or("Default")
        .to_string();

    let (font_family, font_size) = bm
        .get("Normal Font")
        .and_then(Value::as_str)
        .and_then(parse_iterm_font_spec)
        .unwrap_or_else(|| ("Monaco".to_string(), 12.0));

    let vertical_spacing = bm
        .get("Vertical Spacing")
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(0.85, 1.8))
        .unwrap_or(1.0);

    let bg = parse_iterm_rgb(bm.get("Background Color")).unwrap_or(Rgb { r: 0, g: 0, b: 0 });
    let fg = parse_iterm_rgb(bm.get("Foreground Color")).unwrap_or(Rgb {
        r: 0xbb,
        g: 0xbb,
        b: 0xbb,
    });
    let cursor = parse_iterm_rgb(bm.get("Cursor Color")).unwrap_or(fg);
    let sel_rgb = parse_iterm_rgb(bm.get("Selection Color")).unwrap_or(Rgb {
        r: 0xb5,
        g: 0xd5,
        b: 0xff,
    });
    let selection_rgba =
        ((sel_rgb.r as u32) << 24) | ((sel_rgb.g as u32) << 16) | ((sel_rgb.b as u32) << 8) | 0x55;

    let fallback_ansi = default_iterm_ansi();
    let mut ansi = fallback_ansi;
    for (i, slot) in ansi.iter_mut().enumerate() {
        let key = format!("Ansi {i} Color");
        if let Some(c) = parse_iterm_rgb(bm.get(&key)) {
            *slot = c;
        }
    }

    Some(ItermVisualProfile {
        profile_name,
        font_family,
        font_size,
        vertical_spacing,
        bg,
        fg,
        cursor,
        selection_rgba,
        ansi,
    })
}

/// Parses iTerm2's `"Normal Font"` string (e.g. `"Monaco 12"`, `"MesloLGS-NF-Regular 13"`, `"JetBrainsMonoNF-Regular 13.5"`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn parse_iterm_font_spec(spec: &str) -> Option<(String, f32)> {
    let trimmed = spec.trim();
    let (raw_name, size_str) = trimmed.rsplit_once(' ')?;
    let size = size_str.parse::<f32>().ok()?.clamp(9.0, 28.0);
    let family = normalize_postscript_font_family(raw_name.trim());
    if family.is_empty() {
        return None;
    }
    Some((family, size))
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn normalize_postscript_font_family(raw: &str) -> String {
    let cleaned = raw
        .strip_suffix("-Regular")
        .or_else(|| raw.strip_suffix("-Medium"))
        .or_else(|| raw.strip_suffix("-Book"))
        .unwrap_or(raw);
    match cleaned {
        "SFMono" => "SF Mono".to_string(),
        "JetBrainsMono" => "JetBrains Mono".to_string(),
        "JetBrainsMonoNF" | "JetBrainsMonoNerdFont" => "JetBrainsMono Nerd Font".to_string(),
        "MesloLGS-NF" | "MesloLGSNF" => "MesloLGS NF".to_string(),
        "FiraCode" => "Fira Code".to_string(),
        "PTMono" => "PT Mono".to_string(),
        other => other.replace('-', " "),
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_iterm_rgb(val: Option<&Value>) -> Option<Rgb> {
    let obj = val?.as_object()?;
    let r = obj.get("Red Component")?.as_f64()?;
    let g = obj.get("Green Component")?.as_f64()?;
    let b = obj.get("Blue Component")?.as_f64()?;
    Some(Rgb {
        r: (r.clamp(0.0, 1.0) * 255.0).round() as u8,
        g: (g.clamp(0.0, 1.0) * 255.0).round() as u8,
        b: (b.clamp(0.0, 1.0) * 255.0).round() as u8,
    })
}

pub const fn default_iterm_ansi() -> [Rgb; 16] {
    [
        Rgb {
            r: 0x00,
            g: 0x00,
            b: 0x00,
        },
        Rgb {
            r: 0xbb,
            g: 0x00,
            b: 0x00,
        },
        Rgb {
            r: 0x00,
            g: 0xbb,
            b: 0x00,
        },
        Rgb {
            r: 0xbb,
            g: 0xbb,
            b: 0x00,
        },
        Rgb {
            r: 0x00,
            g: 0x00,
            b: 0xbb,
        },
        Rgb {
            r: 0xbb,
            g: 0x00,
            b: 0xbb,
        },
        Rgb {
            r: 0x00,
            g: 0xbb,
            b: 0xbb,
        },
        Rgb {
            r: 0xbb,
            g: 0xbb,
            b: 0xbb,
        },
        Rgb {
            r: 0x55,
            g: 0x55,
            b: 0x55,
        },
        Rgb {
            r: 0xff,
            g: 0x55,
            b: 0x55,
        },
        Rgb {
            r: 0x55,
            g: 0xff,
            b: 0x55,
        },
        Rgb {
            r: 0xff,
            g: 0xff,
            b: 0x55,
        },
        Rgb {
            r: 0x55,
            g: 0x55,
            b: 0xff,
        },
        Rgb {
            r: 0xff,
            g: 0x55,
            b: 0xff,
        },
        Rgb {
            r: 0x55,
            g: 0xff,
            b: 0xff,
        },
        Rgb {
            r: 0xff,
            g: 0xff,
            b: 0xff,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iterm2_font_specs_cleanly() {
        assert_eq!(
            parse_iterm_font_spec("Monaco 12"),
            Some(("Monaco".to_string(), 12.0))
        );
        assert_eq!(
            parse_iterm_font_spec("MesloLGS-NF-Regular 13"),
            Some(("MesloLGS NF".to_string(), 13.0))
        );
        assert_eq!(
            parse_iterm_font_spec("SFMono-Regular 12.5"),
            Some(("SF Mono".to_string(), 12.5))
        );
    }

    #[test]
    fn parses_iterm2_plist_json_default_bookmark() {
        let sample = r#"{
            "Default Bookmark Guid": "g-default",
            "New Bookmarks": [
                {
                    "Guid": "g-default",
                    "Name": "Default",
                    "Normal Font": "Monaco 12",
                    "Vertical Spacing": 1.0,
                    "Background Color": {"Red Component": 0.0, "Green Component": 0.0, "Blue Component": 0.0},
                    "Foreground Color": {"Red Component": 0.7333, "Green Component": 0.7333, "Blue Component": 0.7333},
                    "Ansi 4 Color": {"Red Component": 0.0, "Green Component": 0.0, "Blue Component": 0.7333}
                }
            ]
        }"#;
        let p = parse_iterm2_plist_json(sample).expect("parses bookmark");
        assert_eq!(p.font_family, "Monaco");
        assert_eq!(p.font_size, 12.0);
        assert_eq!(p.bg, Rgb { r: 0, g: 0, b: 0 });
        assert_eq!(p.ansi[4], Rgb { r: 0, g: 0, b: 187 });
    }
}
