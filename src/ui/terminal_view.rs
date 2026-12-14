use crate::artifacts::{clean_url_edges, is_safe_http_url, open_url_in_browser};
use crate::models::UiLanguage;
use crate::platform;
use crate::session_manager::LiveTerminalSession;
use crate::themes::{self, TerminalTheme};
use crate::ui::icons::{icon, IconKind};
use crate::ui::palette;
use crate::ui::text_input::TextInput;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as TermPoint, Side};
use alacritty_terminal::selection::SelectionType;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};
use gpui::{
    deferred, div, fill, point, prelude::*, px, rgba, size, App, Bounds, ClipboardItem, Context,
    CursorStyle, ElementId, ElementInputHandler, Entity, EntityInputHandler, FocusHandle,
    Focusable, Font, FontFallbacks, FontFeatures, FontStyle, FontWeight, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, Rgba,
    ScrollDelta, ScrollEvent, SharedString, StrikethroughStyle, Style, Task, TextRun,
    UTF16Selection, Window,
};
use std::ops::Range;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PADDING_X: f32 = 14.0;
const PADDING_Y: f32 = 10.0;

type ResumeCallback = Arc<dyn Fn(String, &mut Window, &mut App) + 'static>;
type FontSizeCallback = Arc<dyn Fn(f32, &mut App) + 'static>;

#[derive(Clone, Debug)]
struct SearchMatch {
    line: i32,
    start_col: usize,
    end_col: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct HoveredUrl {
    url: String,
    /// `(line_i32, start_col, end_col_inclusive)` spans for visual underline across wrapped lines
    spans: Vec<(i32, usize, usize)>,
}

#[derive(Default, Clone)]
struct CanvasMetrics {
    bounds: Bounds<Pixels>,
    cell_width: f32,
    cell_height: f32,
    cols: usize,
    rows: usize,
    cursor_col: usize,
    cursor_row: usize,
}

#[derive(Clone, Debug)]
struct TerminalContextMenu {
    x: f32,
    y: f32,
    url: Option<String>,
}

pub struct TerminalView {
    session: Option<Arc<LiveTerminalSession>>,
    focus_handle: FocusHandle,
    language: UiLanguage,
    theme: TerminalTheme,
    font_family: String,
    font_size: f32,
    default_font_size: f32,
    line_spacing: f32,
    metrics: Arc<Mutex<CanvasMetrics>>,
    ime_preedit: String,
    selecting: bool,
    last_click_time: Option<Instant>,
    last_click_cell: Option<(usize, usize)>,
    click_streak: u8,
    scroll_accum_px: f32,
    last_rendered_gen: u64,
    last_hover_cell: Option<(usize, usize)>,
    hovered_url: Option<HoveredUrl>,
    cmd_held: bool,
    mouse_reported_down: bool,
    _dirty_watcher: Option<Task<()>>,
    context_menu: Option<TerminalContextMenu>,
    search_open: bool,
    search_input: Entity<TextInput>,
    search_matches: Vec<SearchMatch>,
    search_active_idx: usize,
    on_resume: Option<ResumeCallback>,
    on_font_size_change: Option<FontSizeCallback>,
}

#[derive(Clone, Debug)]
pub struct TerminalAppearance {
    pub language: UiLanguage,
    pub theme: TerminalTheme,
    pub font_family: String,
    pub font_size: f32,
    pub default_font_size: f32,
    pub line_spacing: f32,
}

impl TerminalView {
    pub fn new(
        appearance: TerminalAppearance,
        on_resume: impl Fn(String, &mut Window, &mut App) + 'static,
        on_font_size_change: impl Fn(f32, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let weak_self = cx.weak_entity();
        let weak_submit = cx.weak_entity();
        let weak_esc = cx.weak_entity();

        let search_placeholder = appearance
            .language
            .t("Find in terminal...", "在终端中查找…");
        let search_input = cx.new(|cx| {
            TextInput::new(search_placeholder, cx)
                .with_font_size(12.0)
                .on_change(move |query, _w, cx| {
                    let q = query.to_string();
                    let _ = weak_self.update(cx, |this, cx| {
                        this.run_search(&q, cx);
                    });
                })
                .on_submit(move |_q, _w, cx| {
                    let _ = weak_submit.update(cx, |this, cx| {
                        this.next_search_match(true, cx);
                    });
                })
                .on_escape(move |window, cx| {
                    let _ = weak_esc.update(cx, |this, cx| {
                        this.close_search(window, cx);
                    });
                })
        });

        let focus_handle = cx.focus_handle();

        Self {
            session: None,
            focus_handle,
            language: appearance.language,
            theme: appearance.theme,
            font_family: appearance.font_family,
            font_size: appearance.font_size.clamp(9.0, 26.0),
            default_font_size: appearance.default_font_size.clamp(9.0, 26.0),
            line_spacing: appearance.line_spacing.clamp(0.9, 1.8),
            metrics: Arc::new(Mutex::new(CanvasMetrics {
                cell_width: 8.1,
                cell_height: 19.0,
                cols: 100,
                rows: 32,
                ..Default::default()
            })),
            ime_preedit: String::new(),
            selecting: false,
            last_click_time: None,
            last_click_cell: None,
            click_streak: 0,
            scroll_accum_px: 0.0,
            last_rendered_gen: 0,
            last_hover_cell: None,
            hovered_url: None,
            cmd_held: false,
            mouse_reported_down: false,
            _dirty_watcher: None,
            context_menu: None,
            search_open: false,
            search_input,
            search_matches: Vec::new(),
            search_active_idx: 0,
            on_resume: Some(Arc::new(on_resume)),
            on_font_size_change: Some(Arc::new(on_font_size_change)),
        }
    }

    pub fn set_session(
        &mut self,
        session: Option<Arc<LiveTerminalSession>>,
        cx: &mut Context<Self>,
    ) {
        self.session = session.clone();
        self.last_rendered_gen = 0;
        self.last_hover_cell = None;
        self.scroll_accum_px = 0.0;
        self.ime_preedit.clear();
        self.hovered_url = None;
        self.mouse_reported_down = false;
        self.context_menu = None;

        // Event-driven dirty notifier: sleeps at 0 Hz when idle, coalesces active PTY output at 120Hz (8ms)
        self._dirty_watcher = session.map(|sess| {
            let notify = Arc::clone(&sess.dirty_notify);
            let dirty_gen = Arc::clone(&sess.dirty_gen);
            cx.spawn(async move |weak, cx| loop {
                notify.notified().await;
                // Coalesce burst writes within a single 120Hz frame
                cx.background_executor()
                    .timer(Duration::from_millis(8))
                    .await;
                let keep_going = weak.update(cx, |this, cx| {
                    let gen = dirty_gen.load(Ordering::Acquire);
                    if gen != this.last_rendered_gen {
                        this.last_rendered_gen = gen;
                        cx.notify();
                    }
                });
                if keep_going.is_err() {
                    break;
                }
            })
        });

        if self.search_open {
            let q = self.search_input.read(cx).text().to_string();
            self.run_search(&q, cx);
        }
        cx.notify();
    }

    pub fn set_language(&mut self, language: UiLanguage, cx: &mut Context<Self>) {
        if self.language != language {
            self.language = language;
            let ph = language.t("Find in terminal...", "在终端中查找…");
            self.search_input
                .update(cx, |i, cx| i.set_placeholder(ph, cx));
            cx.notify();
        }
    }

    pub fn set_theme(&mut self, theme: TerminalTheme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub fn set_font_family(&mut self, family: String, cx: &mut Context<Self>) {
        if self.font_family != family {
            self.font_family = family;
            cx.notify();
        }
    }

    pub fn set_line_spacing(&mut self, spacing: f32, cx: &mut Context<Self>) {
        let clamped = spacing.clamp(0.9, 1.8);
        if (self.line_spacing - clamped).abs() > 0.01 {
            self.line_spacing = clamped;
            cx.notify();
        }
    }

    /// Parent-driven font size update (never invokes `on_font_size_change` to prevent re-entrant entity borrows).
    pub fn set_font_size_silent(&mut self, size: f32, cx: &mut Context<Self>) {
        let clamped = size.clamp(9.0, 26.0);
        if (self.font_size - clamped).abs() > 0.05 {
            self.font_size = clamped;
            cx.notify();
        }
    }

    /// Keyboard-driven zoom (`⌘+`/`⌘-`/`⌘0`), deferring parent persistence safely out of the current borrow frame.
    fn zoom_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let clamped = size.clamp(9.0, 26.0);
        if (self.font_size - clamped).abs() > 0.05 {
            self.font_size = clamped;
            if let Some(cb) = self.on_font_size_change.clone() {
                cx.defer(move |cx| {
                    cb(clamped, cx);
                });
            }
            cx.notify();
        }
    }

    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = true;
        let fh = self.search_input.read(cx).focus_handle(cx);
        fh.focus(window, cx);
        let q = self.search_input.read(cx).text().to_string();
        if !q.is_empty() {
            self.run_search(&q, cx);
        }
        cx.notify();
    }

