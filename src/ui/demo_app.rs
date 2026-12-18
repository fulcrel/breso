//! Standalone `Breso --demo` window.
//!
//! Strictly isolated from real app state: no config/task stores, no IPC/Hook servers, no proxy,
//! no IM bots, no PTY spawns, no network. It renders a deterministic synthetic fleet timeline
//! and always shows a persistent DEMO marker.

use crate::core::demo::{DemoFleet, DemoLine, DemoTone};
use crate::models::{AppSkin, SessionStatus, UiLanguage};
use crate::themes;
use crate::ui::mission_control::{
    agent_colors, format_age_short, mission_card_width, mission_grid_columns, preview_highlight,
    render_agent_pill, render_agent_sigil, render_preview_well, render_section_header,
    render_status_chip, softened_agent_color, status_label, MISSION_CARD_GAP,
};
use crate::ui::{StatusTokens, ThemeChrome};
use gpui::{
    div, point, prelude::*, px, rgba, size, App, Bounds, Context, FontWeight, IntoElement,
    KeyBinding, Menu, MenuItem, Rgba, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use std::time::Duration;

const TICK_MS: u64 = 200;

pub struct DemoApp {
    fleet: DemoFleet,
}

impl DemoApp {
    fn new(cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |weak, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(TICK_MS))
                .await;
            let updated = weak.update(cx, |this, cx| {
                this.fleet.tick(TICK_MS);
                cx.notify();
            });
            if updated.is_err() {
                break;
            }
        })
        .detach();
        Self {
            fleet: DemoFleet::new(),
        }
    }
}

fn rgb_rgba(rgb: themes::Rgb) -> Rgba {
    rgba(((rgb.r as u32) << 24) | ((rgb.g as u32) << 16) | ((rgb.b as u32) << 8) | 0xff)
}

fn tone_color(
    tone: DemoTone,
    term_theme: &themes::TerminalTheme,
    chrome: ThemeChrome,
    tokens: &crate::ui::StatusTokens,
) -> Rgba {
    match tone {
        DemoTone::Default => rgb_rgba(term_theme.fg),
        DemoTone::Accent => chrome.accent,
        DemoTone::Muted => chrome.text_muted,
        DemoTone::Warn => tokens.attention,
        DemoTone::Success => tokens.running,
    }
}

impl Render for DemoApp {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let term_theme = themes::resolve_theme(themes::THEMES[0].id, None);
        let chrome = ThemeChrome::from_skin(AppSkin::Carbon, &term_theme);
        let tokens = chrome.status_tokens();
        let cards = self.fleet.snapshot();
        let mono = if cfg!(target_os = "macos") {
            "Menlo"
        } else {
            "Consolas"
        };

        let header = div()
            .flex_shrink_0()
            .px_4()
            .when(cfg!(target_os = "macos"), |d| d.pl(px(86.0)))
            .pt_3()
            .pb_2p5()
            .border_b_1()
            .border_color(chrome.border)
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .font_family(mono)
                    .text_size(px(13.0))
                    .text_color(chrome.text_muted)
                    .child("▸"),
            )
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(chrome.text_primary)
                    .child("Breso Fleet Demo"),
            )
            .child(
                div()
                    .font_family(mono)
                    .text_size(px(9.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens.attention)
                    .child("[DEMO]"),
            );

        // Project lanes in fixed order of first appearance; tasks stay in their stable order.
        // Status changes update cards in place and never move them in the demo either.
        let mut lanes: Vec<(String, Vec<_>)> = Vec::new();
        for card in &cards {
            if let Some((_, list)) = lanes
                .iter_mut()
                .find(|(project, _)| project == &card.project)
            {
                list.push(card.clone());
            } else {
                lanes.push((card.project.clone(), vec![card.clone()]));
            }
        }

        let viewport_w: f32 = window.viewport_size().width.into();
        let inner = (viewport_w - 32.0).max(200.0);
        let cols = mission_grid_columns(inner);
        let card_w = mission_card_width(inner, cols);

        let mut scroll = div()
            .id("demo-fleet-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_4();

        for (project, lane_cards) in &lanes {
            if lane_cards.is_empty() {
                continue;
            }
            let accent = if lane_cards
                .iter()
                .any(|c| c.status == SessionStatus::Attention)
            {
                tokens.attention
            } else if lane_cards
                .iter()
                .any(|c| c.status == SessionStatus::Running)
            {
                tokens.running
            } else {
                chrome.text_muted
            };
            let mut grid = div().flex().flex_wrap().gap(px(MISSION_CARD_GAP));
            for card in lane_cards {
                grid = grid.child(render_demo_card(
                    card,
                    &term_theme,
                    chrome,
                    tokens,
                    mono,
                    card_w,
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
                        accent,
                        project.clone(),
                        lane_cards.len(),
                        String::new(),
                        mono,
                        chrome,
                    ))
                    .child(grid),
            );
        }

        div()
            .size_full()
            .bg(chrome.stage_bg)
            .flex()
            .flex_col()
            .child(header)
            .child(scroll)
    }
}

