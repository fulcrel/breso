use crate::artifacts::{SessionArtifactTracker, SessionArtifactsSnapshot};
use crate::git_info::read_git_branch;
use crate::hook_server::DeterministicStatus;
use crate::models::{
    AgentPreset, PersistedTask, ProxyMode, RuntimeKind, SessionInfo, SessionStatus, WorkspaceTarget,
};
use crate::platform::{self, ProcessGuard};
use crate::pty_protocol::{
    extract_osc7_cwd, extract_osc_status, extract_osc_title, sanitize_auto_title,
    summarize_prompt_to_title, BelOscState, OutputActivityTracker, PromptInputCapture,
};
use crate::pty_shell::{cleanup_stale_runtime_dirs, prepare_shell_launch, ShellLaunchParams};
use crate::task_store;
use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as TermPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config as TermConfig, Term, TermMode};
use alacritty_terminal::vte::ansi::{self, Color, Handler, NamedColor};
use portable_pty::{native_pty_system, Child, MasterPty, PtySize};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, Notify};

const REMOTE_OUTPUT_RING_MAX_BYTES: usize = 128 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct RemoteQuickAction {
    pub label: String,
    pub key: String,
    /// Visual style hint: "primary" | "neutral" | "danger"
    pub style: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteScreenFrame {
    pub seq: u64,
    pub cols: u16,
    pub rows: u16,
    /// Rendered ANSI lines directly from `alacritty_terminal` (already resolved all cursor/TUI redraws).
    pub lines: Vec<String>,
    /// Box-stripped, mobile-friendly clean text lines for Reader view & IM Bot messages.
    pub clean_lines: Vec<String>,
    /// Context-aware quick approval/choice buttons detected from the active bottom prompt.
    pub actions: Vec<RemoteQuickAction>,
}

#[allow(dead_code)]
pub type RemoteOutputSubscription = (
    u64,
    Option<String>,
    Vec<(u64, String)>,
    broadcast::Receiver<(u64, String)>,
);

struct OutputRingBuffer {
    chunks: VecDeque<(u64, String)>,
    total_bytes: usize,
}

impl OutputRingBuffer {
    fn new() -> Self {
        Self {
            chunks: VecDeque::new(),
            total_bytes: 0,
        }
    }

    fn push(&mut self, seq: u64, text: String) {
        self.total_bytes = self.total_bytes.saturating_add(text.len());
        self.chunks.push_back((seq, text));
        while self.total_bytes > REMOTE_OUTPUT_RING_MAX_BYTES && self.chunks.len() > 1 {
            if let Some((_, old)) = self.chunks.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(old.len());
            }
        }
    }

    #[allow(dead_code)]
    fn collect_since(&self, since_seq: u64) -> Option<Vec<(u64, String)>> {
        let first_seq = self.chunks.front().map(|(s, _)| *s)?;
        if since_seq.saturating_add(1) < first_seq {
            return None;
        }
        Some(
            self.chunks
                .iter()
                .filter(|(s, _)| *s > since_seq)
                .cloned()
                .collect(),
        )
    }
}

