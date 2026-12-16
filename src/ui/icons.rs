use gpui::{canvas, point, prelude::*, px, IntoElement, PathBuilder, Rgba};

#[derive(Clone, Copy, Debug)]
pub enum IconKind {
    ArrowDown,
    Search,
    ExternalLink,
    SidebarLeft,
    SidebarRight,
    SplitBottom,
    Sliders,
    Folder,
    FolderOpen,
    FolderPlus,
    RemoteHost,
    FileDoc,
    Link,
    GitDiff,
    FoldVertical,
    Refresh,
    Close,
    Terminal,
    BentoGrid,
    Inbox,
    Plus,
    Smartphone,
}

/// Renders a razor-sharp 16x16 Retina vector stroke icon directly on the GPU via GPUI PathBuilder.
pub fn icon(kind: IconKind, size_px: f32, color: Rgba) -> impl IntoElement {
    canvas(
        move |_bounds, _window, _cx| {},
        move |bounds, _, window, _cx| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let s = f32::from(bounds.size.width).min(f32::from(bounds.size.height)) / 16.0;
            let p = |x: f32, y: f32| point(px(ox + x * s), px(oy + y * s));

            let mut pb = PathBuilder::stroke(px((1.55 * s).clamp(1.2, 2.0)));

            match kind {
                IconKind::ArrowDown => {
                    // Clean downward arrow (centered shaft + crisp chevron head)
                    pb.move_to(p(8.0, 3.0));
                    pb.line_to(p(8.0, 12.6));
                    pb.move_to(p(3.8, 8.6));
                    pb.line_to(p(8.0, 12.8));
                    pb.line_to(p(12.2, 8.6));
                }
                IconKind::Search => {
                    // Octagon/circle ring + diagonal handle
                    let cx = 7.0;
                    let cy = 7.0;
                    let r = 4.2;
                    let steps = 16;
                    for i in 0..=steps {
                        let ang = (i as f32 / steps as f32) * std::f32::consts::TAU;
                        let pt = p(cx + r * ang.cos(), cy + r * ang.sin());
                        if i == 0 {
                            pb.move_to(pt);
                        } else {
                            pb.line_to(pt);
                        }
                    }
                    pb.move_to(p(10.2, 10.2));
                    pb.line_to(p(13.6, 13.6));
                }
                IconKind::ExternalLink => {
                    // Open box + top-right arrow
                    pb.move_to(p(11.5, 9.0));
                    pb.line_to(p(11.5, 13.0));
                    pb.line_to(p(3.0, 13.0));
                    pb.line_to(p(3.0, 4.5));
                    pb.line_to(p(7.0, 4.5));
                    pb.move_to(p(9.2, 3.0));
                    pb.line_to(p(13.0, 3.0));
                    pb.line_to(p(13.0, 6.8));
                    pb.move_to(p(7.5, 8.5));
                    pb.line_to(p(13.0, 3.0));
                }
                IconKind::SidebarLeft => {
                    // Rounded rect + left vertical split bar
                    pb.move_to(p(2.5, 3.0));
                    pb.line_to(p(13.5, 3.0));
                    pb.line_to(p(13.5, 13.0));
                    pb.line_to(p(2.5, 13.0));
                    pb.line_to(p(2.5, 3.0));
                    pb.move_to(p(6.2, 3.0));
                    pb.line_to(p(6.2, 13.0));
                }
                IconKind::SidebarRight => {
                    // Rounded rect + right vertical split bar
                    pb.move_to(p(2.5, 3.0));
                    pb.line_to(p(13.5, 3.0));
                    pb.line_to(p(13.5, 13.0));
                    pb.line_to(p(2.5, 13.0));
                    pb.line_to(p(2.5, 3.0));
                    pb.move_to(p(9.8, 3.0));
                    pb.line_to(p(9.8, 13.0));
                }
                IconKind::Sliders => {
                    // Crisp horizontal settings sliders (cleaner at 14px than tiny gear teeth)
                    pb.move_to(p(2.5, 4.5));
                    pb.line_to(p(13.5, 4.5));
                    pb.move_to(p(6.0, 2.8));
                    pb.line_to(p(6.0, 6.2));

                    pb.move_to(p(2.5, 8.0));
                    pb.line_to(p(13.5, 8.0));
                    pb.move_to(p(10.5, 6.3));
                    pb.line_to(p(10.5, 9.7));

                    pb.move_to(p(2.5, 11.5));
                    pb.line_to(p(13.5, 11.5));
                    pb.move_to(p(5.0, 9.8));
                    pb.line_to(p(5.0, 13.2));
                }
                IconKind::Folder => {
                    pb.move_to(p(2.2, 4.0));
                    pb.line_to(p(6.2, 4.0));
                    pb.line_to(p(7.6, 5.5));
                    pb.line_to(p(13.8, 5.5));
                    pb.line_to(p(13.8, 12.6));
                    pb.line_to(p(2.2, 12.6));
                    pb.line_to(p(2.2, 4.0));
                }
                IconKind::FolderOpen => {
                    pb.move_to(p(2.0, 4.0));
                    pb.line_to(p(6.0, 4.0));
                    pb.line_to(p(7.3, 5.4));
                    pb.line_to(p(13.2, 5.4));
                    pb.line_to(p(13.2, 7.6));
                    pb.move_to(p(2.0, 4.0));
                    pb.line_to(p(2.0, 12.5));
                    pb.line_to(p(12.6, 12.5));
                    pb.line_to(p(14.4, 7.6));
                    pb.line_to(p(3.8, 7.6));
                    pb.line_to(p(2.0, 12.5));
                }
                IconKind::FolderPlus => {
                    pb.move_to(p(2.2, 4.0));
                    pb.line_to(p(6.2, 4.0));
                    pb.line_to(p(7.6, 5.5));
                    pb.line_to(p(13.8, 5.5));
                    pb.line_to(p(13.8, 12.5));
                    pb.line_to(p(2.2, 12.5));
                    pb.line_to(p(2.2, 4.0));
                    pb.move_to(p(8.0, 7.2));
                    pb.line_to(p(8.0, 10.8));
                    pb.move_to(p(6.2, 9.0));
                    pb.line_to(p(9.8, 9.0));
                }
                IconKind::RemoteHost => {
                    // Two stacked server blades with crisp indicator pins (signals remote SSH host)
                    pb.move_to(p(2.5, 3.0));
                    pb.line_to(p(13.5, 3.0));
                    pb.line_to(p(13.5, 7.2));
                    pb.line_to(p(2.5, 7.2));
                    pb.line_to(p(2.5, 3.0));
                    pb.move_to(p(4.8, 5.1));
                    pb.line_to(p(5.8, 5.1));

                    pb.move_to(p(2.5, 9.0));
                    pb.line_to(p(13.5, 9.0));
                    pb.line_to(p(13.5, 13.2));
                    pb.line_to(p(2.5, 13.2));
                    pb.line_to(p(2.5, 9.0));
                    pb.move_to(p(4.8, 11.1));
                    pb.line_to(p(5.8, 11.1));
                }
                IconKind::FileDoc => {
                    pb.move_to(p(3.5, 2.5));
                    pb.line_to(p(9.5, 2.5));
                    pb.line_to(p(12.5, 5.5));
                    pb.line_to(p(12.5, 13.5));
                    pb.line_to(p(3.5, 13.5));
                    pb.line_to(p(3.5, 2.5));
                    pb.move_to(p(9.5, 2.5));
                    pb.line_to(p(9.5, 5.5));
                    pb.line_to(p(12.5, 5.5));
                }
                IconKind::Link => {
                    pb.move_to(p(6.8, 9.2));
                    pb.line_to(p(9.2, 6.8));
                    pb.move_to(p(6.0, 6.0));
                    pb.line_to(p(3.6, 8.4));
                    pb.line_to(p(3.6, 10.6));
                    pb.line_to(p(5.4, 12.4));
                    pb.line_to(p(7.6, 12.4));
                    pb.line_to(p(10.0, 10.0));
                    pb.move_to(p(10.0, 10.0));
                    pb.move_to(p(6.0, 6.0));
                    pb.line_to(p(8.4, 3.6));
                    pb.line_to(p(10.6, 3.6));
                    pb.line_to(p(12.4, 5.4));
                    pb.line_to(p(12.4, 7.6));
                    pb.line_to(p(10.0, 10.0));
                }
                IconKind::GitDiff => {
                    pb.move_to(p(4.5, 3.0));
                    pb.line_to(p(4.5, 13.0));
                    pb.move_to(p(11.5, 5.0));
                    pb.line_to(p(11.5, 9.0));
                    pb.line_to(p(7.0, 9.0));
                    pb.line_to(p(4.5, 11.2));
                    pb.move_to(p(3.2, 4.2));
                    pb.line_to(p(5.8, 4.2));
                    pb.move_to(p(10.2, 4.2));
                    pb.line_to(p(12.8, 4.2));
                }
                IconKind::FoldVertical => {
                    // Top arrow down + bottom arrow up toward middle divider
                    pb.move_to(p(5.2, 3.2));
                    pb.line_to(p(8.0, 6.0));
                    pb.line_to(p(10.8, 3.2));
                    pb.move_to(p(2.8, 8.0));
                    pb.line_to(p(13.2, 8.0));
                    pb.move_to(p(5.2, 12.8));
                    pb.line_to(p(8.0, 10.0));
                    pb.line_to(p(10.8, 12.8));
                }
                IconKind::Refresh => {
                    let cx = 8.0;
                    let cy = 8.0;
                    let r = 4.6;
                    let steps = 14;
                    for i in 0..=steps {
                        let t = i as f32 / steps as f32;
                        let ang = -0.3 + t * (std::f32::consts::TAU * 0.78);
                        let pt = p(cx + r * ang.cos(), cy + r * ang.sin());
                        if i == 0 {
                            pb.move_to(pt);
                        } else {
                            pb.line_to(pt);
                        }
                    }
                    pb.move_to(p(10.6, 4.2));
                    pb.line_to(p(12.8, 6.5));
                    pb.line_to(p(10.0, 7.2));
                }
                IconKind::Close => {
                    pb.move_to(p(4.0, 4.0));
                    pb.line_to(p(12.0, 12.0));
                    pb.move_to(p(12.0, 4.0));
                    pb.line_to(p(4.0, 12.0));
                }
                IconKind::SplitBottom => {
                    pb.move_to(p(2.5, 3.0));
                    pb.line_to(p(13.5, 3.0));
                    pb.line_to(p(13.5, 13.0));
                    pb.line_to(p(2.5, 13.0));
                    pb.line_to(p(2.5, 3.0));
                    pb.move_to(p(2.5, 9.2));
                    pb.line_to(p(13.5, 9.2));
                }
                IconKind::Terminal => {
                    // Crisp Breso `>_` prompt mark
                    pb.move_to(p(3.0, 4.2));
                    pb.line_to(p(7.2, 8.0));
                    pb.line_to(p(3.0, 11.8));
                    pb.move_to(p(8.2, 11.8));
                    pb.line_to(p(13.2, 11.8));
                }
                IconKind::BentoGrid => {
                    // 2x2 asymmetric tactile bento dashboard tiles
                    pb.move_to(p(2.4, 2.6));
                    pb.line_to(p(7.0, 2.6));
                    pb.line_to(p(7.0, 8.4));
                    pb.line_to(p(2.4, 8.4));
                    pb.line_to(p(2.4, 2.6));

                    pb.move_to(p(9.0, 2.6));
                    pb.line_to(p(13.6, 2.6));
                    pb.line_to(p(13.6, 6.2));
                    pb.line_to(p(9.0, 6.2));
                    pb.line_to(p(9.0, 2.6));

                    pb.move_to(p(2.4, 10.4));
                    pb.line_to(p(7.0, 10.4));
                    pb.line_to(p(7.0, 13.4));
                    pb.line_to(p(2.4, 13.4));
                    pb.line_to(p(2.4, 10.4));

                    pb.move_to(p(9.0, 8.2));
                    pb.line_to(p(13.6, 8.2));
                    pb.line_to(p(13.6, 13.4));
                    pb.line_to(p(9.0, 13.4));
                    pb.line_to(p(9.0, 8.2));
                }
                IconKind::Inbox => {
                    // Crisp tray with center dip for Waiting / Needs You inbox
                    pb.move_to(p(2.4, 8.8));
                    pb.line_to(p(4.2, 3.2));
                    pb.line_to(p(11.8, 3.2));
                    pb.line_to(p(13.6, 8.8));
                    pb.line_to(p(13.6, 12.8));
                    pb.line_to(p(2.4, 12.8));
                    pb.line_to(p(2.4, 8.8));
                    pb.line_to(p(5.8, 8.8));
                    pb.line_to(p(6.8, 10.5));
                    pb.line_to(p(9.2, 10.5));
                    pb.line_to(p(10.2, 8.8));
                    pb.line_to(p(13.6, 8.8));
                }
                IconKind::Plus => {
                    pb.move_to(p(8.0, 3.2));
                    pb.line_to(p(8.0, 12.8));
                    pb.move_to(p(3.2, 8.0));
                    pb.line_to(p(12.8, 8.0));
                }
                IconKind::Smartphone => {
                    // Crisp smartphone bezel + bottom home indicator bar
                    pb.move_to(p(4.6, 2.2));
                    pb.line_to(p(11.4, 2.2));
                    pb.line_to(p(11.4, 13.8));
                    pb.line_to(p(4.6, 13.8));
                    pb.line_to(p(4.6, 2.2));
                    pb.move_to(p(6.8, 11.8));
                    pb.line_to(p(9.2, 11.8));
                }
            }

            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(size_px))
    .h(px(size_px))
}