#[allow(clippy::too_many_arguments)]
fn render_demo_card(
    card: &crate::core::demo::DemoCardVm,
    term_theme: &themes::TerminalTheme,
    chrome: ThemeChrome,
    tokens: StatusTokens,
    mono: &str,
    card_w: f32,
) -> impl IntoElement {
    let lang = UiLanguage::En;
    let attention_kind = card.attention_kind;
    let status_text = status_label(lang, &card.status, attention_kind);
    let (agent_fg, _) = agent_colors(&card.agent_id, None);
    let agent_surface = softened_agent_color(agent_fg, chrome);
    let is_attention = card.status == SessionStatus::Attention;
    let well_bg = rgb_rgba(term_theme.bg);
    let max_chars = (((card_w - 64.0).max(0.0) / 6.05).floor() as usize).clamp(12, 84);
    let rows: Vec<Vec<(String, Rgba)>> = card
        .preview
        .iter()
        .map(|line: &DemoLine| {
            let mut text: String = line.text.chars().take(max_chars).collect();
            if line.text.chars().count() > max_chars {
                text.pop();
                text.push('…');
            }
            vec![(text, tone_color(line.tone, term_theme, chrome, &tokens))]
        })
        .collect();
    let empty_text = "no output".to_string();
    let (highlight_bg, marker) = preview_highlight(&card.status, agent_fg, tokens, well_bg);
    let card_border = if is_attention {
        tokens.attention.alpha(0.42)
    } else {
        chrome.border
    };
    div()
        .relative()
        .w(px(card_w))
        .rounded(px(10.0))
        .bg(chrome.surface)
        .border_1()
        .border_color(card_border)
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .absolute()
                .top(px(0.0))
                .bottom(px(0.0))
                .left(px(0.0))
                .w(px(2.0))
                .bg(agent_surface.alpha(0.8)),
        )
        .child(
            div()
                .relative()
                .p_3()
                .pl(px(14.0))
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap_2p5()
                        .child(render_agent_sigil(
                            &card.agent_id,
                            None,
                            &card.status,
                            true,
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
                                        .h(px(34.0))
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .line_height(px(17.0))
                                        .text_color(chrome.text_primary)
                                        .line_clamp(2)
                                        .child(card.title.clone()),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .h(px(13.0))
                                                .flex()
                                                .items_center()
                                                .gap_x(px(5.0))
                                                .child(render_agent_pill(
                                                    &card.agent_id,
                                                    None,
                                                    &card.agent_name,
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
                                                        .child(card.project.clone()),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .h(px(13.0))
                                                .flex()
                                                .items_center()
                                                .gap_x(px(6.0))
                                                .font_family(mono.to_string())
                                                .text_size(px(8.5))
                                                .text_color(chrome.text_muted)
                                                .child(format!("⎇ {}", card.branch)),
                                        ),
                                ),
                        ),
                )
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
                                .gap(px(6.0))
                                .child(render_status_chip(
                                    status_text,
                                    &card.status,
                                    true,
                                    mono,
                                    chrome,
                                    tokens,
                                ))
                                .child(
                                    div()
                                        .font_family(mono.to_string())
                                        .text_size(px(8.5))
                                        .text_color(chrome.text_muted)
                                        .child(format_age_short(card.status_age_ms)),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family(mono.to_string())
                                .text_size(px(8.5))
                                .text_color(chrome.text_muted)
                                .child(format!(
                                    "out {}",
                                    format_age_short(card.last_output_age_ms)
                                )),
                        ),
                )
                .child(render_preview_well(
                    rows,
                    well_bg,
                    mono,
                    empty_text,
                    highlight_bg,
                    marker,
                    chrome,
                    116.0,
                    10.0,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap_1p5()
                        .child(
                            div()
                                .px_1p5()
                                .py(px(2.5))
                                .rounded(px(5.0))
                                .font_family(mono.to_string())
                                .text_size(px(9.0))
                                .text_color(chrome.text_muted)
                                .child("Shell"),
                        )
                        .child(
                            div()
                                .px_2p5()
                                .py(px(3.0))
                                .rounded(px(5.0))
                                .bg(chrome.accent)
                                .font_family(mono.to_string())
                                .text_size(px(9.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(chrome.accent_fg)
                                .child("Open →"),
                        ),
                ),
        )
}

pub fn run_demo_app() {
    let app = gpui_platform::application();
    app.run(|cx: &mut App| {
        cx.activate(true);
        #[cfg(target_os = "macos")]
        cx.bind_keys([KeyBinding::new("cmd-q", crate::Quit, None)]);
        #[cfg(not(target_os = "macos"))]
        cx.bind_keys([KeyBinding::new("ctrl-shift-q", crate::Quit, None)]);
        cx.set_menus(vec![Menu {
            name: "Breso".into(),
            items: vec![MenuItem::action("Quit Demo", crate::Quit)],
            disabled: false,
        }]);
        cx.on_action(|_: &crate::Quit, cx: &mut App| {
            cx.quit();
        });
        let bounds = Bounds::centered(None, size(px(1240.0), px(800.0)), cx);
        let titlebar = TitlebarOptions {
            title: Some("Breso — Fleet Demo".into()),
            appears_transparent: true,
            traffic_light_position: if cfg!(target_os = "macos") {
                Some(point(px(12.0), px(14.0)))
            } else {
                None
            },
        };
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(760.0), px(500.0))),
                titlebar: Some(titlebar),
                focus: true,
                show: true,
                ..Default::default()
            },
            move |window, cx| {
                window.on_window_should_close(cx, move |_window, cx| {
                    cx.quit();
                    true
                });
                cx.new(DemoApp::new)
            },
        )
        .detach();
    });
}