#[derive(Clone, Copy)]
pub struct GridSize {
    pub cols: usize,
    pub rows: usize,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// Lock-free PTY event listener: pushes `PtyWrite` replies to a bounded channel drained
/// off-lock by a dedicated writer thread, eliminating bidirectional PTY pipe deadlocks
/// while holding `session.term.lock()`.
#[derive(Clone)]
pub struct TermEventProxy {
    pty_tx: Arc<Mutex<Option<mpsc::SyncSender<Vec<u8>>>>>,
    dirty_gen: Arc<AtomicU64>,
    dirty_notify: Arc<Notify>,
}

impl EventListener for TermEventProxy {
    fn send_event(&self, event: TermEvent) {
        match event {
            TermEvent::PtyWrite(text) => {
                // Crucial for Claude Code / Codex / agy / vim TUI queries (DA1, DSR, OSC replies),
                // sent asynchronously so we NEVER perform blocking PTY I/O while holding `term.lock()`.
                let tx = self
                    .pty_tx
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if let Some(tx) = tx {
                    let _ = tx.try_send(text.into_bytes());
                }
            }
            TermEvent::Wakeup => {
                self.dirty_gen.fetch_add(1, Ordering::Release);
                self.dirty_notify.notify_one();
            }
            _ => {}
        }
    }
}

struct DetachedProcess {
    pty_tx: Option<mpsc::SyncSender<Vec<u8>>>,
    guard: Option<ProcessGuard>,
    child: Option<Box<dyn Child + Send + Sync>>,
    master: Option<Box<dyn MasterPty + Send>>,
    runtime_dir: Option<PathBuf>,
}

impl DetachedProcess {
    fn terminate_now(mut self) {
        // Strict ConPTY-safe shutdown order:
        // 1. Kill entire process tree (Win32 Job Object / Unix -pgid)
        if let Some(mut g) = self.guard.take() {
            g.terminate();
        }
        // 2. Kill direct child handle and reap briefly
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            for _ in 0..8 {
                match child.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) => std::thread::sleep(Duration::from_millis(12)),
                }
            }
            let _ = child.try_wait();
        }
        // 3. Close PTY writer channel so writer thread exits and drops write handle
        drop(self.pty_tx.take());
        // 4. Close master (ConPTY ClosePseudoConsole returns cleanly once child is terminated)
        drop(self.master.take());
        // 5. Remove private session bootstrap/hook directory
        if let Some(dir) = self.runtime_dir.take() {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

pub struct LiveTerminalSession {
    pub info: Mutex<SessionInfo>,
    pub term: Arc<FairMutex<Term<TermEventProxy>>>,
    pub dirty_gen: Arc<AtomicU64>,
    pub dirty_notify: Arc<Notify>,
    pty_tx: Arc<Mutex<Option<mpsc::SyncSender<Vec<u8>>>>>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    child: Mutex<Option<Box<dyn Child + Send + Sync>>>,
    process_guard: Mutex<Option<ProcessGuard>>,
    run_id: AtomicU64,
    closed: AtomicBool,
    has_working_hook: AtomicBool,
    has_done_hook: AtomicBool,
    primary_agent_id: Mutex<String>,
    primary_agent_name: Mutex<String>,
    known_agents: Mutex<Vec<AgentPreset>>,
    input_capture: Mutex<PromptInputCapture>,
    activity: Mutex<OutputActivityTracker>,
    last_cols: Mutex<usize>,
    last_rows: Mutex<usize>,
    runtime_dir: Mutex<Option<PathBuf>>,
    pub child_pid: Mutex<Option<u32>>,
    pub session_started_at: AtomicU64,
    last_saved_snapshot_gen: AtomicU64,
    artifacts: Mutex<SessionArtifactTracker>,
    output_seq: AtomicU64,
    output_ring: Mutex<OutputRingBuffer>,
    output_tx: broadcast::Sender<(u64, String)>,
}

impl LiveTerminalSession {
    pub fn mark_dirty(&self) {
        self.dirty_gen.fetch_add(1, Ordering::Release);
        self.dirty_notify.notify_one();
    }

    /// Push raw PTY output into the non-blocking mobile broadcast stream + 128 KiB ring buffer.
    fn publish_remote_output(&self, raw: &[u8]) {
        if raw.is_empty() {
            return;
        }
        let text = String::from_utf8_lossy(raw).into_owned();
        let seq = self.output_seq.fetch_add(1, Ordering::AcqRel) + 1;
        {
            let mut ring = self.output_ring.lock().unwrap_or_else(|e| e.into_inner());
            ring.push(seq, text.clone());
        }
        let _ = self.output_tx.send((seq, text));
    }

    /// Subscribe a mobile WebSocket client to live PTY output without disturbing desktop rendering
    /// or resizing the desktop PTY. Returns `(current_seq, full_snapshot_if_needed, delta_chunks, rx)`.
    #[allow(dead_code)]
    pub fn subscribe_remote_output(&self, since_seq: Option<u64>) -> RemoteOutputSubscription {
        let rx = self.output_tx.subscribe();
        let cur_seq = self.output_seq.load(Ordering::Acquire);
        if let Some(prev) = since_seq {
            if prev == cur_seq {
                return (cur_seq, None, Vec::new(), rx);
            }
            if prev < cur_seq {
                let delta = {
                    let ring = self.output_ring.lock().unwrap_or_else(|e| e.into_inner());
                    ring.collect_since(prev)
                };
                if let Some(chunks) = delta {
                    return (cur_seq, None, chunks, rx);
                }
            }
        }
        let snap = self.serialize_ansi_snapshot(200);
        (cur_seq, Some(snap), Vec::new(), rx)
    }

    pub fn started_at_secs(&self) -> u64 {
        self.session_started_at.load(Ordering::Acquire)
    }

    pub fn artifacts_snapshot(&self) -> SessionArtifactsSnapshot {
        self.artifacts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot()
    }

    pub fn clear_captured_links(&self) {
        self.artifacts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear_links();
    }

    pub fn artifacts_count(&self) -> usize {
        self.artifacts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .count()
    }

    pub fn info_snapshot(&self) -> SessionInfo {
        self.info.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn is_live(&self) -> bool {
        let info = self.info.lock().unwrap_or_else(|e| e.into_inner());
        info.is_live
            && info.status != SessionStatus::Exited
            && info.status != SessionStatus::Stopped
    }

    /// Write raw protocol bytes (e.g. mouse wheel SGR reports, redraw control) straight to PTY
    /// without clearing selection, jumping scrollback, or polluting prompt/activity trackers.
    pub fn write_raw_pty(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let tx = self
            .pty_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(tx) = tx {
            let _ = tx.try_send(bytes.to_vec());
        }
    }

    pub fn write_bytes(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        {
            let mut t = self.term.lock();
            if t.grid().display_offset() > 0 {
                t.scroll_display(Scroll::Bottom);
            }
            t.selection = None;
        }
        if let Ok(s) = std::str::from_utf8(bytes) {
            self.activity
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .note_input(s, Instant::now());
            let should_auto_title = {
                let mut info = self.info.lock().unwrap_or_else(|e| e.into_inner());
                if info.status == SessionStatus::Attention {
                    info.status = SessionStatus::Idle;
                }
                !info.custom_title
            };
            if should_auto_title {
                let maybe_prompt = self
                    .input_capture
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .feed(s);
                if let Some(prompt_line) = maybe_prompt {
                    if let Some(summary) = summarize_prompt_to_title(&prompt_line) {
                        let sid = {
                            let mut info = self.info.lock().unwrap_or_else(|e| e.into_inner());
                            info.title = summary.clone();
                            info.id.clone()
                        };
                        // Persist auto-title off the UI thread so typing Enter never stalls on disk I/O
                        std::thread::spawn(move || {
                            task_store::update_task_title(&sid, &summary, false);
                        });
                    }
                }
            }
        }
        self.write_raw_pty(bytes);
        self.mark_dirty();
    }

    pub fn resize(&self, cols: usize, rows: usize) {
        let cols = cols.max(2);
        let rows = rows.max(2);
        {
            let mut lc = self.last_cols.lock().unwrap_or_else(|e| e.into_inner());
            let mut lr = self.last_rows.lock().unwrap_or_else(|e| e.into_inner());
            if *lc == cols && *lr == rows {
                return;
            }
            *lc = cols;
            *lr = rows;
        }
        self.activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .note_resize(Instant::now());
        {
            let mut t = self.term.lock();
            t.resize(GridSize { cols, rows });
        }
        if let Some(m) = self
            .master
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            let _ = m.resize(PtySize {
                rows: rows as u16,
                cols: cols as u16,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
        self.mark_dirty();
    }

    pub fn scroll_lines(&self, delta: i32) {
        let mut t = self.term.lock();
        t.scroll_display(Scroll::Delta(delta));
        drop(t);
        self.mark_dirty();
    }

    pub fn scroll_to_bottom(&self) {
        let mut t = self.term.lock();
        if t.grid().display_offset() > 0 {
            t.scroll_display(Scroll::Bottom);
            drop(t);
            self.mark_dirty();
        }
    }

    pub fn display_offset(&self) -> usize {
        self.term.lock().grid().display_offset()
    }

    pub fn start_selection(&self, col: usize, row: usize, side: Side, ty: SelectionType) {
        let mut t = self.term.lock();
        let display_offset = t.grid().display_offset() as i32;
        let line = Line(row as i32 - display_offset);
        t.selection = Some(Selection::new(ty, TermPoint::new(line, Column(col)), side));
        drop(t);
        self.mark_dirty();
    }

    pub fn update_selection(&self, col: usize, row: usize, side: Side) {
        let mut t = self.term.lock();
        let display_offset = t.grid().display_offset() as i32;
        let line = Line(row as i32 - display_offset);
        if let Some(sel) = t.selection.as_mut() {
            sel.update(TermPoint::new(line, Column(col)), side);
        }
        drop(t);
        self.mark_dirty();
    }

    pub fn clear_selection(&self) {
        let mut t = self.term.lock();
        if t.selection.take().is_some() {
            drop(t);
            self.mark_dirty();
        }
    }

    pub fn selection_text(&self) -> Option<String> {
        self.term.lock().selection_to_string()
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    pub fn clear_screen(&self) {
        let in_alt = self.mode().contains(TermMode::ALT_SCREEN);
        if !in_alt {
            let mut t = self.term.lock();
            t.clear_screen(ansi::ClearMode::All);
            t.clear_screen(ansi::ClearMode::Saved);
            drop(t);
            self.mark_dirty();
        }
        if self.is_live() {
            self.write_raw_pty(b"\x0c");
        }
    }

    /// Extract visible + recent scrollback lines as clean ANSI text (preserving fg, bg, bold,
    /// underline, inverse, and combining zerowidth chars) for cold-restart snapshot replay.
    pub fn serialize_ansi_snapshot(&self, max_lines: usize) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let total_lines = grid.total_lines();
        let screen_lines = grid.screen_lines();
        let history = total_lines.saturating_sub(screen_lines);
        let cols = grid.columns();

        let start_line_i32 = -(history.min(max_lines.saturating_sub(screen_lines)) as i32);
        let end_line_i32 = screen_lines as i32;

        let mut lines_out: Vec<String> = Vec::new();
        for line_i in start_line_i32..end_line_i32 {
            let row = &grid[Line(line_i)];
            let mut last_non_empty = None;
            for col in (0..cols).rev() {
                let cell = &row[Column(col)];
                if cell.c != ' '
                    || cell.bg != Color::Named(NamedColor::Background)
                    || cell.flags.contains(Flags::INVERSE)
                {
                    last_non_empty = Some(col);
                    break;
                }
            }
            let Some(end_col) = last_non_empty else {
                lines_out.push(String::new());
                continue;
            };

            let mut out = String::new();
            let mut cur_fg = Color::Named(NamedColor::Foreground);
            let mut cur_bg = Color::Named(NamedColor::Background);
            let mut cur_bold = false;
            let mut cur_underline = false;
            let mut cur_inverse = false;
            for col in 0..=end_col {
                let cell = &row[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                let bold = cell.flags.contains(Flags::BOLD);
                let underline = cell.flags.contains(Flags::UNDERLINE);
                let inverse = cell.flags.contains(Flags::INVERSE);
                if cell.fg != cur_fg
                    || cell.bg != cur_bg
                    || bold != cur_bold
                    || underline != cur_underline
                    || inverse != cur_inverse
                {
                    out.push_str("\x1b[0");
                    if bold {
                        out.push_str(";1");
                    }
                    if underline {
                        out.push_str(";4");
                    }
                    if inverse {
                        out.push_str(";7");
                    }
                    match cell.fg {
                        Color::Spec(rgb) => {
                            out.push_str(&format!(";38;2;{};{};{}", rgb.r, rgb.g, rgb.b));
                        }
                        Color::Indexed(idx) => {
                            out.push_str(&format!(";38;5;{idx}"));
                        }
                        Color::Named(named) => {
                            if let Some(code) = named_fg_sgr(named) {
                                out.push_str(&format!(";{code}"));
                            }
                        }
                    }
                    match cell.bg {
                        Color::Spec(rgb) => {
                            out.push_str(&format!(";48;2;{};{};{}", rgb.r, rgb.g, rgb.b));
                        }
                        Color::Indexed(idx) => {
                            out.push_str(&format!(";48;5;{idx}"));
                        }
                        Color::Named(named) => {
                            if let Some(code) = named_bg_sgr(named) {
                                out.push_str(&format!(";{code}"));
                            }
                        }
                    }
                    out.push('m');
                    cur_fg = cell.fg;
                    cur_bg = cell.bg;
                    cur_bold = bold;
                    cur_underline = underline;
                    cur_inverse = inverse;
                }
                out.push(cell.c);
                if let Some(zw) = cell.zerowidth() {
                    for &ch in zw {
                        out.push(ch);
                    }
                }
            }
            if cur_fg != Color::Named(NamedColor::Foreground)
                || cur_bg != Color::Named(NamedColor::Background)
                || cur_bold
                || cur_underline
                || cur_inverse
            {
                out.push_str("\x1b[0m");
            }
            lines_out.push(out);
        }

        while lines_out.last().is_some_and(|l| l.is_empty()) {
            lines_out.pop();
        }
        lines_out.join("\r\n")
    }

    /// Serializes a clean, already-rendered 2D terminal frame directly from `alacritty_terminal`
    /// so mobile WebSockets & IM Bots NEVER suffer from raw PTY TUI cursor-redraw/spinner spam.
    pub fn serialize_remote_screen(&self, max_lines: usize) -> RemoteScreenFrame {
        let seq = self.output_seq.load(Ordering::Acquire);
        let term = self.term.lock();
        let grid = term.grid();
        let total_lines = grid.total_lines();
        let screen_lines = grid.screen_lines();
        let history = total_lines.saturating_sub(screen_lines);
        let cols = grid.columns();

        let start_line_i32 = -(history.min(max_lines.saturating_sub(screen_lines)) as i32);
        let end_line_i32 = screen_lines as i32;

        let mut lines_out: Vec<String> = Vec::with_capacity(max_lines.min(total_lines));
        let mut plain_lines: Vec<String> = Vec::with_capacity(max_lines.min(total_lines));

        for line_i in start_line_i32..end_line_i32 {
            let row = &grid[Line(line_i)];
            let mut last_non_empty = None;
            for col in (0..cols).rev() {
                let cell = &row[Column(col)];
                if cell.c != ' '
                    || cell.bg != Color::Named(NamedColor::Background)
                    || cell.flags.contains(Flags::INVERSE)
                {
                    last_non_empty = Some(col);
                    break;
                }
            }
            let Some(end_col) = last_non_empty else {
                lines_out.push(String::new());
                plain_lines.push(String::new());
                continue;
            };

            let mut out = String::new();
            let mut plain = String::new();
            let mut cur_fg = Color::Named(NamedColor::Foreground);
            let mut cur_bg = Color::Named(NamedColor::Background);
            let mut cur_bold = false;
            let mut cur_underline = false;
            let mut cur_inverse = false;
            for col in 0..=end_col {
                let cell = &row[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                let bold = cell.flags.contains(Flags::BOLD);
                let underline = cell.flags.contains(Flags::UNDERLINE);
                let inverse = cell.flags.contains(Flags::INVERSE);
                if cell.fg != cur_fg
                    || cell.bg != cur_bg
                    || bold != cur_bold
                    || underline != cur_underline
                    || inverse != cur_inverse
                {
                    out.push_str("\x1b[0");
                    if bold {
                        out.push_str(";1");
                    }
                    if underline {
                        out.push_str(";4");
                    }
                    if inverse {
                        out.push_str(";7");
                    }
                    match cell.fg {
                        Color::Spec(rgb) => {
                            out.push_str(&format!(";38;2;{};{};{}", rgb.r, rgb.g, rgb.b));
                        }
                        Color::Indexed(idx) => {
                            out.push_str(&format!(";38;5;{idx}"));
                        }
                        Color::Named(named) => {
                            if let Some(code) = named_fg_sgr(named) {
                                out.push_str(&format!(";{code}"));
                            }
                        }
                    }
                    match cell.bg {
                        Color::Spec(rgb) => {
                            out.push_str(&format!(";48;2;{};{};{}", rgb.r, rgb.g, rgb.b));
                        }
                        Color::Indexed(idx) => {
                            out.push_str(&format!(";48;5;{idx}"));
                        }
                        Color::Named(named) => {
                            if let Some(code) = named_bg_sgr(named) {
                                out.push_str(&format!(";{code}"));
                            }
                        }
                    }
                    out.push('m');
                    cur_fg = cell.fg;
                    cur_bg = cell.bg;
                    cur_bold = bold;
                    cur_underline = underline;
                    cur_inverse = inverse;
                }
                out.push(cell.c);
                plain.push(cell.c);
                if let Some(zw) = cell.zerowidth() {
                    for &ch in zw {
                        out.push(ch);
                        plain.push(ch);
                    }
                }
            }
            if cur_fg != Color::Named(NamedColor::Foreground)
                || cur_bg != Color::Named(NamedColor::Background)
                || cur_bold
                || cur_underline
                || cur_inverse
            {
                out.push_str("\x1b[0m");
            }
            lines_out.push(out);
            plain_lines.push(plain.trim_end().to_string());
        }

        while lines_out.last().is_some_and(|l| l.is_empty()) {
            lines_out.pop();
            plain_lines.pop();
        }

        let clean_lines = extract_clean_reader_lines(&plain_lines);
        let actions = detect_remote_prompt_actions(&plain_lines);
        RemoteScreenFrame {
            seq,
            cols: cols as u16,
            rows: screen_lines as u16,
            lines: lines_out,
            clean_lines,
            actions,
        }
    }

    /// Returns the last `max_lines` clean plain-text lines from the terminal scrollback + screen
    /// (used by the `Breso tail` CLI control-plane command).
    pub fn tail_plain_text(&self, max_lines: usize) -> String {
        let max_lines = max_lines.clamp(1, 500);
        let t = self.term.lock();
        let grid = t.grid();
        let top_line = grid.topmost_line().0;
        let bottom_line = grid.bottommost_line().0;
        let cols = grid.columns();

        let mut all_lines = Vec::new();
        for line_i in top_line..=bottom_line {
            let row = &grid[Line(line_i)];
            let mut s = String::with_capacity(cols);
            for col in 0..cols {
                let cell = &row[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                s.push(cell.c);
            }
            all_lines.push(s.trim_end().to_string());
        }
        while all_lines.last().is_some_and(|l| l.is_empty()) {
            all_lines.pop();
        }
        let start = all_lines.len().saturating_sub(max_lines);
        all_lines[start..].join("\n")
    }

    fn detach_process(&self) -> DetachedProcess {
        self.closed.store(true, Ordering::Release);
        DetachedProcess {
            pty_tx: self.pty_tx.lock().unwrap_or_else(|e| e.into_inner()).take(),
            guard: self
                .process_guard
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take(),
            child: self.child.lock().unwrap_or_else(|e| e.into_inner()).take(),
            master: self.master.lock().unwrap_or_else(|e| e.into_inner()).take(),
            runtime_dir: self
                .runtime_dir
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take(),
        }
    }

    pub fn terminate_process_async(&self) {
        let detached = self.detach_process();
        std::thread::spawn(move || detached.terminate_now());
    }

    pub fn terminate_process(&self) {
        let detached = self.detach_process();
        detached.terminate_now();
    }
}

/// Estimate initial `(cols, rows)` wide enough to replay a saved ANSI snapshot without
/// premature hard-wrapping at 100 columns before `TerminalView::paint` resizes it to the viewport.
fn estimate_snapshot_grid_dims(snapshot: &str) -> (usize, usize) {
    let mut max_cols = 120usize;
    let mut line_count = 0usize;
    for line in snapshot.lines() {
        line_count += 1;
        let mut cols = 0usize;
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                if chars.peek() == Some(&'[') {
                    chars.next();
                    for esc in chars.by_ref() {
                        if ('@'..='~').contains(&esc) {
                            break;
                        }
                    }
                }
                continue;
            }
            if c == '\r' {
                continue;
            }
            cols += if c.is_ascii() { 1 } else { 2 };
        }
        if cols > max_cols {
            max_cols = cols;
        }
    }
    (max_cols.clamp(120, 300), line_count.clamp(40, 80))
}

fn named_fg_sgr(n: NamedColor) -> Option<u8> {
    Some(match n {
        NamedColor::Black | NamedColor::DimBlack => 30,
        NamedColor::Red | NamedColor::DimRed => 31,
        NamedColor::Green | NamedColor::DimGreen => 32,
        NamedColor::Yellow | NamedColor::DimYellow => 33,
        NamedColor::Blue | NamedColor::DimBlue => 34,
        NamedColor::Magenta | NamedColor::DimMagenta => 35,
        NamedColor::Cyan | NamedColor::DimCyan => 36,
        NamedColor::White | NamedColor::DimWhite => 37,
        NamedColor::BrightBlack => 90,
        NamedColor::BrightRed => 91,
        NamedColor::BrightGreen => 92,
        NamedColor::BrightYellow => 93,
        NamedColor::BrightBlue => 94,
        NamedColor::BrightMagenta => 95,
        NamedColor::BrightCyan => 96,
        NamedColor::BrightWhite | NamedColor::BrightForeground => 97,
        _ => return None,
    })
}

fn named_bg_sgr(n: NamedColor) -> Option<u8> {
    Some(match n {
        NamedColor::Black | NamedColor::DimBlack => 40,
        NamedColor::Red | NamedColor::DimRed => 41,
        NamedColor::Green | NamedColor::DimGreen => 42,
        NamedColor::Yellow | NamedColor::DimYellow => 43,
        NamedColor::Blue | NamedColor::DimBlue => 44,
        NamedColor::Magenta | NamedColor::DimMagenta => 45,
        NamedColor::Cyan | NamedColor::DimCyan => 46,
        NamedColor::White | NamedColor::DimWhite => 47,
        NamedColor::BrightBlack => 100,
        NamedColor::BrightRed => 101,
        NamedColor::BrightGreen => 102,
        NamedColor::BrightYellow => 103,
        NamedColor::BrightBlue => 104,
        NamedColor::BrightMagenta => 105,
        NamedColor::BrightCyan => 106,
        NamedColor::BrightWhite | NamedColor::BrightForeground => 107,
        _ => return None,
    })
}

pub struct SpawnSessionRequest {
    pub session_id: String,
    pub project_id: String,
    pub cwd: String,
    pub target: WorkspaceTarget,
    pub worktree_path: Option<String>,
    pub worktree_branch: Option<String>,
    pub shell: String,
    pub agent: AgentPreset,
    pub override_args: Option<Vec<String>>,
    pub title: String,
    pub custom_title: bool,
    pub initial_command: Option<String>,
    pub proxy_mode: ProxyMode,
    pub local_proxy_port: Option<u16>,
    pub no_proxy_rules: Vec<String>,
    pub ca_cert_path: Option<String>,
    pub cols: usize,
    pub rows: usize,
    pub all_agents: Vec<AgentPreset>,
    pub hook_endpoint: Option<(u16, String)>,
}

pub struct SessionManager {
    sessions: Arc<Mutex<HashMap<String, Arc<LiveTerminalSession>>>>,
    exited_ids: Arc<Mutex<Vec<String>>>,
    next_run_id: AtomicU64,
    shutdown_flag: Arc<AtomicBool>,
    pub ui_version: Arc<AtomicU64>,
}

impl SessionManager {
    pub fn new() -> Self {
        cleanup_stale_runtime_dirs();
        let sessions: Arc<Mutex<HashMap<String, Arc<LiveTerminalSession>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let exited_ids = Arc::new(Mutex::new(Vec::new()));
        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let ui_version = Arc::new(AtomicU64::new(1));

        // Single shared background watcher thread (replaces N per-session watcher threads):
        // handles git branch sync, foreground agent detection (true tcgetpgrp / Toolhelp32),
        // and Layer-3 Running -> Attention/Idle decay.
        let sessions_w = Arc::clone(&sessions);
        let shutdown_w = Arc::clone(&shutdown_flag);
        let ui_ver_w = Arc::clone(&ui_version);
        let _ = std::thread::Builder::new()
            .name("breso-watcher".to_string())
            .spawn(move || loop {
                std::thread::sleep(Duration::from_millis(900));
                if shutdown_w.load(Ordering::Acquire) {
                    break;
                }
                let live_list: Vec<Arc<LiveTerminalSession>> = sessions_w
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .values()
                    .filter(|s| !s.closed.load(Ordering::Acquire) && s.is_live())
                    .cloned()
                    .collect();

                for sess in live_list {
                    let (cur_status, cur_cwd, cur_branch, is_ssh) = {
                        let info = sess.info.lock().unwrap_or_else(|e| e.into_inner());
                        (
                            info.status.clone(),
                            info.cwd.clone(),
                            info.git_branch.clone(),
                            info.target.is_ssh(),
                        )
                    };

                    // 1) Pure local .git/HEAD branch refresh (remote SSH branches refresh on-demand)
                    if !is_ssh {
                        let fresh_branch = read_git_branch(&cur_cwd);
                        if fresh_branch != cur_branch {
                            sess.info
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .git_branch = fresh_branch;
                            ui_ver_w.fetch_add(1, Ordering::Release);
                        }
                    }

                    // 2) Layer 2: OS foreground process check for local bare Shell tabs
                    let primary_id = sess
                        .primary_agent_id
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    if !is_ssh && primary_id == "shell" {
                        let shell_pid = *sess.child_pid.lock().unwrap_or_else(|e| e.into_inner());
                        let agents = sess
                            .known_agents
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone();
                        let detected = {
                            let master_guard =
                                sess.master.lock().unwrap_or_else(|e| e.into_inner());
                            master_guard.as_deref().and_then(|m| {
                                platform::detect_foreground_agent(m, shell_pid, &agents)
                            })
                        };
                        if let Some((aid, aname)) = detected {
                            let mut info = sess.info.lock().unwrap_or_else(|e| e.into_inner());
                            if info.agent_id != aid {
                                info.agent_id = aid;
                                info.agent_name = aname;
                                ui_ver_w.fetch_add(1, Ordering::Release);
                            }
                        } else {
                            let mut info = sess.info.lock().unwrap_or_else(|e| e.into_inner());
                            if info.agent_id != "shell" {
                                info.agent_id = "shell".to_string();
                                info.agent_name = "Shell".to_string();
                                ui_ver_w.fetch_add(1, Ordering::Release);
                            }
                        }
                    }

                    // 3) Layer 3: Silence decay from Running -> Attention/Idle
                    // - No done hook (agy/Gemini/OpenCode/Shell): fast 2.4s silence decay.
                    // - Done hook WITHOUT working hook (Codex): Running was entered heuristically by
                    //   output (startup/resume/cancel/error/approval never fire `notify`), so decay
                    //   after 6.0s of silence to guarantee it NEVER gets permanently stuck in Running.
                    // - Both working + done hooks (Claude Code): generous 25s fail-safe ceiling if
                    //   the agent was Ctrl+C'd, crashed, or missed its Stop hook.
                    let uses_done_hook = sess.has_done_hook.load(Ordering::Acquire);
                    let uses_working_hook = sess.has_working_hook.load(Ordering::Acquire);
                    if cur_status == SessionStatus::Running {
                        let decay_threshold =
                            silence_decay_threshold(uses_working_hook, uses_done_hook);
                        let now = Instant::now();
                        let mut act = sess.activity.lock().unwrap_or_else(|e| e.into_inner());
                        let quiet_for = now.saturating_duration_since(act.last_substantive_output);
                        if quiet_for >= decay_threshold {
                            let (ran_for, user_initiated) = act.clear_running_with_origin();
                            drop(act);
                            let mut info = sess.info.lock().unwrap_or_else(|e| e.into_inner());
                            let is_agent = info.agent_id != "shell";
                            let next = if is_agent
                                && user_initiated
                                && ran_for.unwrap_or_default() >= Duration::from_secs(4)
                            {
                                SessionStatus::Attention
                            } else {
                                SessionStatus::Idle
                            };
                            info.status = next;
                            drop(info);
                            ui_ver_w.fetch_add(1, Ordering::Release);
                        }
                    }
                }
            });

        Self {
            sessions,
            exited_ids,
            next_run_id: AtomicU64::new(1),
            shutdown_flag,
            ui_version,
        }
    }

    pub fn bump_ui(&self) {
        self.ui_version.fetch_add(1, Ordering::Release);
    }

    /// Drains session IDs that naturally exited since the last check so callers can release
    /// associated per-session proxy routers cleanly.
    pub fn drain_exited_session_ids(&self) -> Vec<String> {
        let mut guard = self.exited_ids.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    }

    /// Ensure a stopped/historical persisted task has an `alacritty_terminal` view loaded with its saved ANSI snapshot.
    pub fn ensure_stopped_session(&self, task: &PersistedTask) -> Arc<LiveTerminalSession> {
        let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.get(&task.id) {
            return Arc::clone(existing);
        }
        let info = task.to_stopped_session_info();
        let pty_tx = Arc::new(Mutex::new(None));
        let dirty_gen = Arc::new(AtomicU64::new(1));
        let dirty_notify = Arc::new(Notify::new());
        let proxy = TermEventProxy {
            pty_tx: Arc::clone(&pty_tx),
            dirty_gen: Arc::clone(&dirty_gen),
            dirty_notify: Arc::clone(&dirty_notify),
        };
        let snapshot_opt = task_store::load_snapshot_text(&task.id);
        let (init_cols, init_rows) = snapshot_opt
            .as_deref()
            .map(estimate_snapshot_grid_dims)
            .unwrap_or((120, 40));
        let mut term = Term::new(
            TermConfig {
                scrolling_history: 4_000,
                ..TermConfig::default()
            },
            &GridSize {
                cols: init_cols,
                rows: init_rows,
            },
            proxy,
        );
        let mut artifacts = SessionArtifactTracker::default();
        if let Some(snapshot) = snapshot_opt {
            let mut proc: ansi::Processor = ansi::Processor::new();
            proc.advance(&mut term, snapshot.as_bytes());
            artifacts.ingest(snapshot.as_bytes(), &task.cwd);
        }
        let handle = Arc::new(LiveTerminalSession {
            info: Mutex::new(info),
            term: Arc::new(FairMutex::new(term)),
            dirty_gen,
            dirty_notify,
            pty_tx,
            master: Mutex::new(None),
            child: Mutex::new(None),
            process_guard: Mutex::new(None),
            run_id: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            has_working_hook: AtomicBool::new(false),
            has_done_hook: AtomicBool::new(false),
            primary_agent_id: Mutex::new(task.agent_id.clone()),
            primary_agent_name: Mutex::new(task.agent_name.clone()),
            known_agents: Mutex::new(Vec::new()),
            input_capture: Mutex::new(PromptInputCapture::default()),
            activity: Mutex::new(OutputActivityTracker::new(Instant::now())),
            last_cols: Mutex::new(init_cols),
            last_rows: Mutex::new(init_rows),
            runtime_dir: Mutex::new(None),
            child_pid: Mutex::new(None),
            session_started_at: AtomicU64::new(task.last_active_at),
            last_saved_snapshot_gen: AtomicU64::new(1),
            artifacts: Mutex::new(artifacts),
            output_seq: AtomicU64::new(0),
            output_ring: Mutex::new(OutputRingBuffer::new()),
            output_tx: broadcast::channel(256).0,
        });
        guard.insert(task.id.clone(), Arc::clone(&handle));
        handle
    }

    pub fn get(&self, session_id: &str) -> Option<Arc<LiveTerminalSession>> {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(session_id)
            .cloned()
    }

    pub fn list_infos(&self) -> HashMap<String, SessionInfo> {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(k, v)| (k.clone(), v.info_snapshot()))
            .collect()
    }

    pub fn spawn_or_restart(
        &self,
        req: SpawnSessionRequest,
        preserve_snapshot: bool,
    ) -> Result<Arc<LiveTerminalSession>, String> {
        self.spawn_inner(req, preserve_snapshot, true)
    }

    /// Spawns a standalone companion shell PTY that is NOT registered in the sidebar/attention session map.
    pub fn spawn_ephemeral(
        &self,
        req: SpawnSessionRequest,
    ) -> Result<Arc<LiveTerminalSession>, String> {
        self.spawn_inner(req, false, false)
    }

    fn spawn_inner(
        &self,
        req: SpawnSessionRequest,
        preserve_snapshot: bool,
        register_in_manager: bool,
    ) -> Result<Arc<LiveTerminalSession>, String> {
        let run_id = self.next_run_id.fetch_add(1, Ordering::Relaxed);
        let cols = req.cols.max(20);
        let rows = req.rows.max(6);
        let hook_ref = req
            .hook_endpoint
            .as_ref()
            .map(|(port, tok)| (*port, tok.as_str()));

        let prepared = prepare_shell_launch(&ShellLaunchParams {
            shell: &req.shell,
            session_id: &req.session_id,
            run_id,
            cwd: &req.cwd,
            target: &req.target,
            proxy_mode: &req.proxy_mode,
            local_proxy_port: req.local_proxy_port,
            no_proxy_rules: &req.no_proxy_rules,
            ca_cert_path: req.ca_cert_path.as_deref(),
            agent: &req.agent,
            override_args: req.override_args.as_deref(),
            initial_command: req.initial_command.as_deref(),
            hook_endpoint: hook_ref,
        })?;

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: rows as u16,
                cols: cols as u16,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| {
                if let Some(ref d) = prepared.runtime_dir {
                    let _ = fs::remove_dir_all(d);
                }
                format!("Failed to open PTY: {e}")
            })?;

        let child = pair.slave.spawn_command(prepared.cmd).map_err(|e| {
            if let Some(ref d) = prepared.runtime_dir {
                let _ = fs::remove_dir_all(d);
            }
            format!("Failed to spawn terminal process: {e}")
        })?;
        let child_pid = child.process_id();
        let process_guard = ProcessGuard::attach(child_pid);
        drop(pair.slave);

        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("Failed to clone PTY reader: {e}"))?;
        let writer_box = pair
            .master
            .take_writer()
            .map_err(|e| format!("Failed to acquire PTY writer: {e}"))?;

        // Dedicated non-blocking writer thread for this run (prevents term.lock() <-> PTY pipe deadlock)
        let (pty_tx, pty_rx) = mpsc::sync_channel::<Vec<u8>>(512);
        let sid_writer = req.session_id.clone();
        let _ = std::thread::Builder::new()
            .name(format!(
                "breso-wr-{}",
                &sid_writer[..sid_writer.len().min(8)]
            ))
            .spawn(move || {
                let mut writer = writer_box;
                while let Ok(chunk) = pty_rx.recv() {
                    if writer.write_all(&chunk).is_err() {
                        break;
                    }
                    let _ = writer.flush();
                }
            });

        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let initial_branch = if req.target.is_ssh() {
            None
        } else {
            read_git_branch(&req.cwd)
        };

        let info = SessionInfo {
            id: req.session_id.clone(),
            project_id: req.project_id.clone(),
            agent_id: req.agent.id.clone(),
            agent_name: req.agent.name.clone(),
            title: req.title.clone(),
            custom_title: req.custom_title,
            cwd: req.cwd.clone(),
            target: req.target.clone(),
            worktree_path: req.worktree_path.clone(),
            worktree_branch: req.worktree_branch.clone(),
            git_branch: initial_branch,
            runtime: RuntimeKind::BuiltinPty,
            status: SessionStatus::Idle,
            is_live: true,
            proxy_mode: req.proxy_mode.clone(),
            local_proxy_port: req.local_proxy_port,
            router_wired: prepared.router_wired,
            created_at: now_secs,
        };

        let has_working_hook = prepared.hooks_wired_working;
        let has_done_hook = prepared.hooks_wired_done;

        let mut detached_old: Option<DetachedProcess> = None;
        let session = {
            let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            if register_in_manager && guard.contains_key(&req.session_id) {
                let existing = guard.get(&req.session_id).cloned().unwrap();
                // Swap out old process handles under lock, then terminate asynchronously AFTER releasing `sessions` lock
                detached_old = Some(existing.detach_process());
                existing.closed.store(false, Ordering::Release);
                existing.run_id.store(run_id, Ordering::Release);
                existing
                    .session_started_at
                    .store(now_secs.saturating_sub(2), Ordering::Release);
                existing
                    .has_working_hook
                    .store(has_working_hook, Ordering::Release);
                existing
                    .has_done_hook
                    .store(has_done_hook, Ordering::Release);
                *existing
                    .primary_agent_id
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = req.agent.id.clone();
                *existing
                    .primary_agent_name
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = req.agent.name.clone();
                *existing
                    .known_agents
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = req.all_agents.clone();
                *existing.info.lock().unwrap_or_else(|e| e.into_inner()) = info;
                *existing.pty_tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(pty_tx);
                *existing.master.lock().unwrap_or_else(|e| e.into_inner()) = Some(pair.master);
                *existing.child.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
                *existing
                    .process_guard
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(process_guard);
                *existing
                    .runtime_dir
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = prepared.runtime_dir;
                *existing.child_pid.lock().unwrap_or_else(|e| e.into_inner()) = child_pid;
                *existing.activity.lock().unwrap_or_else(|e| e.into_inner()) =
                    OutputActivityTracker::new(Instant::now());
                if !preserve_snapshot {
                    let mut t = existing.term.lock();
                    t.clear_screen(ansi::ClearMode::All);
                    t.clear_screen(ansi::ClearMode::Saved);
                } else {
                    let mut t = existing.term.lock();
                    let mut proc: ansi::Processor = ansi::Processor::new();
                    proc.advance(
                        &mut *t,
                        "\r\n\x1b[2m─── Session resumed ───\x1b[0m\r\n".as_bytes(),
                    );
                }
                existing.resize(cols, rows);
                existing
            } else {
                let tx_arc = Arc::new(Mutex::new(Some(pty_tx)));
                let dirty_gen = Arc::new(AtomicU64::new(1));
                let dirty_notify = Arc::new(Notify::new());
                let proxy = TermEventProxy {
                    pty_tx: Arc::clone(&tx_arc),
                    dirty_gen: Arc::clone(&dirty_gen),
                    dirty_notify: Arc::clone(&dirty_notify),
                };
                let mut term = Term::new(
                    TermConfig {
                        scrolling_history: 10_000,
                        ..TermConfig::default()
                    },
                    &GridSize { cols, rows },
                    proxy,
                );
                term.is_focused = true;
                let s = Arc::new(LiveTerminalSession {
                    info: Mutex::new(info),
                    term: Arc::new(FairMutex::new(term)),
                    dirty_gen,
                    dirty_notify,
                    pty_tx: tx_arc,
                    master: Mutex::new(Some(pair.master)),
                    child: Mutex::new(Some(child)),
                    process_guard: Mutex::new(Some(process_guard)),
                    run_id: AtomicU64::new(run_id),
                    closed: AtomicBool::new(false),
                    has_working_hook: AtomicBool::new(has_working_hook),
                    has_done_hook: AtomicBool::new(has_done_hook),
                    primary_agent_id: Mutex::new(req.agent.id.clone()),
                    primary_agent_name: Mutex::new(req.agent.name.clone()),
                    known_agents: Mutex::new(req.all_agents),
                    input_capture: Mutex::new(PromptInputCapture::default()),
                    activity: Mutex::new(OutputActivityTracker::new(Instant::now())),
                    last_cols: Mutex::new(cols),
                    last_rows: Mutex::new(rows),
                    runtime_dir: Mutex::new(prepared.runtime_dir),
                    child_pid: Mutex::new(child_pid),
                    session_started_at: AtomicU64::new(now_secs.saturating_sub(2)),
                    last_saved_snapshot_gen: AtomicU64::new(0),
                    artifacts: Mutex::new(SessionArtifactTracker::default()),
                    output_seq: AtomicU64::new(0),
                    output_ring: Mutex::new(OutputRingBuffer::new()),
                    output_tx: broadcast::channel(256).0,
                });
                if register_in_manager {
                    guard.insert(req.session_id.clone(), Arc::clone(&s));
                }
                s
            }
        };

        if let Some(old) = detached_old {
            std::thread::spawn(move || old.terminate_now());
        }

        // Background PTY reader: feeds alacritty_terminal directly and drains until EOF
        // (essential on Windows ConPTY so ClosePseudoConsole never blocks!)
        let session_for_reader = Arc::clone(&session);
        let ui_ver_reader = Arc::clone(&self.ui_version);
        let exited_ids_reader = Arc::clone(&self.exited_ids);
        let sid_reader = req.session_id.clone();
        std::thread::Builder::new()
            .name(format!(
                "breso-pty-{}",
                &sid_reader[..sid_reader.len().min(8)]
            ))
            .spawn(move || {
                let mut reader = reader;
                let mut processor: ansi::Processor = ansi::Processor::new();
                let mut buf = [0u8; 32 * 1024];
                let mut osc_status_carry = Vec::new();
                let mut osc7_carry = Vec::new();
                let mut osc_title_carry = Vec::new();
                let mut bel_state = BelOscState::default();

                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if session_for_reader.run_id.load(Ordering::Acquire) != run_id {
                                // Keep draining silently until EOF so ConPTY ClosePseudoConsole never deadlocks
                                continue;
                            }
                            let slice = &buf[..n];
                            {
                                let mut t = session_for_reader.term.lock();
                                processor.advance(&mut *t, slice);
                            }
                            session_for_reader.publish_remote_output(slice);
                            session_for_reader.mark_dirty();

                            // Real-time structured link & file extraction (cached stat/canonicalize)
                            let cur_cwd_for_art = session_for_reader
                                .info
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .cwd
                                .clone();
                            if session_for_reader
                                .artifacts
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .ingest(slice, &cur_cwd_for_art)
                            {
                                ui_ver_reader.fetch_add(1, Ordering::Release);
                            }

                            // Layer 1: Native OSC 7501 / OSC 9;4 deterministic status
                            for sig in extract_osc_status(&mut osc_status_carry, slice) {
                                apply_deterministic_status(
                                    &session_for_reader,
                                    &ui_ver_reader,
                                    sig,
                                );
                            }

                            let saw_real_bel = bel_state.scan_for_bel(slice);

                            // Real-time OSC 7 cwd & git branch tracking
                            if let Some(new_cwd) = extract_osc7_cwd(&mut osc7_carry, slice) {
                                let new_branch = read_git_branch(&new_cwd);
                                let changed = {
                                    let mut info = session_for_reader
                                        .info
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner());
                                    if info.cwd != new_cwd || info.git_branch != new_branch {
                                        info.cwd = new_cwd.clone();
                                        info.git_branch = new_branch;
                                        true
                                    } else {
                                        false
                                    }
                                };
                                if changed {
                                    task_store::update_task_cwd(&sid_reader, &new_cwd);
                                    ui_ver_reader.fetch_add(1, Ordering::Release);
                                }
                            }

                            // ANSI-safe OSC 0/2 title extraction
                            if let Some(raw_title) = extract_osc_title(&mut osc_title_carry, slice)
                            {
                                if let Some(clean) = sanitize_auto_title(&raw_title) {
                                    let updated = {
                                        let mut info = session_for_reader
                                            .info
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner());
                                        if !info.custom_title && info.title != clean {
                                            info.title = clean.clone();
                                            true
                                        } else {
                                            false
                                        }
                                    };
                                    if updated {
                                        task_store::update_task_title(&sid_reader, &clean, false);
                                        ui_ver_reader.fetch_add(1, Ordering::Release);
                                    }
                                }
                            }

                            // Layer 3: Noise-filtered activity fallback when no working hook covers this agent
                            let uses_working_hook =
                                session_for_reader.has_working_hook.load(Ordering::Acquire);
                            let now = Instant::now();
                            if !uses_working_hook {
                                let active = session_for_reader
                                    .activity
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .note_output(slice, now);
                                if active {
                                    let mut info = session_for_reader
                                        .info
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner());
                                    if info.status != SessionStatus::Running {
                                        info.status = SessionStatus::Running;
                                        ui_ver_reader.fetch_add(1, Ordering::Release);
                                    }
                                }
                            } else {
                                session_for_reader
                                    .activity
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .touch_visible_output(slice, now);
                            }
                            if saw_real_bel {
                                let user_initiated = session_for_reader
                                    .activity
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .running_was_user_initiated();
                                let mut info = session_for_reader
                                    .info
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner());
                                if info.status == SessionStatus::Running
                                    && info.agent_id != "shell"
                                    && user_initiated
                                {
                                    info.status = SessionStatus::Attention;
                                    ui_ver_reader.fetch_add(1, Ordering::Release);
                                }
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }

                // Clean natural exit: save final snapshot, reap child, release temp dir, notify proxy cleanup
                if session_for_reader.run_id.load(Ordering::Acquire) == run_id
                    && !session_for_reader.closed.load(Ordering::Acquire)
                {
                    let snap = session_for_reader.serialize_ansi_snapshot(200);
                    if !snap.trim().is_empty() {
                        let _ = task_store::save_clean_snapshot(&sid_reader, &snap);
                    }
                    if let Some(mut child) = session_for_reader
                        .child
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take()
                    {
                        let _ = child.try_wait();
                    }
                    session_for_reader
                        .pty_tx
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take();
                    session_for_reader
                        .process_guard
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take();
                    if let Some(dir) = session_for_reader
                        .runtime_dir
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take()
                    {
                        let _ = fs::remove_dir_all(dir);
                    }
                    let mut info = session_for_reader
                        .info
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    info.status = SessionStatus::Exited;
                    info.is_live = false;
                    drop(info);
                    exited_ids_reader
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(sid_reader);
                    ui_ver_reader.fetch_add(1, Ordering::Release);
                }
            })
            .map_err(|e| format!("Failed to spawn PTY reader thread: {e}"))?;

        self.bump_ui();
        Ok(session)
    }

    pub fn handle_hook_status(
        &self,
        session_id: &str,
        run_id: Option<u64>,
        signal: DeterministicStatus,
    ) {
        let Some(sess) = self.get(session_id) else {
            return;
        };
        if let Some(rid) = run_id {
            if sess.run_id.load(Ordering::Acquire) != rid {
                return;
            }
        }
        apply_deterministic_status(&sess, &self.ui_version, signal);
    }

    pub fn clear_attention(&self, session_id: &str) {
        if let Some(sess) = self.get(session_id) {
            let mut info = sess.info.lock().unwrap_or_else(|e| e.into_inner());
            if info.status == SessionStatus::Attention {
                info.status = SessionStatus::Idle;
                drop(info);
                self.bump_ui();
            }
        }
    }

    pub fn rename(&self, session_id: &str, title: String) {
        if let Some(sess) = self.get(session_id) {
            let mut info = sess.info.lock().unwrap_or_else(|e| e.into_inner());
            info.title = title;
            info.custom_title = true;
            drop(info);
            self.bump_ui();
        }
    }

    pub fn update_proxy_mode(
        &self,
        session_id: &str,
        proxy_mode: ProxyMode,
        local_proxy_port: Option<u16>,
    ) {
        if let Some(sess) = self.get(session_id) {
            let mut info = sess.info.lock().unwrap_or_else(|e| e.into_inner());
            info.proxy_mode = proxy_mode;
            if let Some(p) = local_proxy_port {
                info.local_proxy_port = Some(p);
            }
            drop(info);
            self.bump_ui();
        }
    }

    pub fn update_git_branch(&self, session_id: &str, branch: Option<String>) {
        if let Some(sess) = self.get(session_id) {
            let mut info = sess.info.lock().unwrap_or_else(|e| e.into_inner());
            if info.git_branch != branch {
                info.git_branch = branch;
                drop(info);
                self.bump_ui();
            }
        }
    }

    pub fn move_to_project(&self, session_id: &str, target_project_id: &str) {
        if let Some(sess) = self.get(session_id) {
            sess.info
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .project_id = target_project_id.to_string();
            self.bump_ui();
        }
    }

    pub fn close_session(&self, session_id: &str) {
        if let Some(sess) = self
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(session_id)
        {
            sess.terminate_process_async();
            self.bump_ui();
        }
    }

    /// Periodically persists clean ANSI snapshots ONLY for live sessions whose content changed
    /// since the previous save (eliminates idle disk churn and Windows rename lock conflicts).
    pub fn snapshot_live_sessions(&self) {
        let live: Vec<(String, Arc<LiveTerminalSession>)> = self
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, s)| s.is_live())
            .map(|(k, v)| (k.clone(), Arc::clone(v)))
            .collect();
        for (sid, sess) in live {
            let cur_gen = sess.dirty_gen.load(Ordering::Acquire);
            let prev_gen = sess.last_saved_snapshot_gen.load(Ordering::Acquire);
            if cur_gen == prev_gen {
                continue;
            }
            let snap = sess.serialize_ansi_snapshot(200);
            if !snap.trim().is_empty() && task_store::save_clean_snapshot(&sid, &snap).is_ok() {
                sess.last_saved_snapshot_gen
                    .store(cur_gen, Ordering::Release);
            }
        }
    }

    pub fn save_all_snapshots_and_shutdown(&self) {
        self.shutdown_flag.store(true, Ordering::Release);
        let all: Vec<(String, Arc<LiveTerminalSession>)> = self
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .collect();
        for (sid, sess) in all {
            if sess.is_live() {
                let snap = sess.serialize_ansi_snapshot(200);
                if !snap.trim().is_empty() {
                    let _ = task_store::save_clean_snapshot(&sid, &snap);
                }
            }
            sess.terminate_process();
        }
    }
}