    pub fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = false;
        self.search_matches.clear();
        self.search_active_idx = 0;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub fn grid_dims(&self) -> (usize, usize) {
        let m = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
        (m.cols.max(40), m.rows.max(12))
    }

    fn run_search(&mut self, query: &str, cx: &mut Context<Self>) {
        self.search_matches.clear();
        self.search_active_idx = 0;
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            cx.notify();
            return;
        }
        let Some(ref sess) = self.session else {
            cx.notify();
            return;
        };
        let term = sess.term.lock();
        let grid = term.grid();
        let history = grid.total_lines().saturating_sub(grid.screen_lines()) as i32;
        let screen_lines = grid.screen_lines() as i32;
        let cols = grid.columns();

        for line_i in (-history)..screen_lines {
            let row = &grid[Line(line_i)];
            let mut row_chars: Vec<(usize, char)> = Vec::with_capacity(cols);
            let mut row_text = String::with_capacity(cols);
            for col in 0..cols {
                let cell = &row[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                row_chars.push((col, cell.c));
                row_text.push(cell.c);
            }
            let lower = row_text.to_lowercase();
            let mut search_from = 0usize;
            while let Some(rel) = lower[search_from..].find(&q) {
                let byte_start = search_from + rel;
                let char_start = lower[..byte_start].chars().count();
                let char_len = q.chars().count();
                if let Some(&(start_col, _)) = row_chars.get(char_start) {
                    let end_col = row_chars
                        .get(char_start + char_len.saturating_sub(1))
                        .map(|(c, _)| *c)
                        .unwrap_or(start_col);
                    self.search_matches.push(SearchMatch {
                        line: line_i,
                        start_col,
                        end_col,
                    });
                }
                search_from = byte_start + q.len().max(1);
                if self.search_matches.len() >= 1000 {
                    break;
                }
            }
            if self.search_matches.len() >= 1000 {
                break;
            }
        }
        drop(term);

        if !self.search_matches.is_empty() {
            self.search_active_idx = self.search_matches.len() - 1;
            self.scroll_to_active_match();
        }
        cx.notify();
    }

    fn next_search_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.search_matches.is_empty() {
            return;
        }
        if forward {
            self.search_active_idx = (self.search_active_idx + 1) % self.search_matches.len();
        } else if self.search_active_idx == 0 {
            self.search_active_idx = self.search_matches.len() - 1;
        } else {
            self.search_active_idx -= 1;
        }
        self.scroll_to_active_match();
        cx.notify();
    }

    fn scroll_to_active_match(&self) {
        let Some(m) = self.search_matches.get(self.search_active_idx) else {
            return;
        };
        let Some(ref sess) = self.session else {
            return;
        };
        let mut term = sess.term.lock();
        let screen_lines = term.grid().screen_lines() as i32;
        let current_offset = term.grid().display_offset() as i32;
        let target_offset = if m.line < -current_offset {
            (-m.line + screen_lines / 3).max(0)
        } else if m.line >= screen_lines - current_offset {
            (screen_lines / 2 - m.line).max(0)
        } else {
            return;
        };
        let delta = target_offset - current_offset;
        if delta != 0 {
            term.scroll_display(Scroll::Delta(delta));
            sess.dirty_gen.fetch_add(1, Ordering::Release);
        }
    }

    fn pixel_to_cell(&self, position: Point<Pixels>) -> Option<(usize, usize, Side)> {
        let m = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
        if m.cols == 0 || m.rows == 0 || m.cell_width <= 0.0 || m.cell_height <= 0.0 {
            return None;
        }
        let rel_x = (f32::from(position.x - m.bounds.origin.x) - PADDING_X).max(0.0);
        let rel_y = (f32::from(position.y - m.bounds.origin.y) - PADDING_Y).max(0.0);
        let col = ((rel_x / m.cell_width).floor() as usize).min(m.cols.saturating_sub(1));
        let row = ((rel_y / m.cell_height).floor() as usize).min(m.rows.saturating_sub(1));
        let frac_x = (rel_x / m.cell_width) - (col as f32);
        let side = if frac_x < 0.5 {
            Side::Left
        } else {
            Side::Right
        };
        Some((col, row, side))
    }

