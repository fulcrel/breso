use gpui::{canvas, point, prelude::*, px, svg, AnyElement, IntoElement, PathBuilder, Rgba};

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
    Users,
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
                IconKind::Users => {
                    // Lead circle + two teammate arcs
                    let head = |cx: f32, cy: f32, r: f32, pb: &mut PathBuilder| {
                        let steps = 12;
                        for i in 0..=steps {
                            let ang = i as f32 / steps as f32 * std::f32::consts::TAU;
                            let pt = p(cx + r * ang.cos(), cy + r * ang.sin());
                            if i == 0 {
                                pb.move_to(pt);
                            } else {
                                pb.line_to(pt);
                            }
                        }
                    };
                    head(8.0, 5.2, 1.9, &mut pb);
                    pb.move_to(p(4.2, 13.2));
                    pb.line_to(p(4.2, 11.4));
                    pb.line_to(p(5.2, 9.8));
                    pb.line_to(p(7.4, 9.0));
                    pb.line_to(p(8.6, 9.0));
                    pb.line_to(p(10.8, 9.8));
                    pb.line_to(p(11.8, 11.4));
                    pb.line_to(p(11.8, 13.2));
                    head(3.0, 6.0, 1.2, &mut pb);
                    pb.move_to(p(1.8, 12.4));
                    pb.line_to(p(1.8, 10.6));
                    pb.line_to(p(3.2, 9.4));
                    head(13.0, 6.0, 1.2, &mut pb);
                    pb.move_to(p(14.2, 12.4));
                    pb.line_to(p(14.2, 10.6));
                    pb.line_to(p(12.8, 9.4));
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
        "shell" => 7,
        "team-workflow" => 8,
        "team-swarm" => 9,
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
                // Shell: crisp `>_`
                7 => {
                    pb.move_to(p(3.0, 4.4));
                    pb.line_to(p(7.0, 8.0));
                    pb.line_to(p(3.0, 11.6));
                    pb.move_to(p(8.2, 11.6));
                    pb.line_to(p(13.0, 11.6));
                }
                // Team Workflow: staged pipeline blocks + directional connector
                8 => {
                    pb.move_to(p(2.6, 2.4));
                    pb.line_to(p(7.8, 2.4));
                    pb.line_to(p(7.8, 5.6));
                    pb.line_to(p(2.6, 5.6));
                    pb.line_to(p(2.6, 2.4));
                    pb.move_to(p(7.8, 4.0));
                    pb.line_to(p(10.7, 4.0));
                    pb.line_to(p(10.7, 9.4));
                    pb.move_to(p(9.2, 7.8));
                    pb.line_to(p(10.7, 9.4));
                    pb.line_to(p(12.2, 7.8));
                    pb.move_to(p(7.8, 9.4));
                    pb.line_to(p(13.4, 9.4));
                    pb.line_to(p(13.4, 12.6));
                    pb.line_to(p(7.8, 12.6));
                    pb.line_to(p(7.8, 9.4));
                }
                // Team Swarm: hub-and-spoke coordinator with orbiting workers
                9 => {
                    pb.move_to(p(8.0, 5.8));
                    pb.line_to(p(10.2, 8.0));
                    pb.line_to(p(8.0, 10.2));
                    pb.line_to(p(5.8, 8.0));
                    pb.line_to(p(8.0, 5.8));
                    pb.move_to(p(8.0, 1.6));
                    pb.line_to(p(9.0, 2.6));
                    pb.line_to(p(8.0, 3.6));
                    pb.line_to(p(7.0, 2.6));
                    pb.line_to(p(8.0, 1.6));
                    pb.move_to(p(8.0, 12.4));
                    pb.line_to(p(9.0, 13.4));
                    pb.line_to(p(8.0, 14.4));
                    pb.line_to(p(7.0, 13.4));
                    pb.line_to(p(8.0, 12.4));
                    pb.move_to(p(1.6, 8.0));
                    pb.line_to(p(2.6, 7.0));
                    pb.line_to(p(3.6, 8.0));
                    pb.line_to(p(2.6, 9.0));
                    pb.line_to(p(1.6, 8.0));
                    pb.move_to(p(12.4, 8.0));
                    pb.line_to(p(13.4, 7.0));
                    pb.line_to(p(14.4, 8.0));
                    pb.line_to(p(13.4, 9.0));
                    pb.line_to(p(12.4, 8.0));
                    pb.move_to(p(8.0, 3.6));
                    pb.line_to(p(8.0, 5.8));
                    pb.move_to(p(8.0, 10.2));
                    pb.line_to(p(8.0, 12.4));
                    pb.move_to(p(3.6, 8.0));
                    pb.line_to(p(5.8, 8.0));
                    pb.move_to(p(10.2, 8.0));
                    pb.line_to(p(12.4, 8.0));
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
/// Official monochrome mark from lobehub/lobe-icons (MIT); see THIRD_PARTY_NOTICES.md.
const LOGO_CLAUDE_CODE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor" fill-rule="evenodd"><path d="M20.998 10.949H24v3.102h-3v3.028h-1.487V20H18v-2.921h-1.487V20H15v-2.921H9V20H7.488v-2.921H6V20H4.487v-2.921H3V14.05H0V10.95h3V5h17.998v5.949zM6 10.949h1.488V8.102H6v2.847zm10.51 0H18V8.102h-1.49v2.847z"/></svg>"#;
/// Official monochrome mark from lobehub/lobe-icons (MIT); see THIRD_PARTY_NOTICES.md.
const LOGO_CODEX_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor" fill-rule="evenodd"><path d="M8.086.457a6.105 6.105 0 013.046-.415c1.333.153 2.521.72 3.564 1.7a.117.117 0 00.107.029c1.408-.346 2.762-.224 4.061.366l.063.03.154.076c1.357.703 2.33 1.77 2.918 3.198.278.679.418 1.388.421 2.126a5.655 5.655 0 01-.18 1.631.167.167 0 00.04.155 5.982 5.982 0 011.578 2.891c.385 1.901-.01 3.615-1.183 5.14l-.182.22a6.063 6.063 0 01-2.934 1.851.162.162 0 00-.108.102c-.255.736-.511 1.364-.987 1.992-1.199 1.582-2.962 2.462-4.948 2.451-1.583-.008-2.986-.587-4.21-1.736a.145.145 0 00-.14-.032c-.518.167-1.04.191-1.604.185a5.924 5.924 0 01-2.595-.622 6.058 6.058 0 01-2.146-1.781c-.203-.269-.404-.522-.551-.821a7.74 7.74 0 01-.495-1.283 6.11 6.11 0 01-.017-3.064.166.166 0 00.008-.074.115.115 0 00-.037-.064 5.958 5.958 0 01-1.38-2.202 5.196 5.196 0 01-.333-1.589 6.915 6.915 0 01.188-2.132c.45-1.484 1.309-2.648 2.577-3.493.282-.188.55-.334.802-.438.286-.12.573-.22.861-.304a.129.129 0 00.087-.087A6.016 6.016 0 015.635 2.31C6.315 1.464 7.132.846 8.086.457zm-.804 7.85a.848.848 0 00-1.473.842l1.694 2.965-1.688 2.848a.849.849 0 001.46.864l1.94-3.272a.849.849 0 00.007-.854l-1.94-3.393zm5.446 6.24a.849.849 0 000 1.695h4.848a.849.849 0 000-1.696h-4.848z"/></svg>"#;
/// Official monochrome mark from lobehub/lobe-icons (MIT); see THIRD_PARTY_NOTICES.md.
const LOGO_ANTIGRAVITY_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor" fill-rule="evenodd"><path d="M21.751 22.607c1.34 1.005 3.35.335 1.508-1.508C17.73 15.74 18.904 1 12.037 1 5.17 1 6.342 15.74.815 21.1c-2.01 2.009.167 2.511 1.507 1.506 5.192-3.517 4.857-9.714 9.715-9.714 4.857 0 4.522 6.197 9.714 9.715z"/></svg>"#;
/// Official monochrome mark from lobehub/lobe-icons (MIT); see THIRD_PARTY_NOTICES.md.
const LOGO_GEMINI_CLI_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor" fill-rule="evenodd"><path d="M16.793 10.358v3.867L7.236 18.82v-2.8l7.751-3.728-7.75-3.728V5.763l9.556 4.595z"/><path d="M19.608 0A4.392 4.392 0 0124 4.392v15.216A4.392 4.392 0 0119.608 24H4.392A4.392 4.392 0 010 19.608V4.392A4.392 4.392 0 014.392 0h15.216zM4.26 1.444A2.816 2.816 0 001.444 4.26v15.48a2.816 2.816 0 002.816 2.816h15.48a2.816 2.816 0 002.816-2.816V4.26a2.816 2.816 0 00-2.816-2.816H4.26z"/></svg>"#;
/// Official monochrome mark from lobehub/lobe-icons (MIT); see THIRD_PARTY_NOTICES.md.
const LOGO_OPENCODE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor" fill-rule="evenodd"><path d="M16 6H8v12h8V6zm4 16H4V2h16v20z"/></svg>"#;
/// Official monochrome Pi mark (pi.dev / earendil-works/pi, MIT); see THIRD_PARTY_NOTICES.md.
const LOGO_PI_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 800" fill="currentColor"><path d="M165.29 165.29H517.36V400H400V282.65H165.29Z"/><path d="M165.29 282.65H282.65V400H400V517.36H282.65V634.72H165.29Z"/><path d="M517.36 400H634.72V634.72H517.36Z"/></svg>"#;
/// Official monochrome mark from lobehub/lobe-icons (MIT); see THIRD_PARTY_NOTICES.md.
const LOGO_QWEN_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor" fill-rule="evenodd"><path d="M19.713 2.825h-5.907c0-.251-.066-.503-.196-.728L12.819.728A1.46 1.46 0 0 0 11.559 0h-1.58c-.52 0-1 .275-1.26.728l-2.42 4.19a1.45 1.45 0 0 0 0 1.453l.791 1.37c.26.448.74.727 1.26.727h11.36c.52 0 1-.275 1.26-.728l.79-1.37a1.45 1.45 0 0 0 0-1.451l-.79-1.37a1.46 1.46 0 0 0-1.26-.728zM.195 9.905l2.951 5.115a1.46 1.46 0 0 0-.531.531l-.791 1.37a1.45 1.45 0 0 0 0 1.452l.79 1.37c.26.448.74.727 1.26.727h4.84c.52 0 1-.275 1.26-.728l.79-1.37a1.45 1.45 0 0 0 0-1.451L5.086 7.083a1.46 1.46 0 0 0-1.26-.728h-1.58c-.52 0-1 .276-1.26.728l-.79 1.37a1.45 1.45 0 0 0 0 1.452m15.888 13.367 2.951-5.115c.217.125.469.196.728.196h1.582c.52 0 1-.275 1.26-.728l.79-1.37a1.45 1.45 0 0 0 0-1.451l-2.42-4.191a1.46 1.46 0 0 0-1.259-.728h-1.582c-.52 0-1 .276-1.259.728l-5.678 9.838a1.45 1.45 0 0 0 0 1.452l.79 1.37c.26.448.74.727 1.26.727h1.582c.52 0 1-.275 1.26-.728z"/></svg>"#;
/// Official monochrome mark from lobehub/lobe-icons (MIT); see THIRD_PARTY_NOTICES.md.
const LOGO_CURSOR_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor" fill-rule="evenodd"><path d="M22.106 5.68L12.5.135a.998.998 0 00-.998 0L1.893 5.68a.84.84 0 00-.419.726v11.186c0 .3.16.577.42.727l9.607 5.547a.999.999 0 00.998 0l9.608-5.547a.84.84 0 00.42-.727V6.407a.84.84 0 00-.42-.726zm-.603 1.176L12.228 22.92c-.063.108-.228.064-.228-.061V12.34a.59.59 0 00-.295-.51l-9.11-5.26c-.107-.062-.063-.228.062-.228h18.55c.264 0 .428.286.296.514z"/></svg>"#;
/// Official monochrome mark from lobehub/lobe-icons (MIT); see THIRD_PARTY_NOTICES.md.
const LOGO_CLINE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor" fill-rule="evenodd"><path d="M17.035 3.991c2.75 0 4.98 2.24 4.98 5.003v1.667l1.45 2.896a1.01 1.01 0 01-.002.909l-1.448 2.864v1.668c0 2.762-2.23 5.002-4.98 5.002H7.074c-2.751 0-4.98-2.24-4.98-5.002V17.33l-1.48-2.855a1.01 1.01 0 01-.003-.927l1.482-2.887V8.994c0-2.763 2.23-5.003 4.98-5.003h9.962zM8.265 9.6a2.274 2.274 0 00-2.274 2.274v4.042a2.274 2.274 0 004.547 0v-4.042A2.274 2.274 0 008.265 9.6zm7.326 0a2.274 2.274 0 00-2.274 2.274v4.042a2.274 2.274 0 104.548 0v-4.042A2.274 2.274 0 0015.59 9.6z"/><path d="M12.054 5.558a2.779 2.779 0 100-5.558 2.779 2.779 0 000 5.558z"/></svg>"#;
/// Official monochrome mark from lobehub/lobe-icons (MIT); see THIRD_PARTY_NOTICES.md.
const LOGO_KILO_CODE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor" fill-rule="evenodd"><path d="M0 0v24h24V0H0zm22.222 22.222H1.778V1.778h20.444v20.444zm-7.555-4.964h2.222v1.778h-2.794L12.89 17.83v-2.794h1.778v2.222zm4 0h-1.778v-2.222h-2.222v-1.778h2.793l1.207 1.207v2.793zm-7.556-2.591H9.333v-1.778h1.778v1.778zm-5.778-1.778h1.778v4h4v1.778H6.54L5.333 17.46V12.89zm13.334-3.556v1.778h-5.778V9.333h1.987V7.111h-1.987V5.333h2.558l1.206 1.207v2.793h2.014zm-11.556-2h2.222l1.778 1.778v2H9.333v-2H7.111v2H5.333V5.333h1.778v2zm4 0H9.333v-2h1.778v2z"/></svg>"#;
/// Official monochrome mark from lobehub/lobe-icons (MIT); see THIRD_PARTY_NOTICES.md.
const LOGO_GITHUB_COPILOT_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor" fill-rule="evenodd"><path d="M19.245 5.364c1.322 1.36 1.877 3.216 2.11 5.817.622 0 1.2.135 1.592.654l.73.964c.21.278.323.61.323.955v2.62c0 .339-.173.669-.453.868C20.239 19.602 16.157 21.5 12 21.5c-4.6 0-9.205-2.583-11.547-4.258-.28-.2-.452-.53-.453-.868v-2.62c0-.345.113-.679.321-.956l.73-.963c.392-.517.974-.654 1.593-.654l.029-.297c.25-2.446.81-4.213 2.082-5.52 2.461-2.54 5.71-2.851 7.146-2.864h.198c1.436.013 4.685.323 7.146 2.864zm-7.244 4.328c-.284 0-.613.016-.962.05-.123.447-.305.85-.57 1.108-1.05 1.023-2.316 1.18-2.994 1.18-.638 0-1.306-.13-1.851-.464-.516.165-1.012.403-1.044.996a65.882 65.882 0 00-.063 2.884l-.002.48c-.002.563-.005 1.126-.013 1.69.002.326.204.63.51.765 2.482 1.102 4.83 1.657 6.99 1.657 2.156 0 4.504-.555 6.985-1.657a.854.854 0 00.51-.766c.03-1.682.006-3.372-.076-5.053-.031-.596-.528-.83-1.046-.996-.546.333-1.212.464-1.85.464-.677 0-1.942-.157-2.993-1.18-.266-.258-.447-.661-.57-1.108-.32-.032-.64-.049-.96-.05zm-2.525 4.013c.539 0 .976.426.976.95v1.753c0 .525-.437.95-.976.95a.964.964 0 01-.976-.95v-1.752c0-.525.437-.951.976-.951zm5 0c.539 0 .976.426.976.95v1.753c0 .525-.437.95-.976.95a.964.964 0 01-.976-.95v-1.752c0-.525.437-.951.976-.951zM7.635 5.087c-1.05.102-1.935.438-2.385.906-.975 1.037-.765 3.668-.21 4.224.405.394 1.17.657 1.995.657h.09c.649-.013 1.785-.176 2.73-1.11.435-.41.705-1.433.675-2.47-.03-.834-.27-1.52-.63-1.813-.39-.336-1.275-.482-2.265-.394zm6.465.394c-.36.292-.6.98-.63 1.813-.03 1.037.24 2.06.675 2.47.968.957 2.136 1.104 2.776 1.11h.044c.825 0 1.59-.263 1.995-.657.555-.556.765-3.187-.21-4.224-.45-.468-1.335-.804-2.385-.906-.99-.088-1.875.058-2.265.394zM12 7.615c-.24 0-.525.015-.84.044.03.16.045.336.06.526l-.001.159a2.94 2.94 0 01-.014.25c.225-.022.425-.027.612-.028h.366c.187 0 .387.006.612.028-.015-.146-.015-.277-.015-.409.015-.19.03-.365.06-.526a9.29 9.29 0 00-.84-.044z"/></svg>"#;
/// Official monochrome mark from lobehub/lobe-icons (MIT); see THIRD_PARTY_NOTICES.md.
const LOGO_AMP_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor" fill-rule="evenodd"><path d="M15.087 23.18L12.03 24l-2.097-7.823-5.738 5.738-2.251-2.251 5.718-5.719-7.769-2.082.82-3.057 11.294 3.08 3.08 11.295z"/><path d="M19.505 18.762l-3.057.82-2.564-9.573-9.572-2.564.819-3.057 11.295 3.079 3.08 11.295z"/><path d="M23.893 14.374l-3.057.82-2.565-9.572L8.7 3.057 9.52 0l11.295 3.08 3.079 11.294z"/></svg>"#;

/// Renders an agent's official monochrome brand mark (tinted by the caller), sourced from
/// `lobehub/lobe-icons` (MIT). Agents without a bundled official mark fall back to the geometric
/// `agent_totem` glyph so custom and unsupported agents still get a crisp, distinct sigil.
pub fn agent_logo(agent_id: &str, size_px: f32, color: Rgba) -> AnyElement {
    let svg_bytes: Option<&str> = match agent_id {
        "claude" => Some(LOGO_CLAUDE_CODE_SVG),
        "codex" => Some(LOGO_CODEX_SVG),
        "agy" => Some(LOGO_ANTIGRAVITY_SVG),
        "gemini" => Some(LOGO_GEMINI_CLI_SVG),
        "opencode" => Some(LOGO_OPENCODE_SVG),
        "pi" => Some(LOGO_PI_SVG),
        "qwen" => Some(LOGO_QWEN_SVG),
        "cursor" => Some(LOGO_CURSOR_SVG),
        "cline" => Some(LOGO_CLINE_SVG),
        "kilo" => Some(LOGO_KILO_CODE_SVG),
        "copilot" => Some(LOGO_GITHUB_COPILOT_SVG),
        "amp" => Some(LOGO_AMP_SVG),
        _ => None,
    };
    match svg_bytes {
        Some(data) => svg()
            .data(data.as_bytes())
            .size(px(size_px))
            .text_color(color)
            .into_any_element(),
        None => agent_totem(agent_id, size_px, color).into_any_element(),
    }
}