fn silence_decay_threshold(uses_working_hook: bool, uses_done_hook: bool) -> Duration {
    match (uses_working_hook, uses_done_hook) {
        (false, false) => Duration::from_millis(2400),
        // Asymmetric hook (e.g. Codex: heuristic output enters Running, notify only fires on turn-complete)
        (false, true) => Duration::from_secs(6),
        // Symmetric hooks (e.g. Claude Code): conservative fail-safe if Ctrl+C/crash skips Stop hook
        (true, true) => Duration::from_secs(25),
        (true, false) => Duration::from_millis(2400),
    }
}

fn apply_deterministic_status(
    sess: &LiveTerminalSession,
    ui_version: &Arc<AtomicU64>,
    signal: DeterministicStatus,
) {
    let uses_done_hook = sess.has_done_hook.load(Ordering::Acquire);
    let (prev_status, is_agent) = {
        let info = sess.info.lock().unwrap_or_else(|e| e.into_inner());
        (info.status.clone(), info.agent_id != "shell")
    };
    let next = match signal {
        DeterministicStatus::Working => {
            sess.activity
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .note_running_external(Instant::now());
            SessionStatus::Running
        }
        DeterministicStatus::Attention => {
            sess.activity
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_running();
            if is_agent {
                SessionStatus::Attention
            } else {
                SessionStatus::Idle
            }
        }
        DeterministicStatus::Done => {
            let (_, user_initiated) = sess
                .activity
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_running_with_origin();
            // Prevent stray `OSC 9;4;0` (clear progress bar) emitted at startup, on idle prompts,
            // or in bare shells from falsely promoting a session to `Attention`.
            if is_agent
                && prev_status == SessionStatus::Running
                && (uses_done_hook || user_initiated)
            {
                SessionStatus::Attention
            } else {
                SessionStatus::Idle
            }
        }
        DeterministicStatus::Idle => {
            sess.activity
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_running();
            SessionStatus::Idle
        }
    };
    let mut info = sess.info.lock().unwrap_or_else(|e| e.into_inner());
    if info.status != next {
        info.status = next;
        drop(info);
        ui_version.fetch_add(1, Ordering::Release);
    }
}