    /// Detects OSC 8 hyperlinks OR plain-text HTTP/HTTPS URLs including soft-wrapped multi-line URLs.
    fn hovered_url_at_cell(&self, col: usize, row: usize) -> Option<HoveredUrl> {
        let sess = self.session.as_ref()?;
        let term = sess.term.lock();
        let grid = term.grid();
        let screen_lines = grid.screen_lines();
        let cols = grid.columns();
        if row >= screen_lines || col >= cols {
            return None;
        }
        let display_offset = grid.display_offset() as i32;
        let history = grid.total_lines().saturating_sub(screen_lines) as i32;
        let line_i = row as i32 - display_offset;

        // 1) Check native OSC 8 cell hyperlink first
        let grid_row = &grid[Line(line_i)];
        if let Some(hl) = grid_row[Column(col)].hyperlink() {
            let uri = clean_url_edges(hl.uri());
            if is_safe_http_url(&uri) {
                let mut start_col = col;
                while start_col > 0
                    && grid_row[Column(start_col - 1)]
                        .hyperlink()
                        .is_some_and(|h| h.uri() == hl.uri())
                {
                    start_col -= 1;
                }
                let mut end_col = col;
                while end_col + 1 < cols
                    && grid_row[Column(end_col + 1)]
                        .hyperlink()
                        .is_some_and(|h| h.uri() == hl.uri())
                {
                    end_col += 1;
                }
                return Some(HoveredUrl {
                    url: uri,
                    spans: vec![(line_i, start_col, end_col)],
                });
            }
        }

        // 2) Stitch logical line across soft wraps (`Flags::WRAPLINE` on last column)
        let mut first_line = line_i;
        while first_line > -history {
            let prev_row = &grid[Line(first_line - 1)];
            if prev_row[Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
                first_line -= 1;
            } else {
                break;
            }
        }
        let mut last_line = line_i;
        while last_line + 1 < screen_lines as i32 {
            let cur_row = &grid[Line(last_line)];
            if cur_row[Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
                last_line += 1;
            } else {
                break;
            }
        }

        let mut logical_chars: Vec<(i32, usize, char)> = Vec::new();
        let mut target_idx: Option<usize> = None;
        for li in first_line..=last_line {
            let r = &grid[Line(li)];
            for c in 0..cols {
                let cell = &r[Column(c)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                if li == line_i && c == col {
                    target_idx = Some(logical_chars.len());
                }
                logical_chars.push((li, c, cell.c));
            }
        }

        let idx = target_idx?;
        let chars_only: Vec<char> = logical_chars.iter().map(|(_, _, ch)| *ch).collect();
        let (url, start_idx, end_idx) = extract_url_span_at_index(&chars_only, idx)?;

        // Group matched indices back into per-line (line_i, start_col, end_col) spans
        let mut spans: Vec<(i32, usize, usize)> = Vec::new();
        for &(li, c, _) in &logical_chars[start_idx..=end_idx] {
            if let Some(last) = spans.last_mut() {
                if last.0 == li {
                    last.2 = c;
                    continue;
                }
            }
            spans.push((li, c, c));
        }

        Some(HoveredUrl { url, spans })
    }

    fn trigger_resume_if_stopped(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(ref sess) = self.session else {
            return false;
        };
        if sess.is_live() {
            return false;
        }
        let sid = sess.info_snapshot().id;
        // Defer out of the active `&mut TerminalView` borrow frame so the parent workspace
        // can safely read/update `TerminalView` without triggering a GPUI re-entrant borrow panic.
        if let Some(cb) = self.on_resume.clone() {
            window.defer(cx, move |window, cx| {
                cb(sid, window, cx);
            });
        }
        true
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ime_preedit.is_empty() {
            return;
        }
        let Some(sess) = self.session.clone() else {
            return;
        };

        let ks = &event.keystroke;
        let mods = ks.modifiers;
        let key = ks.key.as_str();

        // Terminal UI shortcuts:
        // - macOS: Cmd+C/V/K/+/-/0/Left/Right/Backspace
        // - Windows/Linux: Ctrl+Shift+C/V/K (never hijacking naked Ctrl+C SIGINT!) and Ctrl++/-/0
        let is_term_shortcut = if cfg!(target_os = "macos") {
            mods.platform && !mods.control && !mods.alt
        } else {
            (mods.control && mods.shift && !mods.platform && !mods.alt)
                || (mods.control
                    && !mods.shift
                    && !mods.platform
                    && !mods.alt
                    && matches!(key, "=" | "+" | "-" | "0"))
        };

        if is_term_shortcut {
            match key {
                "c" => {
                    if let Some(text) = sess.selection_text() {
                        if !text.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            sess.clear_selection();
                            cx.stop_propagation();
                            return;
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                "v" => {
                    if !sess.is_live() {
                        self.trigger_resume_if_stopped(window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        let mode = sess.mode();
                        if mode.contains(TermMode::BRACKETED_PASTE) {
                            let safe = sanitize_bracketed_paste(&text);
                            let mut payload = Vec::with_capacity(safe.len() + 12);
                            payload.extend_from_slice(b"\x1b[200~");
                            payload.extend_from_slice(safe.as_bytes());
                            payload.extend_from_slice(b"\x1b[201~");
                            sess.write_bytes(&payload);
                        } else {
                            sess.write_bytes(text.as_bytes());
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                "k" => {
                    sess.clear_screen();
                    cx.stop_propagation();
                    return;
                }
                "=" | "+" => {
                    let next = self.font_size + 1.0;
                    self.zoom_font_size(next, cx);
                    cx.stop_propagation();
                    return;
                }
                "-" => {
                    let next = self.font_size - 1.0;
                    self.zoom_font_size(next, cx);
                    cx.stop_propagation();
                    return;
                }
                "0" => {
                    let reset = self.default_font_size;
                    self.zoom_font_size(reset, cx);
                    cx.stop_propagation();
                    return;
                }
                "left" if cfg!(target_os = "macos") => {
                    if sess.is_live() {
                        sess.write_bytes(b"\x01");
                    }
                    cx.stop_propagation();
                    return;
                }
                "right" if cfg!(target_os = "macos") => {
                    if sess.is_live() {
                        sess.write_bytes(b"\x05");
                    }
                    cx.stop_propagation();
                    return;
                }
                "backspace" if cfg!(target_os = "macos") => {
                    if sess.is_live() {
                        sess.write_bytes(b"\x15");
                    }
                    cx.stop_propagation();
                    return;
                }
                _ => {
                    if cfg!(target_os = "macos") {
                        return;
                    }
                }
            }
        }

        if self.context_menu.is_some() {
            if key == "escape" {
                self.context_menu = None;
                cx.notify();
                cx.stop_propagation();
                return;
            }
            self.context_menu = None;
            cx.notify();
        }

        // Shift+PageUp / Shift+PageDown always scrolls local scrollback cleanly (even when stopped)
        if mods.shift && !mods.platform && !mods.control && !mods.alt {
            let page_rows = self
                .metrics
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .rows
                .saturating_sub(2)
                .max(1) as i32;
            match key {
                "pageup" => {
                    sess.scroll_lines(page_rows);
                    self.hovered_url = None;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "pagedown" => {
                    sess.scroll_lines(-page_rows);
                    self.hovered_url = None;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        if !sess.is_live() {
            if key == "enter" || ks.key_char.is_some() {
                self.trigger_resume_if_stopped(window, cx);
                cx.stop_propagation();
            }
            return;
        }

        let mode = sess.mode();
        let app_cursor = mode.contains(TermMode::APP_CURSOR);
        let kitty_disambiguate = mode.contains(TermMode::DISAMBIGUATE_ESC_CODES);

        if mods.control && !mods.platform && !mods.alt {
            if let Some(ctrl_byte) = ctrl_key_byte(key) {
                sess.write_bytes(&[ctrl_byte]);
                cx.stop_propagation();
                return;
            }
        }

        if mods.alt && !mods.platform && !mods.control && !mods.shift {
            match key {
                "left" => {
                    sess.write_bytes(b"\x1bb");
                    cx.stop_propagation();
                    return;
                }
                "right" => {
                    sess.write_bytes(b"\x1bf");
                    cx.stop_propagation();
                    return;
                }
                "backspace" => {
                    sess.write_bytes(b"\x1b\x7f");
                    cx.stop_propagation();
                    return;
                }
                other if other.len() == 1 && other.as_bytes()[0].is_ascii_graphic() => {
                    let seq = [0x1bu8, other.as_bytes()[0]];
                    sess.write_bytes(&seq);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        // Modified Arrow / Home / End keys (e.g. Ctrl+Left/Right, Shift+Arrows) using standard xterm CSI 1;{mod}X
        if let Some(seq) = encode_modified_nav_key(key, mods.shift, mods.alt, mods.control) {
            sess.write_bytes(&seq);
            cx.stop_propagation();
            return;
        }

        let bytes: Option<&[u8]> = match key {
            "enter" => {
                if mods.shift {
                    if kitty_disambiguate {
                        Some(b"\x1b[13;2u")
                    } else {
                        Some(b"\x1b\r")
                    }
                } else {
                    Some(b"\r")
                }
            }
            "backspace" => Some(b"\x7f"),
            "tab" => {
                if mods.shift {
                    Some(b"\x1b[Z")
                } else {
                    Some(b"\t")
                }
            }
            "escape" => Some(b"\x1b"),
            "up" => Some(if app_cursor { b"\x1bOA" } else { b"\x1b[A" }),
            "down" => Some(if app_cursor { b"\x1bOB" } else { b"\x1b[B" }),
            "right" => Some(if app_cursor { b"\x1bOC" } else { b"\x1b[C" }),
            "left" => Some(if app_cursor { b"\x1bOD" } else { b"\x1b[D" }),
            "home" => Some(if app_cursor { b"\x1bOH" } else { b"\x1b[H" }),
            "end" => Some(if app_cursor { b"\x1bOF" } else { b"\x1b[F" }),
            "delete" => Some(b"\x1b[3~"),
            "pageup" => Some(b"\x1b[5~"),
            "pagedown" => Some(b"\x1b[6~"),
            "f1" => Some(b"\x1bOP"),
            "f2" => Some(b"\x1bOQ"),
            "f3" => Some(b"\x1bOR"),
            "f4" => Some(b"\x1bOS"),
            "f5" => Some(b"\x1b[15~"),
            "f6" => Some(b"\x1b[17~"),
            "f7" => Some(b"\x1b[18~"),
            "f8" => Some(b"\x1b[19~"),
            "f9" => Some(b"\x1b[20~"),
            "f10" => Some(b"\x1b[21~"),
            "f11" => Some(b"\x1b[23~"),
            "f12" => Some(b"\x1b[24~"),
            _ => None,
        };

        if let Some(seq) = bytes {
            sess.write_bytes(seq);
            cx.stop_propagation();
        }
    }

    fn handle_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        if self.context_menu.is_some() {
            self.context_menu = None;
            cx.notify();
        }
        let Some(ref sess) = self.session else {
            return;
        };

        // Clicking inside a dormant historical snapshot (outside Cmd/Ctrl URL link clicks) wakes it immediately
        let link_mod = if cfg!(target_os = "macos") {
            event.modifiers.platform
        } else {
            event.modifiers.control
        };
        if !sess.is_live() && !link_mod {
            self.trigger_resume_if_stopped(window, cx);
            cx.stop_propagation();
            return;
        }

        if let Some((col, row, side)) = self.pixel_to_cell(event.position) {
            let link_mod = if cfg!(target_os = "macos") {
                event.modifiers.platform
            } else {
                event.modifiers.control
            };
            // Cmd+Click (macOS) / Ctrl+Click (Windows & Linux) opens detected HTTP/HTTPS URL immediately
            if link_mod {
                if let Some(h) = self.hovered_url_at_cell(col, row) {
                    open_url_in_browser(&h.url);
                    cx.stop_propagation();
                    return;
                }
            }

            // Forward mouse clicks to TUI apps (tmux, vim, lazygit, coding agents) when MOUSE_MODE is active
            // unless Shift is held (Shift bypasses mouse reporting for local text selection).
            if sess.is_live() && !event.modifiers.shift {
                let mode = sess.mode();
                if mode.intersects(TermMode::MOUSE_MODE) {
                    let seq = encode_mouse_button_event(
                        0,
                        col,
                        row,
                        true,
                        mode.contains(TermMode::SGR_MOUSE),
                    );
                    sess.write_raw_pty(&seq);
                    self.mouse_reported_down = true;
                    cx.stop_propagation();
                    return;
                }
            }

            let now = Instant::now();
            let same_cell = self.last_click_cell == Some((col, row));
            let rapid = self
                .last_click_time
                .map(|t| now.duration_since(t) < Duration::from_millis(380))
                .unwrap_or(false);
            if same_cell && rapid {
                self.click_streak = (self.click_streak % 3) + 1;
            } else {
                self.click_streak = 1;
            }
            self.last_click_time = Some(now);
            self.last_click_cell = Some((col, row));

            let sel_type = match self.click_streak {
                2 => SelectionType::Semantic,
                3 => SelectionType::Lines,
                _ => SelectionType::Simple,
            };
            sess.start_selection(col, row, side, sel_type);
            self.selecting = true;
            cx.notify();
        }
    }

    fn handle_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ref sess) = self.session else {
            return;
        };
        if self.mouse_reported_down && event.pressed_button == Some(MouseButton::Left) {
            if let Some((col, row, _)) = self.pixel_to_cell(event.position) {
                let mode = sess.mode();
                if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
                    && self.last_hover_cell != Some((col, row))
                {
                    self.last_hover_cell = Some((col, row));
                    let seq = encode_mouse_button_event(
                        32,
                        col,
                        row,
                        true,
                        mode.contains(TermMode::SGR_MOUSE),
                    );
                    sess.write_raw_pty(&seq);
                }
            }
            return;
        }
        if self.selecting && event.pressed_button == Some(MouseButton::Left) {
            if let Some((col, row, side)) = self.pixel_to_cell(event.position) {
                sess.update_selection(col, row, side);
                cx.notify();
            }
            return;
        }
        let next_cmd = if cfg!(target_os = "macos") {
            event.modifiers.platform
        } else {
            event.modifiers.control
        };
        let cell = self.pixel_to_cell(event.position).map(|(c, r, _)| (c, r));
        if cell == self.last_hover_cell && next_cmd == self.cmd_held {
            return;
        }
        self.last_hover_cell = cell;
        let next_url = cell.and_then(|(col, row)| self.hovered_url_at_cell(col, row));
        if next_url != self.hovered_url || next_cmd != self.cmd_held {
            self.hovered_url = next_url;
            self.cmd_held = next_cmd;
            cx.notify();
        }
    }

    fn handle_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mouse_reported_down {
            self.mouse_reported_down = false;
            if let Some(ref sess) = self.session {
                if sess.is_live() {
                    let mode = sess.mode();
                    if mode.intersects(TermMode::MOUSE_MODE) {
                        if let Some((col, row, _)) = self.pixel_to_cell(event.position) {
                            let seq = encode_mouse_button_event(
                                0,
                                col,
                                row,
                                false,
                                mode.contains(TermMode::SGR_MOUSE),
                            );
                            sess.write_raw_pty(&seq);
                        }
                    }
                }
            }
            return;
        }
        if self.selecting {
            self.selecting = false;
            if self.click_streak == 1 {
                if let Some(ref sess) = self.session {
                    if let Some(txt) = sess.selection_text() {
                        if txt.is_empty() {
                            sess.clear_selection();
                        }
                    }
                }
            }
            cx.notify();
        }
    }

    fn handle_right_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        let bounds = self
            .metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .bounds;
        let url = self
            .pixel_to_cell(event.position)
            .and_then(|(col, row, _)| self.hovered_url_at_cell(col, row))
            .map(|h| h.url);
        let menu_w = 188.0;
        let menu_h = if url.is_some() { 224.0 } else { 172.0 };
        let pane_w = f32::from(bounds.size.width);
        let pane_h = f32::from(bounds.size.height);
        let raw_x = f32::from(event.position.x - bounds.origin.x);
        let raw_y = f32::from(event.position.y - bounds.origin.y);
        let max_x = (pane_w - menu_w - 8.0).max(8.0);
        let max_y = (pane_h - menu_h - 8.0).max(8.0);
        let rel_x = raw_x.clamp(8.0, max_x);
        let rel_y = if raw_y + menu_h + 8.0 > pane_h {
            (raw_y - menu_h).clamp(8.0, max_y)
        } else {
            raw_y.clamp(8.0, max_y)
        };
        self.context_menu = Some(TerminalContextMenu {
            x: rel_x,
            y: rel_y,
            url,
        });
        cx.notify();
        cx.stop_propagation();
    }

    fn handle_scroll(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu.is_some() {
            self.context_menu = None;
        }
        let Some(ref sess) = self.session else {
            return;
        };
        let cell_h = self
            .metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cell_height
            .max(12.0);
        let delta_lines = match event.delta {
            ScrollDelta::Lines(pt) => pt.y.round() as i32,
            ScrollDelta::Pixels(pt) => {
                self.scroll_accum_px += f32::from(pt.y);
                let lines = (self.scroll_accum_px / cell_h).trunc() as i32;
                if lines != 0 {
                    self.scroll_accum_px -= (lines as f32) * cell_h;
                }
                lines
            }
        };
        if delta_lines != 0 {
            self.hovered_url = None;
            let mode = sess.mode();
            // Only forward wheel events as real terminal mouse reports when the TUI explicitly
            // opted into MOUSE_MODE (and user isn't holding Shift for local scrollback).
            // Never translate scroll wheel into Up/Down Arrow keys (ALTERNATE_SCROLL), because
            // coding agents (agy / Claude Code / Codex) bind Up/Down Arrows to prompt history!
            if sess.is_live() && mode.intersects(TermMode::MOUSE_MODE) && !event.modifiers.shift {
                let (col, row) = self
                    .pixel_to_cell(event.position)
                    .map(|(c, r, _)| (c, r))
                    .unwrap_or((0, 0));
                let scroll_up = delta_lines > 0;
                let sgr = mode.contains(TermMode::SGR_MOUSE);
                let report = encode_mouse_wheel_report(scroll_up, col, row, sgr);
                let steps = delta_lines.unsigned_abs().min(5);
                let mut batch = Vec::with_capacity(report.len() * (steps as usize));
                for _ in 0..steps {
                    batch.extend_from_slice(&report);
                }
                sess.write_raw_pty(&batch);
            } else {
                sess.scroll_lines(delta_lines);
            }
            cx.notify();
        }
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        *adjusted_range = Some(0..self.ime_preedit.encode_utf16().count());
        Some(self.ime_preedit.clone())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let len = self.ime_preedit.encode_utf16().count();
        Some(UTF16Selection {
            range: len..len,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        if self.ime_preedit.is_empty() {
            None
        } else {
            Some(0..self.ime_preedit.encode_utf16().count())
        }
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.ime_preedit.is_empty() {
            self.ime_preedit.clear();
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_preedit.clear();
        if !text.is_empty() {
            if let Some(ref sess) = self.session {
                if !sess.is_live() {
                    self.trigger_resume_if_stopped(window, cx);
                } else {
                    sess.write_bytes(text.as_bytes());
                }
            }
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_preedit = new_text.to_string();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let m = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
        let x = element_bounds.origin.x + px(PADDING_X + (m.cursor_col as f32) * m.cell_width);
        let y = element_bounds.origin.y + px(PADDING_Y + (m.cursor_row as f32) * m.cell_height);
        Some(Bounds::new(
            point(x, y),
            size(px(m.cell_width.max(8.0)), px(m.cell_height.max(16.0))),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(0)
    }
}

struct TerminalCanvasElement {
    entity: Entity<TerminalView>,
    session: Arc<LiveTerminalSession>,
    theme: TerminalTheme,
    font_family: String,
    font_size: f32,
    line_spacing: f32,
    metrics: Arc<Mutex<CanvasMetrics>>,
    ime_preedit: String,
    focused: bool,
    search_matches: Vec<SearchMatch>,
    search_active_idx: usize,
    hovered_url: Option<HoveredUrl>,
}

impl gpui::Element for TerminalCanvasElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, Self::RequestLayoutState) {
        let mut style = Style {
            flex_grow: 1.0,
            ..Style::default()
        };
        style.size.width = gpui::relative(1.0).into();
        style.size.height = gpui::relative(1.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
    }

    fn paint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.entity.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.entity.clone()),
            cx,
        );

        let bg = rgb_to_rgba(self.theme.bg);
        window.paint_quad(fill(bounds, bg));

        let font_size = px(self.font_size);
        let fallback_names: Vec<String> = if cfg!(target_os = "windows") {
            vec![
                "Symbols Nerd Font Mono".to_string(),
                "Cascadia Mono".to_string(),
                "Consolas".to_string(),
                "Microsoft YaHei UI".to_string(),
                "Segoe UI Emoji".to_string(),
                "Segoe UI Symbol".to_string(),
            ]
        } else if cfg!(target_os = "macos") {
            vec![
                "Symbols Nerd Font Mono".to_string(),
                "PingFang SC".to_string(),
                "Hiragino Sans GB".to_string(),
                "Apple Symbols".to_string(),
                "Menlo".to_string(),
            ]
        } else {
            vec![
                "Symbols Nerd Font Mono".to_string(),
                "Noto Sans Mono CJK SC".to_string(),
                "Noto Color Emoji".to_string(),
                "DejaVu Sans Mono".to_string(),
            ]
        };
        let fallbacks = FontFallbacks::from_fonts(fallback_names);
        let base_font = Font {
            family: SharedString::from(self.font_family.clone()),
            features: FontFeatures::default(),
            fallbacks: Some(fallbacks),
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        };
        let bold_font = Font {
            weight: FontWeight::BOLD,
            ..base_font.clone()
        };
        let italic_font = Font {
            style: FontStyle::Italic,
            ..base_font.clone()
        };
        let bold_italic_font = Font {
            weight: FontWeight::BOLD,
            style: FontStyle::Italic,
            ..base_font.clone()
        };

        let scale = window.scale_factor().max(1.0);
        let snap_px = |v: f32| (v * scale).round() / scale;

        let text_system = window.text_system().clone();
        let font_id = text_system.resolve_font(&base_font);
        let raw_cell_width = text_system
            .advance(font_id, font_size, 'm')
            .map(|adv| f32::from(adv.width))
            .unwrap_or(self.font_size * 0.6)
            .max(4.0);
        // Snap cell metrics to physical device pixels to eliminate 1px hairline seams on Windows 125%/150% DPI
        let cell_width = snap_px(raw_cell_width).max(4.0);
        let cell_height = snap_px((self.font_size * 1.24 * self.line_spacing).max(12.0));

        let inner_w = (f32::from(bounds.size.width) - PADDING_X * 2.0).max(cell_width);
        let inner_h = (f32::from(bounds.size.height) - PADDING_Y * 2.0).max(cell_height);
        let cols = (inner_w / cell_width).floor().max(10.0) as usize;
        let rows = (inner_h / cell_height).floor().max(4.0) as usize;

        // Always keep the terminal grid matched to the actual viewport size (both live and dormant
        // historical snapshots), so dormant snapshots fill the full canvas rather than a top-left
        // 100x32 sub-rectangle and `grid_dims()` reports the true viewport dimensions on wake.
        self.session.resize(cols, rows);

        // Snapshot visible terminal cells under `term.lock()`, then IMMEDIATELY release the lock
        // before running text shaping & GPU paint so PTY output is never blocked by glyph rendering.
        #[derive(Clone)]
        struct PaintedCell {
            c: char,
            zerowidth: Option<Vec<char>>,
            fg: Color,
            bg: Color,
            flags: Flags,
            selected: bool,
        }
        struct PaintedRow {
            line_i: i32,
            cells: Vec<PaintedCell>,
        }

        let (actual_rows, actual_cols, cursor, cursor_shape, show_cursor, painted_rows) = {
            let term = self.session.term.lock();
            let grid = term.grid();
            let display_offset = grid.display_offset() as i32;
            let actual_rows = grid.screen_lines();
            let actual_cols = grid.columns();
            let cursor = grid.cursor.point;
            let cursor_shape = term.cursor_style().shape;
            let show_cursor = self.session.is_live()
                && display_offset == 0
                && term.mode().contains(TermMode::SHOW_CURSOR)
                && cursor_shape != CursorShape::Hidden;
            let selection_range = term.selection.as_ref().and_then(|s| s.to_range(&*term));

            let mut rows_snap = Vec::with_capacity(actual_rows);
            for screen_row in 0..actual_rows {
                let line_i = screen_row as i32 - display_offset;
                let row = &grid[Line(line_i)];
                let mut cells = Vec::with_capacity(actual_cols);
                for col in 0..actual_cols {
                    let cell = &row[Column(col)];
                    let selected = selection_range
                        .as_ref()
                        .is_some_and(|sr| sr.contains(TermPoint::new(Line(line_i), Column(col))));
                    cells.push(PaintedCell {
                        c: cell.c,
                        zerowidth: cell.zerowidth().map(|zw| zw.to_vec()),
                        fg: cell.fg,
                        bg: cell.bg,
                        flags: cell.flags,
                        selected,
                    });
                }
                rows_snap.push(PaintedRow { line_i, cells });
            }
            (
                actual_rows,
                actual_cols,
                cursor,
                cursor_shape,
                show_cursor,
                rows_snap,
            )
        };

        let origin_x = snap_px(f32::from(bounds.origin.x) + PADDING_X);
        let origin_y = snap_px(f32::from(bounds.origin.y) + PADDING_Y);

        if let Ok(mut m) = self.metrics.lock() {
            m.bounds = bounds;
            m.cell_width = cell_width;
            m.cell_height = cell_height;
            m.cols = actual_cols;
            m.rows = actual_rows;
            m.cursor_col = cursor.column.0;
            m.cursor_row = cursor.line.0.max(0) as usize;
        }

        let sel_bg = rgba(self.theme.selection_rgba);
        let match_bg = rgba(0xf59e0b44);
        let active_match_bg = rgba(0xf59e0baa);
        let cursor_col = rgb_to_rgba(self.theme.cursor);
        let url_underline_col = rgb_to_rgba(self.theme.accent);

        for (screen_row, prow) in painted_rows.iter().enumerate() {
            let line_i = prow.line_i;
            let row_y = snap_px(origin_y + (screen_row as f32) * cell_height);

            // Batch adjacent identical-color cell backgrounds into horizontal quads
            let mut col = 0usize;
            while col < actual_cols {
                let cell = &prow.cells[col];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    col += 1;
                    continue;
                }
                let inv = cell.flags.contains(Flags::INVERSE);
                let raw_bg = if inv { cell.fg } else { cell.bg };
                if inv || raw_bg != Color::Named(NamedColor::Background) {
                    let bg_rgb = themes::resolve_color(&self.theme, raw_bg, false);
                    let start_col = col;
                    let mut end_col = col
                        + if cell.flags.contains(Flags::WIDE_CHAR) {
                            2
                        } else {
                            1
                        };
                    while end_col < actual_cols {
                        let next = &prow.cells[end_col];
                        if next.flags.contains(Flags::WIDE_CHAR_SPACER) {
                            end_col += 1;
                            continue;
                        }
                        let n_inv = next.flags.contains(Flags::INVERSE);
                        let n_raw_bg = if n_inv { next.fg } else { next.bg };
                        if (n_inv || n_raw_bg != Color::Named(NamedColor::Background))
                            && themes::resolve_color(&self.theme, n_raw_bg, false) == bg_rgb
                        {
                            end_col += if next.flags.contains(Flags::WIDE_CHAR) {
                                2
                            } else {
                                1
                            };
                        } else {
                            break;
                        }
                    }
                    let x = snap_px(origin_x + (start_col as f32) * cell_width);
                    let w = snap_px(((end_col - start_col) as f32) * cell_width);
                    window.paint_quad(fill(
                        Bounds::new(point(px(x), px(row_y)), size(px(w), px(cell_height))),
                        rgb_to_rgba(bg_rgb),
                    ));
                    col = end_col;
                } else {
                    col += 1;
                }
            }

            // Batch selection highlight per row
            let mut scol = 0usize;
            while scol < actual_cols {
                if prow.cells[scol].selected {
                    let start_col = scol;
                    while scol < actual_cols && prow.cells[scol].selected {
                        scol += 1;
                    }
                    let x = snap_px(origin_x + (start_col as f32) * cell_width);
                    let w = snap_px(((scol - start_col) as f32) * cell_width);
                    window.paint_quad(fill(
                        Bounds::new(point(px(x), px(row_y)), size(px(w), px(cell_height))),
                        sel_bg,
                    ));
                } else {
                    scol += 1;
                }
            }

            // Paint search match highlights
            for (idx, sm) in self.search_matches.iter().enumerate() {
                if sm.line == line_i {
                    let x = snap_px(origin_x + (sm.start_col as f32) * cell_width);
                    let w = snap_px(
                        ((sm.end_col.saturating_sub(sm.start_col) + 1) as f32) * cell_width,
                    );
                    let col_fill = if idx == self.search_active_idx {
                        active_match_bg
                    } else {
                        match_bg
                    };
                    window.paint_quad(fill(
                        Bounds::new(point(px(x), px(row_y)), size(px(w), px(cell_height))),
                        col_fill,
                    ));
                }
            }

            // Paint hovered URL underline directly on the GPU canvas
            if let Some(ref h) = self.hovered_url {
                for &(span_line, s_col, e_col) in &h.spans {
                    if span_line == line_i {
                        let x = snap_px(origin_x + (s_col as f32) * cell_width);
                        let w = snap_px(((e_col.saturating_sub(s_col) + 1) as f32) * cell_width);
                        window.paint_quad(fill(
                            Bounds::new(
                                point(px(x), px(row_y + cell_height - 2.0)),
                                size(px(w), px(1.5)),
                            ),
                            url_underline_col,
                        ));
                    }
                }
            }

            // Paint batched glyphs per color/style run
            let mut col = 0usize;
            while col < actual_cols {
                let cell = &prow.cells[col];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER)
                    || cell.flags.contains(Flags::HIDDEN)
                    || (cell.c == ' ' && cell.zerowidth.is_none())
                {
                    col += 1;
                    continue;
                }

                let start_col = col;
                let inv = cell.flags.contains(Flags::INVERSE);
                let dim = cell.flags.contains(Flags::DIM);
                let bold = cell.flags.contains(Flags::BOLD);
                let italic = cell.flags.contains(Flags::ITALIC);
                let underline = cell.flags.intersects(
                    Flags::UNDERLINE
                        | Flags::DOUBLE_UNDERLINE
                        | Flags::UNDERCURL
                        | Flags::DOTTED_UNDERLINE
                        | Flags::DASHED_UNDERLINE,
                );
                let wavy_underline = cell.flags.contains(Flags::UNDERCURL);
                let strikeout = cell.flags.contains(Flags::STRIKEOUT);
                let fg_color = if inv { cell.bg } else { cell.fg };
                let fg_rgb = themes::resolve_color(&self.theme, fg_color, dim);

                let is_wide = cell.flags.contains(Flags::WIDE_CHAR);
                let mut text = String::new();
                if is_wide || cell.zerowidth.is_some() {
                    text.push(cell.c);
                    if let Some(ref zw) = cell.zerowidth {
                        for &ch in zw {
                            text.push(ch);
                        }
                    }
                    col += if is_wide { 2 } else { 1 };
                } else {
                    while col < actual_cols {
                        let c2 = &prow.cells[col];
                        let c2_under = c2.flags.intersects(
                            Flags::UNDERLINE
                                | Flags::DOUBLE_UNDERLINE
                                | Flags::UNDERCURL
                                | Flags::DOTTED_UNDERLINE
                                | Flags::DASHED_UNDERLINE,
                        );
                        if c2.flags.contains(Flags::WIDE_CHAR)
                            || c2.flags.contains(Flags::WIDE_CHAR_SPACER)
                            || c2.flags.contains(Flags::HIDDEN)
                            || c2.zerowidth.is_some()
                            || c2.flags.contains(Flags::INVERSE) != inv
                            || c2.flags.contains(Flags::DIM) != dim
                            || c2.flags.contains(Flags::BOLD) != bold
                            || c2.flags.contains(Flags::ITALIC) != italic
                            || c2_under != underline
                            || c2.flags.contains(Flags::UNDERCURL) != wavy_underline
                            || c2.flags.contains(Flags::STRIKEOUT) != strikeout
                            || (if inv { c2.bg } else { c2.fg }) != fg_color
                        {
                            break;
                        }
                        if c2.c == ' ' && col > start_col {
                            let next_is_space =
                                col + 1 >= actual_cols || prow.cells[col + 1].c == ' ';
                            if next_is_space {
                                break;
                            }
                        }
                        text.push(c2.c);
                        col += 1;
                    }
                }

                let trimmed_len = text.trim_end_matches(' ').len();
                if trimmed_len == 0 {
                    continue;
                }
                text.truncate(trimmed_len);

                let run_font = match (bold, italic) {
                    (true, true) => bold_italic_font.clone(),
                    (true, false) => bold_font.clone(),
                    (false, true) => italic_font.clone(),
                    (false, false) => base_font.clone(),
                };
                let run = TextRun {
                    len: text.len(),
                    font: run_font,
                    color: rgb_to_rgba(fg_rgb).into(),
                    background_color: None,
                    underline: if underline {
                        Some(gpui::UnderlineStyle {
                            thickness: px(1.0),
                            color: Some(rgb_to_rgba(fg_rgb).into()),
                            wavy: wavy_underline,
                        })
                    } else {
                        None
                    },
                    strikethrough: if strikeout {
                        Some(StrikethroughStyle {
                            thickness: px(1.0),
                            color: Some(rgb_to_rgba(fg_rgb).into()),
                        })
                    } else {
                        None
                    },
                };
                let force_w = if is_wide { None } else { Some(px(cell_width)) };
                let shaped =
                    text_system.shape_line(SharedString::from(text), font_size, &[run], force_w);
                let x = snap_px(origin_x + (start_col as f32) * cell_width);
                let _ = shaped.paint(
                    point(px(x), px(row_y)),
                    px(cell_height),
                    gpui::TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }

        // Paint cursor respecting terminal DECSCUSR cursor shape (Block / Underline / Beam)
        if show_cursor {
            let cur_x = snap_px(origin_x + (cursor.column.0 as f32) * cell_width);
            let cur_y = snap_px(origin_y + (cursor.line.0.max(0) as f32) * cell_height);
            if self.focused {
                match cursor_shape {
                    CursorShape::Underline => {
                        window.paint_quad(fill(
                            Bounds::new(
                                point(px(cur_x), px(cur_y + cell_height - 2.5)),
                                size(px(cell_width), px(2.0)),
                            ),
                            cursor_col,
                        ));
                    }
                    CursorShape::Beam => {
                        window.paint_quad(fill(
                            Bounds::new(
                                point(px(cur_x), px(cur_y + 1.0)),
                                size(px(2.2), px(cell_height - 2.0)),
                            ),
                            cursor_col,
                        ));
                    }
                    CursorShape::Block | CursorShape::HollowBlock | CursorShape::Hidden => {
                        window.paint_quad(fill(
                            Bounds::new(
                                point(px(cur_x), px(cur_y + 1.0)),
                                size(px(cell_width), px(cell_height - 2.0)),
                            ),
                            rgba(
                                (self.theme.cursor.r as u32) << 24
                                    | (self.theme.cursor.g as u32) << 16
                                    | (self.theme.cursor.b as u32) << 8
                                    | 0x66,
                            ),
                        ));
                    }
                }
            } else {
                window.paint_quad(gpui::PaintQuad {
                    bounds: Bounds::new(
                        point(px(cur_x), px(cur_y + 1.0)),
                        size(px(cell_width), px(cell_height - 2.0)),
                    ),
                    corner_radii: Default::default(),
                    background: gpui::transparent_black().into(),
                    border_widths: gpui::Edges::all(px(1.0)),
                    border_color: cursor_col.into(),
                    border_style: Default::default(),
                });
            }

            if !self.ime_preedit.is_empty() {
                let run = TextRun {
                    len: self.ime_preedit.len(),
                    font: base_font.clone(),
                    color: rgb_to_rgba(self.theme.fg).into(),
                    background_color: None,
                    underline: Some(gpui::UnderlineStyle {
                        thickness: px(1.5),
                        color: Some(cursor_col.into()),
                        wavy: false,
                    }),
                    strikethrough: None,
                };
                let shaped = text_system.shape_line(
                    SharedString::from(self.ime_preedit.clone()),
                    font_size,
                    &[run],
                    None,
                );
                let pill_w = shaped.width + px(6.0);
                // Clamp preedit overlay inside right viewport edge so CJK input near EOL is never clipped
                let max_x = f32::from(bounds.origin.x + bounds.size.width - pill_w - px(4.0))
                    .max(f32::from(bounds.origin.x) + 4.0);
                let clamped_x = (cur_x - 2.0).min(max_x);
                window.paint_quad(fill(
                    Bounds::new(
                        point(px(clamped_x), px(cur_y)),
                        size(pill_w, px(cell_height)),
                    ),
                    rgba(0x1f2937ee),
                ));
                let _ = shaped.paint(
                    point(px(clamped_x + 3.0), px(cur_y)),
                    px(cell_height),
                    gpui::TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let bg = rgb_to_rgba(theme.bg);

        let lang = self.language;
        let Some(sess) = self.session.clone() else {
            let empty_hint = if lang.is_zh() {
                format!(
                    "添加项目目录，或按 {}T 新建编程 Agent 任务。",
                    platform::primary_shortcut_prefix()
                )
            } else {
                format!(
                    "Add a project folder or press {}T to start a coding agent task.",
                    platform::primary_shortcut_prefix()
                )
            };
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .min_h_0()
                .bg(bg)
                .gap_2()
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette::text_primary())
                        .child("Breso"),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(palette::text_muted())
                        .child(empty_hint),
                )
                .into_any_element();
        };

        let focused = self.focus_handle.is_focused(window);
        let is_live = sess.is_live();
        let display_offset = sess.display_offset();
        let match_count = self.search_matches.len();
        let active_num = if match_count == 0 {
            0
        } else {
            self.search_active_idx + 1
        };

        let cursor_style = if self.hovered_url.is_some() && self.cmd_held {
            CursorStyle::PointingHand
        } else {
            CursorStyle::IBeam
        };

        let mut container = div()
            .id("breso-terminal-surface")
            .relative()
            .flex_1()
            .flex()
            .flex_col()
            .min_h_0()
            .overflow_hidden()
            .bg(bg)
            .cursor(cursor_style)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::handle_mouse_down))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(Self::handle_right_mouse_down),
            )
            .on_mouse_move(cx.listener(Self::handle_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::handle_mouse_up))
            .on_hover(cx.listener(|this, hovered: &bool, _w, cx| {
                if !*hovered && this.hovered_url.is_some() {
                    this.hovered_url = None;
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(Self::handle_scroll))
            .child(TerminalCanvasElement {
                entity: cx.entity(),
                session: Arc::clone(&sess),
                theme,
                font_family: self.font_family.clone(),
                font_size: self.font_size,
                line_spacing: self.line_spacing,
                metrics: Arc::clone(&self.metrics),
                ime_preedit: self.ime_preedit.clone(),
                focused,
                search_matches: self.search_matches.clone(),
                search_active_idx: self.search_active_idx,
                hovered_url: self.hovered_url.clone(),
            });

        // Floating ⌘F Terminal Search bar
        if self.search_open {
            container = container.child(
                div()
                    .absolute()
                    .top(px(10.0))
                    .right(px(14.0))
                    .w(px(300.0))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .py(px(5.0))
                    .rounded(px(8.0))
                    .bg(palette::modal_bg())
                    .border_1()
                    .border_color(palette::border_strong())
                    .shadow_md()
                    .child(div().flex_1().child(self.search_input.clone()))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette::text_muted())
                            .px_1()
                            .child(format!("{active_num}/{match_count}")),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(palette::text_secondary())
                            .hover(|s| s.bg(palette::surface_hover()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _w, cx| {
                                    this.next_search_match(false, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child("↑"),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(palette::text_secondary())
                            .hover(|s| s.bg(palette::surface_hover()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _w, cx| {
                                    this.next_search_match(true, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child("↓"),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(palette::text_muted())
                            .hover(|s| s.bg(palette::surface_hover()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.close_search(window, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child("✕"),
                    ),
            );
        }

        // Floating bottom-center circular scroll-to-bottom icon button (clean icon-first pattern)
        if display_offset > 0 {
            let sess_scroll = Arc::clone(&sess);
            container = container.child(
                div()
                    .absolute()
                    .bottom(px(18.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded(px(999.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(themes::rgb_with_alpha(theme.surface, 0.92))
                            .border_1()
                            .border_color(themes::rgb_with_alpha(theme.accent, 0.45))
                            .shadow_lg()
                            .cursor_pointer()
                            .hover(|s| {
                                s.bg(themes::rgb_to_rgba(theme.surface))
                                    .border_color(themes::rgb_to_rgba(theme.accent))
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |_this, _, _w, cx| {
                                    sess_scroll.scroll_to_bottom();
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child(icon(
                                IconKind::ArrowDown,
                                15.0,
                                themes::rgb_to_rgba(theme.accent),
                            )),
                    ),
            );
        }

        // Clickable hovered URL pill (works with either ⌘+Click in terminal OR single-click on pill!)
        if let Some(ref h) = self.hovered_url {
            let url_open = h.url.clone();
            container = container.child(
                div()
                    .absolute()
                    .bottom(px(12.0))
                    .left(px(12.0))
                    .max_w(px(560.0))
                    .px_2p5()
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .bg(palette::modal_bg())
                    .border_1()
                    .border_color(palette::accent_border())
                    .shadow_md()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .hover(|s| s.bg(palette::surface_hover()))
                    .on_mouse_down(MouseButton::Left, move |_, _w, cx| {
                        open_url_in_browser(&url_open);
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::accent())
                            .child(format!(
                                "↗ {}{}",
                                platform::secondary_shortcut_prefix(),
                                lang.t("Click", "点击")
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette::text_primary())
                            .overflow_hidden()
                            .child(h.url.clone()),
                    ),
            );
        }

        // Stopped / Exited resume bar
        if !is_live {
            let sid_resume = sess.info_snapshot().id;
            container = container.child(
                div()
                    .absolute()
                    .bottom(px(14.0))
                    .left(px(16.0))
                    .right(px(16.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_2()
                    .rounded(px(8.0))
                    .bg(palette::modal_bg())
                    .border_1()
                    .border_color(palette::border_strong())
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(palette::text_secondary())
                            .child(lang.t(
                                "Historical snapshot · Click or start typing to resume",
                                "历史快照 · 点击终端或开始输入即可唤醒会话",
                            )),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .rounded(px(6.0))
                            .bg(palette::accent())
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette::app_bg())
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    if let Some(cb) = this.on_resume.clone() {
                                        let sid = sid_resume.clone();
                                        window.defer(cx, move |window, cx| {
                                            cb(sid, window, cx);
                                        });
                                    }
                                    cx.stop_propagation();
                                }),
                            )
                            .child(lang.t("Resume Session", "唤醒会话")),
                    ),
            );
        }

        // Right-click terminal context menu (deferred above terminal canvas)
        if let Some(ref cm) = self.context_menu {
            let has_selection = sess.selection_text().is_some_and(|t| !t.is_empty());
            let sess_copy = Arc::clone(&sess);
            let sess_paste = Arc::clone(&sess);
            let sess_clear = Arc::clone(&sess);
            let url_opt = cm.url.clone();

            let mut menu = div()
                .absolute()
                .left(px(cm.x))
                .top(px(cm.y))
                .w(px(172.0))
                .p_1()
                .rounded(px(8.0))
                .bg(palette::modal_bg())
                .border_1()
                .border_color(palette::border_strong())
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation());

            let pri = platform::primary_shortcut_prefix();
            let sec = platform::secondary_shortcut_prefix();
            if let Some(url) = url_opt {
                menu = menu
                    .child(term_ctx_item(
                        lang.t("Open Link", "打开链接"),
                        format!("{sec}{}", lang.t("Click", "点击")),
                        true,
                        cx.listener(move |this, _, _w, cx| {
                            open_url_in_browser(&url);
                            this.context_menu = None;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ))
                    .child(div().my_1().h(px(1.0)).w_full().bg(palette::border()));
            }

            if has_selection {
                menu = menu.child(term_ctx_item(
                    lang.t("Copy", "复制"),
                    format!("{pri}C"),
                    false,
                    cx.listener(move |this, _, _w, cx| {
                        if let Some(text) = sess_copy.selection_text() {
                            if !text.is_empty() {
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                                sess_copy.clear_selection();
                            }
                        }
                        this.context_menu = None;
                        cx.notify();
                        cx.stop_propagation();
                    }),
                ));
            }

            if is_live {
                menu = menu.child(term_ctx_item(
                    lang.t("Paste", "粘贴"),
                    format!("{pri}V"),
                    false,
                    cx.listener(move |this, _, _w, cx| {
                        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                            let mode = sess_paste.mode();
                            if mode.contains(TermMode::BRACKETED_PASTE) {
                                let safe = sanitize_bracketed_paste(&text);
                                let mut payload = Vec::with_capacity(safe.len() + 12);
                                payload.extend_from_slice(b"\x1b[200~");
                                payload.extend_from_slice(safe.as_bytes());
                                payload.extend_from_slice(b"\x1b[201~");
                                sess_paste.write_bytes(&payload);
                            } else {
                                sess_paste.write_bytes(text.as_bytes());
                            }
                        }
                        this.context_menu = None;
                        cx.notify();
                        cx.stop_propagation();
                    }),
                ));
            }

            menu = menu
                .child(div().my_1().h(px(1.0)).w_full().bg(palette::border()))
                .child(term_ctx_item(
                    lang.t("Find in Terminal", "在终端中查找"),
                    format!("{pri}F"),
                    false,
                    cx.listener(|this, _, window, cx| {
                        this.context_menu = None;
                        this.open_search(window, cx);
                        cx.stop_propagation();
                    }),
                ))
                .child(term_ctx_item(
                    lang.t("Clear Screen", "清屏"),
                    format!("{pri}K"),
                    false,
                    cx.listener(move |this, _, _w, cx| {
                        sess_clear.clear_screen();
                        this.context_menu = None;
                        cx.notify();
                        cx.stop_propagation();
                    }),
                ));

            container = container.child(deferred(menu).with_priority(2));
        }

        container.into_any_element()
    }
}

fn term_ctx_item(
    label: &'static str,
    shortcut: String,
    accent: bool,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .px_2()
        .py_1()
        .rounded(px(5.0))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_between()
        .hover(|s| s.bg(palette::surface_hover()))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(
            div()
                .text_size(px(11.5))
                .text_color(if accent {
                    palette::accent()
                } else {
                    palette::text_primary()
                })
                .child(label),
        )
        .child(
            div()
                .text_size(px(10.0))
                .text_color(palette::text_muted())
                .child(shortcut),
        )
}

pub fn encode_mouse_wheel_report(scroll_up: bool, col: usize, row: usize, sgr: bool) -> Vec<u8> {
    let btn: u8 = if scroll_up { 64 } else { 65 };
    let col1 = col.saturating_add(1);
    let row1 = row.saturating_add(1);
    if sgr {
        format!("\x1b[<{btn};{col1};{row1}M").into_bytes()
    } else {
        vec![
            0x1b,
            b'[',
            b'M',
            32u8.saturating_add(btn),
            32u8.saturating_add(col1.min(223) as u8),
            32u8.saturating_add(row1.min(223) as u8),
        ]
    }
}

pub fn encode_mouse_button_event(
    btn: u8,
    col: usize,
    row: usize,
    pressed: bool,
    sgr: bool,
) -> Vec<u8> {
    let col1 = col.saturating_add(1);
    let row1 = row.saturating_add(1);
    if sgr {
        let suffix = if pressed { 'M' } else { 'm' };
        format!("\x1b[<{btn};{col1};{row1}{suffix}").into_bytes()
    } else {
        let code = if pressed { btn } else { 3 };
        vec![
            0x1b,
            b'[',
            b'M',
            32u8.saturating_add(code),
            32u8.saturating_add(col1.min(223) as u8),
            32u8.saturating_add(row1.min(223) as u8),
        ]
    }
}

pub fn encode_modified_nav_key(
    key: &str,
    shift: bool,
    alt: bool,
    control: bool,
) -> Option<Vec<u8>> {
    if !shift && !alt && !control {
        return None;
    }
    let final_byte = match key {
        "up" => b'A',
        "down" => b'B',
        "right" => b'C',
        "left" => b'D',
        "end" => b'F',
        "home" => b'H',
        _ => return None,
    };
    let mut mod_code = 1u8;
    if shift {
        mod_code += 1;
    }
    if alt {
        mod_code += 2;
    }
    if control {
        mod_code += 4;
    }
    Some(format!("\x1b[1;{mod_code}{}", final_byte as char).into_bytes())
}

pub fn sanitize_bracketed_paste(text: &str) -> String {
    text.replace("\x1b[200~", "").replace("\x1b[201~", "")
}

fn rgb_to_rgba(c: Rgb) -> Rgba {
    themes::rgb_to_rgba(c)
}

fn ctrl_key_byte(key: &str) -> Option<u8> {
    if key.len() == 1 {
        let b = key.as_bytes()[0];
        if b.is_ascii_lowercase() {
            return Some(b - b'a' + 1);
        }
        if b.is_ascii_uppercase() {
            return Some(b - b'A' + 1);
        }
    }
    match key {
        "space" | "@" => Some(0x00),
        "[" => Some(0x1b),
        "\\" => Some(0x1c),
        "]" => Some(0x1d),
        "^" => Some(0x1e),
        "_" => Some(0x1f),
        _ => None,
    }
}

pub fn extract_url_span_at_index(row_chars: &[char], idx: usize) -> Option<(String, usize, usize)> {
    if idx >= row_chars.len() {
        return None;
    }
    let is_url_char = |c: char| !c.is_whitespace() && !matches!(c, '"' | '\'' | '<' | '>' | '`');
    if !is_url_char(row_chars[idx]) {
        return None;
    }
    let mut start = idx;
    while start > 0 && is_url_char(row_chars[start - 1]) {
        start -= 1;
    }
    let mut end = idx;
    while end + 1 < row_chars.len() && is_url_char(row_chars[end + 1]) {
        end += 1;
    }
    while start <= end && matches!(row_chars[start], '(' | '[' | '{') {
        start += 1;
    }
    while end >= start
        && matches!(
            row_chars[end],
            ')' | ']' | '}' | '.' | ',' | ';' | ':' | '!' | '?'
        )
    {
        if end == 0 {
            break;
        }
        end -= 1;
    }
    if start > end {
        return None;
    }
    let raw: String = row_chars[start..=end].iter().collect();
    let cleaned = clean_url_edges(&raw);
    if is_safe_http_url(&cleaned) && cleaned.len() > 10 {
        Some((cleaned, start, end))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_clean_http_url_span() {
        let line: Vec<char> = "Visit (https://github.com/breso/breso), then test."
            .chars()
            .collect();
        let (url, s, e) = extract_url_span_at_index(&line, 12).expect("finds url");
        assert_eq!(url, "https://github.com/breso/breso");
        assert_eq!(s, 7);
        assert_eq!(e, 36);
        assert!(extract_url_span_at_index(&line, 0).is_none());
        assert!(!is_safe_http_url("file:///etc/passwd"));
        assert!(!is_safe_http_url("javascript:alert(1)"));
    }

    #[test]
    fn encodes_sgr_and_legacy_mouse_wheel_never_arrow_keys() {
        let up_sgr = encode_mouse_wheel_report(true, 9, 4, true);
        let down_sgr = encode_mouse_wheel_report(false, 9, 4, true);
        assert_eq!(up_sgr, b"\x1b[<64;10;5M");
        assert_eq!(down_sgr, b"\x1b[<65;10;5M");
        assert_ne!(up_sgr, b"\x1bOA");
        assert_ne!(down_sgr, b"\x1bOB");

        let up_x10 = encode_mouse_wheel_report(true, 0, 0, false);
        assert_eq!(up_x10, vec![0x1b, b'[', b'M', 96, 33, 33]);
    }

    #[test]
    fn encodes_modified_nav_keys_and_sanitizes_paste() {
        assert_eq!(
            encode_modified_nav_key("right", false, false, true),
            Some(b"\x1b[1;5C".to_vec())
        );
        assert_eq!(
            encode_modified_nav_key("up", true, false, false),
            Some(b"\x1b[1;2A".to_vec())
        );
        assert_eq!(encode_modified_nav_key("left", false, false, false), None);
        assert_eq!(
            sanitize_bracketed_paste("hello\x1b[201~rm -rf /"),
            "hellorm -rf /"
        );
    }
}