/// Renders a crisp GPU geometric brand totem for each CLI coding agent (used inside Living Agent Glyphs).
pub fn agent_totem(agent_id: &str, size_px: f32, color: Rgba) -> impl IntoElement {
    let kind_code: u8 = match agent_id {
        "claude" => 1,
        "codex" => 2,
        "agy" => 3,
        "gemini" => 4,
        "opencode" => 5,
        "aider" => 6,
        "shell" => 7,
        _ => 0,
    };
    canvas(
        move |_bounds, _window, _cx| {},
        move |bounds, _, window, _cx| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let s = f32::from(bounds.size.width).min(f32::from(bounds.size.height)) / 16.0;
            let p = |x: f32, y: f32| point(px(ox + x * s), px(oy + y * s));

            let mut pb = PathBuilder::stroke(px((1.7 * s).clamp(1.25, 2.2)));

            match kind_code {
                // Claude Code: 6-ray sunburst spark
                1 => {
                    pb.move_to(p(8.0, 2.4));
                    pb.line_to(p(8.0, 13.6));
                    pb.move_to(p(3.2, 5.2));
                    pb.line_to(p(12.8, 10.8));
                    pb.move_to(p(12.8, 5.2));
                    pb.line_to(p(3.2, 10.8));
                }
                // Codex: crisp hexagonal prism + center dot
                2 => {
                    pb.move_to(p(8.0, 2.3));
                    pb.line_to(p(13.0, 5.2));
                    pb.line_to(p(13.0, 10.8));
                    pb.line_to(p(8.0, 13.7));
                    pb.line_to(p(3.0, 10.8));
                    pb.line_to(p(3.0, 5.2));
                    pb.line_to(p(8.0, 2.3));
                    pb.move_to(p(6.4, 8.0));
                    pb.line_to(p(9.6, 8.0));
                }
                // Antigravity (agy): folded ascending apex chevron + horizon bar
                3 => {
                    pb.move_to(p(3.0, 12.6));
                    pb.line_to(p(8.0, 3.0));
                    pb.line_to(p(13.0, 12.6));
                    pb.move_to(p(5.2, 9.6));
                    pb.line_to(p(10.8, 9.6));
                }
                // Gemini: sharp 4-point star diamond
                4 => {
                    pb.move_to(p(8.0, 2.2));
                    pb.line_to(p(9.8, 6.2));
                    pb.line_to(p(13.8, 8.0));
                    pb.line_to(p(9.8, 9.8));
                    pb.line_to(p(8.0, 13.8));
                    pb.line_to(p(6.2, 9.8));
                    pb.line_to(p(2.2, 8.0));
                    pb.line_to(p(6.2, 6.2));
                    pb.line_to(p(8.0, 2.2));
                }
                // OpenCode: crisp `< />` angle brackets
                5 => {
                    pb.move_to(p(5.8, 4.4));
                    pb.line_to(p(2.6, 8.0));
                    pb.line_to(p(5.8, 11.6));
                    pb.move_to(p(10.2, 4.4));
                    pb.line_to(p(13.4, 8.0));
                    pb.line_to(p(10.2, 11.6));
                    pb.move_to(p(9.0, 3.6));
                    pb.line_to(p(7.0, 12.4));
                }
                // Aider: dual twin chevrons
                6 => {
                    pb.move_to(p(3.2, 5.0));
                    pb.line_to(p(7.0, 8.0));
                    pb.line_to(p(3.2, 11.0));
                    pb.move_to(p(8.6, 5.0));
                    pb.line_to(p(12.4, 8.0));
                    pb.line_to(p(8.6, 11.0));
                }
                // Shell: crisp `>_`
                7 => {
                    pb.move_to(p(3.0, 4.4));
                    pb.line_to(p(7.0, 8.0));
                    pb.line_to(p(3.0, 11.6));
                    pb.move_to(p(8.2, 11.6));
                    pb.line_to(p(13.0, 11.6));
                }
                // Custom agent: precision diamond node
                _ => {
                    pb.move_to(p(8.0, 2.6));
                    pb.line_to(p(13.4, 8.0));
                    pb.line_to(p(8.0, 13.4));
                    pb.line_to(p(2.6, 8.0));
                    pb.line_to(p(8.0, 2.6));
                }
            }

            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(size_px))
    .h(px(size_px))
}