fn is_decorative_box_line(trimmed: &str) -> bool {
    if trimmed.is_empty() {
        return false;
    }
    trimmed.chars().all(|c| {
        matches!(
            c,
            '─' | '━'
                | '═'
                | '╌'
                | '╍'
                | '┄'
                | '┅'
                | '╭'
                | '╮'
                | '╰'
                | '╯'
                | '┌'
                | '┐'
                | '└'
                | '┘'
                | '├'
                | '┤'
                | '┬'
                | '┴'
                | '┼'
                | '┃'
                | '│'
                | '║'
                | '-'
                | '='
                | '_'
                | ' '
        )
    })
}

fn is_transient_spinner_only(trimmed: &str) -> bool {
    let chars: Vec<char> = trimmed.chars().collect();
    !chars.is_empty()
        && chars.len() <= 2
        && chars.iter().all(|&c| {
            matches!(
                c,
                '⠋' | '⠙'
                    | '⠹'
                    | '⠸'
                    | '⠼'
                    | '⠴'
                    | '⠦'
                    | '⠧'
                    | '⠇'
                    | '⠏'
                    | '◐'
                    | '◓'
                    | '◑'
                    | '◒'
                    | '·'
                    | '•'
            )
        })
}

fn is_cli_tui_chrome_line(trimmed: &str) -> bool {
    if matches!(
        trimmed,
        "❯" | "›" | ">" | "➜" | "$" | "%" | "⏎" | "Esc to cancel" | "esc to cancel"
    ) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    let noisy_markers = [
        "? for shortcuts",
        "shift+tab to cycle",
        "esc to interrupt",
        "ctrl+c to interrupt",
        "ctrl+d to exit",
        "ctrl+o to expand",
        "ctrl+r to ",
        "bypass permissions on",
        "auto-accept edits",
        "accept edits on",
        "plan mode on",
        "context left",
        "type a message",
        "send a message",
        "enter to send",
        "⏎ send",
        "press enter to send",
        "for more commands",
    ];
    if noisy_markers.iter().any(|m| lower.contains(m)) {
        return true;
    }
    // Single status-bar row combining token/cost/model counters with separators (`·` / `|`)
    if trimmed.len() <= 120
        && (lower.contains("tokens") || lower.contains("context"))
        && (trimmed.contains(" · ") || trimmed.contains(" | "))
        && (lower.contains('%') || lower.contains("ctx") || lower.contains("cost"))
    {
        return true;
    }
    false
}

/// Strips TUI frame borders, CLI footer/shortcut chrome, repeated blank runs, and spinner-only noise
/// so narrow phone screens and IM Bot cards show clean, scannable prose, lists, diffs, and commands.
pub fn extract_clean_reader_lines(plain_lines: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(plain_lines.len());
    let mut prev_blank = true;
    for raw in plain_lines {
        let mut s = raw.trim_end();
        let trimmed = s.trim();
        if trimmed.is_empty() {
            if !prev_blank {
                out.push(String::new());
                prev_blank = true;
            }
            continue;
        }
        if is_decorative_box_line(trimmed)
            || is_transient_spinner_only(trimmed)
            || is_cli_tui_chrome_line(trimmed)
        {
            continue;
        }
        // Unwrap box-drawn left/right vertical borders (`│ content │`)
        if let Some(rest) = trimmed
            .strip_prefix('│')
            .or_else(|| trimmed.strip_prefix('┃'))
        {
            s = rest.trim_end();
            if let Some(inner) = s.strip_suffix('│').or_else(|| s.strip_suffix('┃')) {
                s = inner.trim();
            } else {
                s = s.trim_start();
            }
            if s.is_empty() || is_decorative_box_line(s) || is_cli_tui_chrome_line(s) {
                continue;
            }
        }
        out.push(s.to_string());
        prev_blank = false;
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    // Trim common uniform 2-space TUI gutter indentation when every non-empty line shares it
    let min_indent = out
        .iter()
        .filter(|l| !l.is_empty())
        .map(|l| l.bytes().take_while(|&b| b == b' ').count())
        .min()
        .unwrap_or(0);
    if min_indent >= 2 {
        for l in &mut out {
            if l.len() >= min_indent {
                l.drain(..min_indent);
            }
        }
    }
    out
}

/// Extracts only the newly generated lines from `after` compared against a pre-prompt `before`
/// screen snapshot so IM Bot conversational auto-replies avoid dumping stale history.
pub fn extract_new_turn_lines(before: &[String], after: &[String]) -> Vec<String> {
    if after.is_empty() {
        return Vec::new();
    }
    if before.is_empty() {
        let start = after.len().saturating_sub(24);
        return after[start..].to_vec();
    }
    // 1) Look for the last non-empty anchor line from `before` still present in `after`
    if let Some(anchor) = before.iter().rev().find(|l| !l.trim().is_empty()) {
        if let Some(pos) = after.iter().rposition(|l| l == anchor) {
            let tail = &after[pos + 1..];
            let trimmed: Vec<String> = tail
                .iter()
                .skip_while(|l| l.trim().is_empty())
                .cloned()
                .collect();
            if !trimmed.is_empty() {
                return trimmed;
            }
        }
    }
    // 2) Fallback: longest common prefix length
    let common = before
        .iter()
        .zip(after.iter())
        .take_while(|(a, b)| a == b)
        .count();
    if common > 0 && common < after.len() {
        let trimmed: Vec<String> = after[common..]
            .iter()
            .skip_while(|l| l.trim().is_empty())
            .cloned()
            .collect();
        if !trimmed.is_empty() {
            return trimmed;
        }
    }
    let start = after.len().saturating_sub(24);
    after[start..].to_vec()
}

/// Inspects the bottom visible terminal lines for interactive CLI confirmation / numbered menus
/// so Mobile PWA & IM Bots can surface 1-tap contextual approval buttons automatically.
pub fn detect_remote_prompt_actions(plain_lines: &[String]) -> Vec<RemoteQuickAction> {
    let tail_start = plain_lines.len().saturating_sub(14);
    let tail = &plain_lines[tail_start..];
    let joined = tail.join("\n");
    let lower = joined.to_ascii_lowercase();

    let mut actions: Vec<RemoteQuickAction> = Vec::new();

    // 1. Numbered interactive choice menus (e.g. Claude Code / Codex / Gemini CLI approvals)
    let mut numbered: Vec<(u8, String)> = Vec::new();
    for line in tail {
        let clean = line
            .trim()
            .trim_start_matches(['│', '┃', '❯', '›', '>', '•', '●', ' '])
            .trim_end_matches(['│', '┃', ' ']);
        for n in 1u8..=4u8 {
            let prefix_dot = format!("{n}. ");
            let prefix_paren = format!("{n}) ");
            if let Some(rest) = clean
                .strip_prefix(&prefix_dot)
                .or_else(|| clean.strip_prefix(&prefix_paren))
            {
                let label_text: String = rest.trim().chars().take(26).collect();
                if !label_text.is_empty() && !numbered.iter().any(|(x, _)| *x == n) {
                    numbered.push((n, label_text));
                }
            }
        }
    }
    if numbered.len() >= 2 {
        numbered.sort_by_key(|(n, _)| *n);
        for (n, txt) in numbered.into_iter().take(4) {
            let style = if n == 1 {
                "primary"
            } else if txt.to_ascii_lowercase().starts_with("no")
                || txt.to_ascii_lowercase().contains("deny")
                || txt.to_ascii_lowercase().contains("cancel")
            {
                "danger"
            } else {
                "neutral"
            };
            actions.push(RemoteQuickAction {
                label: format!("{n}. {txt}"),
                key: n.to_string(),
                style,
            });
        }
    } else if lower.contains("[y/n]")
        || lower.contains("(y/n)")
        || lower.contains("[yes/no]")
        || (lower.contains("allow") && lower.contains("deny"))
        || (lower.contains("approve") && lower.contains("reject"))
    {
        actions.push(RemoteQuickAction {
            label: "Yes ⏎".to_string(),
            key: "yes".to_string(),
            style: "primary",
        });
        actions.push(RemoteQuickAction {
            label: "No ⏎".to_string(),
            key: "no".to_string(),
            style: "danger",
        });
    } else if lower.contains("press enter") || lower.contains("hit enter") {
        actions.push(RemoteQuickAction {
            label: "Enter ⏎".to_string(),
            key: "enter".to_string(),
            style: "primary",
        });
    }

    if !actions.is_empty()
        && (lower.contains("esc to cancel") || lower.contains("esc to interrupt"))
        && !actions.iter().any(|a| a.key == "esc")
    {
        actions.push(RemoteQuickAction {
            label: "Esc".to_string(),
            key: "esc".to_string(),
            style: "neutral",
        });
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_colored_terminal_grid_to_ansi_snapshot_with_bg_and_flags() {
        let pty_tx = Arc::new(Mutex::new(None));
        let dirty = Arc::new(AtomicU64::new(1));
        let notify = Arc::new(Notify::new());
        let proxy = TermEventProxy {
            pty_tx: Arc::clone(&pty_tx),
            dirty_gen: Arc::clone(&dirty),
            dirty_notify: Arc::clone(&notify),
        };
        let mut term = Term::new(
            TermConfig::default(),
            &GridSize { cols: 40, rows: 10 },
            proxy,
        );
        let mut proc: ansi::Processor = ansi::Processor::new();
        proc.advance(&mut term, b"\x1b[1;4;32;44mBreso\x1b[0m ready\r\nline 2");

        let sess = LiveTerminalSession {
            info: Mutex::new(
                PersistedTask {
                    id: "snap-1".into(),
                    project_id: "p1".into(),
                    agent_id: "shell".into(),
                    agent_name: "Shell".into(),
                    title: "Shell".into(),
                    custom_title: false,
                    cwd: "/tmp".into(),
                    target: WorkspaceTarget::Local,
                    worktree_path: None,
                    worktree_branch: None,
                    proxy_mode: ProxyMode::Direct,
                    created_at: 1,
                    last_active_at: 1,
                }
                .to_stopped_session_info(),
            ),
            term: Arc::new(FairMutex::new(term)),
            dirty_gen: dirty,
            dirty_notify: notify,
            pty_tx,
            master: Mutex::new(None),
            child: Mutex::new(None),
            process_guard: Mutex::new(None),
            run_id: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            has_working_hook: AtomicBool::new(false),
            has_done_hook: AtomicBool::new(false),
            primary_agent_id: Mutex::new("shell".into()),
            primary_agent_name: Mutex::new("Shell".into()),
            known_agents: Mutex::new(Vec::new()),
            input_capture: Mutex::new(PromptInputCapture::default()),
            activity: Mutex::new(OutputActivityTracker::new(Instant::now())),
            last_cols: Mutex::new(40),
            last_rows: Mutex::new(10),
            runtime_dir: Mutex::new(None),
            child_pid: Mutex::new(None),
            session_started_at: AtomicU64::new(0),
            last_saved_snapshot_gen: AtomicU64::new(0),
            artifacts: Mutex::new(SessionArtifactTracker::default()),
            output_seq: AtomicU64::new(0),
            output_ring: Mutex::new(OutputRingBuffer::new()),
            output_tx: broadcast::channel(256).0,
        };

        let snap = sess.serialize_ansi_snapshot(100);
        assert!(snap.contains("Breso"));
        assert!(snap.contains("ready"));
        assert!(snap.contains("line 2"));
        assert!(snap.contains("\x1b[0;1;4;32;44m"));
    }

    #[test]
    fn pty_write_event_never_blocks_when_channel_is_full() {
        let (tx, _rx) = mpsc::sync_channel::<Vec<u8>>(1);
        tx.try_send(b"fill".to_vec()).unwrap();
        let proxy = TermEventProxy {
            pty_tx: Arc::new(Mutex::new(Some(tx))),
            dirty_gen: Arc::new(AtomicU64::new(0)),
            dirty_notify: Arc::new(Notify::new()),
        };
        // Must return immediately even when receiver is stalled and channel is full
        proxy.send_event(TermEvent::PtyWrite("\x1b[6n".to_string()));
    }

    fn make_test_session(
        agent_id: &str,
        status: SessionStatus,
        has_done_hook: bool,
    ) -> LiveTerminalSession {
        let pty_tx = Arc::new(Mutex::new(None));
        let dirty = Arc::new(AtomicU64::new(1));
        let notify = Arc::new(Notify::new());
        let proxy = TermEventProxy {
            pty_tx: Arc::clone(&pty_tx),
            dirty_gen: Arc::clone(&dirty),
            dirty_notify: Arc::clone(&notify),
        };
        let term = Term::new(
            TermConfig::default(),
            &GridSize { cols: 40, rows: 10 },
            proxy,
        );
        let mut info = PersistedTask {
            id: "t-1".into(),
            project_id: "p-1".into(),
            agent_id: agent_id.into(),
            agent_name: agent_id.into(),
            title: "Test".into(),
            custom_title: false,
            cwd: "/tmp".into(),
            target: WorkspaceTarget::Local,
            worktree_path: None,
            worktree_branch: None,
            proxy_mode: ProxyMode::InheritShell,
            created_at: 0,
            last_active_at: 0,
        }
        .to_stopped_session_info();
        info.status = status;
        info.is_live = true;
        LiveTerminalSession {
            info: Mutex::new(info),
            term: Arc::new(FairMutex::new(term)),
            dirty_gen: dirty,
            dirty_notify: notify,
            pty_tx,
            master: Mutex::new(None),
            child: Mutex::new(None),
            process_guard: Mutex::new(None),
            run_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            has_working_hook: AtomicBool::new(false),
            has_done_hook: AtomicBool::new(has_done_hook),
            primary_agent_id: Mutex::new(agent_id.into()),
            primary_agent_name: Mutex::new(agent_id.into()),
            known_agents: Mutex::new(Vec::new()),
            input_capture: Mutex::new(PromptInputCapture::default()),
            activity: Mutex::new(OutputActivityTracker::new(Instant::now())),
            last_cols: Mutex::new(40),
            last_rows: Mutex::new(10),
            runtime_dir: Mutex::new(None),
            child_pid: Mutex::new(None),
            session_started_at: AtomicU64::new(0),
            last_saved_snapshot_gen: AtomicU64::new(0),
            artifacts: Mutex::new(SessionArtifactTracker::default()),
            output_seq: AtomicU64::new(0),
            output_ring: Mutex::new(OutputRingBuffer::new()),
            output_tx: broadcast::channel(256).0,
        }
    }

    #[test]
    fn osc_progress_clear_on_idle_or_unprompted_session_never_triggers_attention() {
        let ui_ver = Arc::new(AtomicU64::new(0));

        // Idle agent receiving OSC 9;4;0 (Done) on startup/prompt stays Idle
        let idle_agent = make_test_session("agy", SessionStatus::Idle, false);
        apply_deterministic_status(&idle_agent, &ui_ver, DeterministicStatus::Done);
        assert_eq!(idle_agent.info_snapshot().status, SessionStatus::Idle);

        // Unprompted Running agent (e.g. startup progress bar) receiving Done stays Idle
        let replay_agent = make_test_session("agy", SessionStatus::Idle, false);
        apply_deterministic_status(&replay_agent, &ui_ver, DeterministicStatus::Working);
        assert_eq!(replay_agent.info_snapshot().status, SessionStatus::Running);
        apply_deterministic_status(&replay_agent, &ui_ver, DeterministicStatus::Done);
        assert_eq!(replay_agent.info_snapshot().status, SessionStatus::Idle);

        // Bare shell receiving Working -> Done or Attention stays Idle
        let shell = make_test_session("shell", SessionStatus::Idle, false);
        shell
            .activity
            .lock()
            .unwrap()
            .note_input("\r", Instant::now());
        apply_deterministic_status(&shell, &ui_ver, DeterministicStatus::Working);
        apply_deterministic_status(&shell, &ui_ver, DeterministicStatus::Done);
        assert_eq!(shell.info_snapshot().status, SessionStatus::Idle);

        // User-prompted agent receiving Working -> Done transitions to Attention
        let active_agent = make_test_session("agy", SessionStatus::Idle, false);
        active_agent
            .activity
            .lock()
            .unwrap()
            .note_input("\r", Instant::now());
        apply_deterministic_status(&active_agent, &ui_ver, DeterministicStatus::Working);
        apply_deterministic_status(&active_agent, &ui_ver, DeterministicStatus::Done);
        assert_eq!(
            active_agent.info_snapshot().status,
            SessionStatus::Attention
        );

        // Typing into an Attention session immediately clears Attention -> Idle
        active_agent.write_bytes(b"y");
        assert_eq!(active_agent.info_snapshot().status, SessionStatus::Idle);
    }

    #[test]
    fn silence_decay_always_bounds_asymmetric_codex_and_symmetric_claude_hooks() {
        assert_eq!(
            silence_decay_threshold(false, false),
            Duration::from_millis(2400)
        );
        // Codex: asymmetric (output enters Running, notify may not fire on cancel/error/redraw)
        assert_eq!(silence_decay_threshold(false, true), Duration::from_secs(6));
        // Claude: symmetric fail-safe ceiling if Stop hook is missed
        assert_eq!(silence_decay_threshold(true, true), Duration::from_secs(25));
    }

    #[test]
    fn remote_reader_and_prompt_action_detection_clean_tui_noise() {
        let raw = vec![
            "╭───────────────────────────────╮".to_string(),
            "│  Do you want to run cargo?    │".to_string(),
            "│  ❯ 1. Yes                     │".to_string(),
            "│    2. Yes, always allow       │".to_string(),
            "│    3. No, tell Claude what... │".to_string(),
            "╰───────────────────────────────╯".to_string(),
            "⠋".to_string(),
            "".to_string(),
            "".to_string(),
            "Esc to cancel".to_string(),
        ];
        let clean = extract_clean_reader_lines(&raw);
        assert!(clean.iter().all(|l| !l.contains('╭') && !l.contains('╰')));
        assert!(clean
            .iter()
            .any(|l| l.contains("Do you want to run cargo?")));
        assert!(!clean.iter().any(|l| l.trim() == "⠋"));

        let actions = detect_remote_prompt_actions(&raw);
        let keys: Vec<&str> = actions.iter().map(|a| a.key.as_str()).collect();
        assert!(keys.contains(&"1"));
        assert!(keys.contains(&"2"));
        assert!(keys.contains(&"3"));
        assert!(keys.contains(&"esc"));

        let yn = vec!["Apply migration to staging? [y/N]".to_string()];
        let yn_keys: Vec<String> = detect_remote_prompt_actions(&yn)
            .into_iter()
            .map(|a| a.key)
            .collect();
        assert_eq!(yn_keys, vec!["yes".to_string(), "no".to_string()]);

        // Chrome footer stripping & new-turn delta extraction
        let noisy = vec![
            "  Old previous answer".to_string(),
            "  ❯".to_string(),
            "  ? for shortcuts · shift+tab to cycle".to_string(),
            "  18% context left | 12k tokens".to_string(),
        ];
        let cleaned = extract_clean_reader_lines(&noisy);
        assert_eq!(cleaned, vec!["Old previous answer".to_string()]);

        let after = vec![
            "Old previous answer".to_string(),
            "".to_string(),
            "All 98 tests passed!".to_string(),
            "No warnings found.".to_string(),
        ];
        let delta = extract_new_turn_lines(&cleaned, &after);
        assert_eq!(
            delta,
            vec![
                "All 98 tests passed!".to_string(),
                "No warnings found.".to_string(),
            ]
        );
    }
}
