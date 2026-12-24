use crate::credential_guard;
use crate::hook_server::DeterministicStatus;
use crate::task_store;
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
enum AnsiInputState {
    #[default]
    Normal,
    Esc,
    Csi,
    Osc,
    OscEsc,
    StringSeq,
    StringSeqEsc,
    Ss3,
}

#[derive(Debug, Default)]
pub struct PromptInputCapture {
    state: AnsiInputState,
    buf: String,
    csi_params: String,
    suppress_line: bool,
}

impl PromptInputCapture {
    /// Starts ignoring input until the current line is submitted. Used after the terminal
    /// shows a password/API-key prompt so a redraw that hides the label cannot leak the input.
    pub fn suppress_current_line(&mut self) {
        self.suppress_line = true;
        self.buf.clear();
    }

    /// Feeds raw PTY input bytes/chars and returns a completed human-typed prompt line if
    /// Enter was pressed. All terminal escape sequences (DECRPM, OSC 10/11 color replies,
    /// cursor reports, mouse SGR, arrow keys, bracketed paste markers) are stripped cleanly.
    pub fn feed(&mut self, data: &str) -> Option<String> {
        let mut submitted: Option<String> = None;
        for ch in data.chars() {
            match self.state {
                AnsiInputState::Normal => match ch {
                    '\x1b' => {
                        self.state = AnsiInputState::Esc;
                    }
                    '\r' | '\n' => {
                        let suppressed = self.suppress_line;
                        self.suppress_line = false;
                        let line = std::mem::take(&mut self.buf);
                        if !suppressed && submitted.is_none() {
                            if let Some(summary) = summarize_prompt_to_title(&line) {
                                submitted = Some(summary);
                            }
                        }
                    }
                    '\x08' | '\x7f' => {
                        if !self.suppress_line {
                            self.buf.pop();
                        }
                    }
                    '\x03' => {
                        self.suppress_line = false;
                        self.buf.clear();
                    }
                    '\x15' => {
                        self.buf.clear();
                    }
                    c if !self.suppress_line && !c.is_control() && self.buf.len() < 200 => {
                        self.buf.push(c);
                    }
                    _ => {}
                },
                AnsiInputState::Esc => match ch {
                    '[' => {
                        self.csi_params.clear();
                        self.state = AnsiInputState::Csi;
                    }
                    ']' => {
                        self.state = AnsiInputState::Osc;
                    }
                    'O' => {
                        self.state = AnsiInputState::Ss3;
                    }
                    'P' | '_' | '^' | 'X' => {
                        self.state = AnsiInputState::StringSeq;
                    }
                    _ => {
                        self.state = AnsiInputState::Normal;
                    }
                },
                AnsiInputState::Csi => {
                    if ('@'..='~').contains(&ch) {
                        if matches!(ch, 'A' | 'B' | 'C' | 'D' | 'H' | 'F')
                            && self.csi_params.is_empty()
                        {
                            self.buf.clear();
                        }
                        self.csi_params.clear();
                        self.state = AnsiInputState::Normal;
                    } else if self.csi_params.len() < 32 {
                        self.csi_params.push(ch);
                    }
                }
                AnsiInputState::Osc => {
                    if ch == '\x07' {
                        self.state = AnsiInputState::Normal;
                    } else if ch == '\x1b' {
                        self.state = AnsiInputState::OscEsc;
                    }
                }
                AnsiInputState::OscEsc => {
                    if ch == '\\' || ch == '\x07' {
                        self.state = AnsiInputState::Normal;
                    } else if ch != '\x1b' {
                        self.state = AnsiInputState::Osc;
                    }
                }
                AnsiInputState::StringSeq => {
                    if ch == '\x1b' {
                        self.state = AnsiInputState::StringSeqEsc;
                    }
                }
                AnsiInputState::StringSeqEsc => {
                    if ch == '\\' {
                        self.state = AnsiInputState::Normal;
                    } else if ch != '\x1b' {
                        self.state = AnsiInputState::StringSeq;
                    }
                }
                AnsiInputState::Ss3 => {
                    if matches!(ch, 'A' | 'B' | 'C' | 'D') {
                        self.buf.clear();
                    }
                    self.state = AnsiInputState::Normal;
                }
            }
        }
        submitted
    }
}

/// Tracks substantive terminal output vs typing echo / resize redraw / control heartbeats
/// so the green "running" dot only lights up when an agent or command is genuinely working.
#[derive(Debug)]
pub struct OutputActivityTracker {
    started_at: Instant,
    pub last_substantive_output: Instant,
    last_typing_at: Option<Instant>,
    last_submit_at: Option<Instant>,
    last_resize_at: Option<Instant>,
    window_start: Instant,
    window_chunks: u32,
    window_visible_bytes: usize,
    running_since: Option<Instant>,
    pending_user_submit: bool,
    running_had_user_submit: bool,
    /// Survives heuristic silence decay during a deterministic (hook/OSC 7501) turn
    /// so a long pause mid-turn cannot swallow the eventual `TurnFinished` event.
    turn_user_initiated: bool,
    /// Set when the user sends Ctrl+C (`\x03`); cleared on next submit or turn completion
    /// so an aborted turn transitioning `Running -> Idle` does not emit `TurnFinished`.
    cancelled_by_user: bool,
}

impl OutputActivityTracker {
    pub fn new(now: Instant) -> Self {
        Self {
            started_at: now,
            last_substantive_output: now,
            last_typing_at: None,
            last_submit_at: None,
            last_resize_at: None,
            window_start: now,
            window_chunks: 0,
            window_visible_bytes: 0,
            running_since: None,
            pending_user_submit: false,
            running_had_user_submit: false,
            turn_user_initiated: false,
            cancelled_by_user: false,
        }
    }

    pub fn note_input(&mut self, data: &str, now: Instant) {
        if data == "\x03" {
            self.pending_user_submit = false;
            self.running_had_user_submit = false;
            self.turn_user_initiated = false;
            self.cancelled_by_user = true;
            return;
        }
        if data.contains('\r') || data.contains('\n') {
            self.last_submit_at = Some(now);
            self.last_typing_at = None;
            self.cancelled_by_user = false;
            if self.running_since.is_some() {
                self.running_had_user_submit = true;
                self.turn_user_initiated = true;
            } else {
                self.pending_user_submit = true;
            }
        } else if !data.starts_with('\x1b') {
            self.last_typing_at = Some(now);
        }
    }

    pub fn note_resize(&mut self, now: Instant) {
        self.last_resize_at = Some(now);
    }

    /// Returns `true` if this output chunk indicates active work (should enter/stay Running).
    pub fn note_output(&mut self, chunk: &[u8], now: Instant) -> bool {
        let visible = count_visible_bytes(chunk);
        if visible == 0 {
            return false;
        }

        if self
            .last_resize_at
            .map(|t| now.saturating_duration_since(t) < Duration::from_millis(380))
            .unwrap_or(false)
        {
            return false;
        }

        let is_typing_echo = self
            .last_typing_at
            .map(|t| now.saturating_duration_since(t) < Duration::from_millis(280))
            .unwrap_or(false)
            && visible < 48;
        if is_typing_echo {
            return false;
        }

        if self.running_since.is_some() {
            if visible >= 2 {
                self.last_substantive_output = now;
            }
            return true;
        }

        if self.last_submit_at.is_none()
            && now.saturating_duration_since(self.started_at) < Duration::from_millis(2500)
        {
            self.last_substantive_output = now;
            return false;
        }

        let recently_submitted = self
            .last_submit_at
            .map(|t| now.saturating_duration_since(t) < Duration::from_secs(15))
            .unwrap_or(false);

        if recently_submitted && visible >= 4 {
            self.last_substantive_output = now;
            self.running_since = Some(now);
            self.running_had_user_submit = self.pending_user_submit || recently_submitted;
            self.pending_user_submit = false;
            return true;
        }

        if now.saturating_duration_since(self.window_start) > Duration::from_secs(2) {
            self.window_start = now;
            self.window_chunks = 0;
            self.window_visible_bytes = 0;
        }
        self.window_chunks = self.window_chunks.saturating_add(1);
        self.window_visible_bytes = self.window_visible_bytes.saturating_add(visible);

        let is_working = (self.window_chunks >= 3 && self.window_visible_bytes >= 100)
            || self.window_visible_bytes >= 280;

        if is_working {
            self.last_substantive_output = now;
            self.running_since = Some(now);
            self.running_had_user_submit = self.pending_user_submit;
            self.pending_user_submit = false;
        }
        is_working
    }

    pub fn note_running_external(&mut self, now: Instant) {
        self.last_substantive_output = now;
        if self.running_since.is_none() {
            self.running_since = Some(now);
            self.running_had_user_submit = self.pending_user_submit;
            self.pending_user_submit = false;
        }
        if self.running_had_user_submit || self.pending_user_submit {
            self.turn_user_initiated = true;
        }
    }

    /// Refreshes `last_substantive_output` for hook-driven sessions when visible PTY output arrives,
    /// without heuristically promoting Idle sessions into Running.
    pub fn touch_visible_output(&mut self, chunk: &[u8], now: Instant) {
        if count_visible_bytes(chunk) > 0 {
            self.last_substantive_output = now;
        }
    }

    pub fn running_was_user_initiated(&self) -> bool {
        self.running_had_user_submit
    }

    /// Returns `(active_work_span, user_initiated)` so startup/resume replays and unprompted
    /// background noise decay cleanly back to `Idle` instead of falsely firing `Attention`.
    pub fn clear_running_with_origin(&mut self) -> (Option<Duration>, bool) {
        let user_initiated = self.running_had_user_submit;
        self.running_had_user_submit = false;
        let span = self.running_since.take().map(|started| {
            self.last_substantive_output
                .saturating_duration_since(started)
        });
        (span, user_initiated)
    }

    /// Returns actual active work span (last substantive output minus start time) so brief
    /// transient bursts transition back to Idle instead of falsely firing Attention.
    #[cfg(test)]
    pub fn clear_running(&mut self) -> Option<Duration> {
        self.clear_running_with_origin().0
    }

    /// Ends a deterministic lifecycle turn (`Done`, `Idle`, or `Attention`), returning
    /// `(active_work_span, running_user_initiated, turn_user_initiated, cancelled_by_user)`
    /// and clearing all turn flags.
    pub fn clear_deterministic_turn(&mut self) -> (Option<Duration>, bool, bool, bool) {
        let turn_user_initiated = self.turn_user_initiated;
        let cancelled = self.cancelled_by_user;
        self.turn_user_initiated = false;
        self.cancelled_by_user = false;
        let (span, running_user_initiated) = self.clear_running_with_origin();
        (span, running_user_initiated, turn_user_initiated, cancelled)
    }

    /// Wall-clock work span for OS foreground-process (`tcgetpgrp`) shell commands that may produce no output.
    #[allow(dead_code)]
    pub fn clear_running_wall(&mut self) -> Option<Duration> {
        self.running_had_user_submit = false;
        self.turn_user_initiated = false;
        self.cancelled_by_user = false;
        self.running_since.take().map(|started| started.elapsed())
    }

    #[allow(dead_code)]
    pub fn reset(&mut self, now: Instant) {
        self.last_substantive_output = now;
        self.last_typing_at = None;
        self.last_submit_at = None;
        self.window_start = now;
        self.window_chunks = 0;
        self.window_visible_bytes = 0;
        self.running_since = None;
        self.pending_user_submit = false;
        self.running_had_user_submit = false;
        self.turn_user_initiated = false;
        self.cancelled_by_user = false;
    }
}

/// Counts printable non-escape bytes in a raw PTY chunk, ignoring ANSI CSI/OSC sequences
/// and control characters so cursor blinks and title/cwd heartbeats count as 0.
fn count_visible_bytes(chunk: &[u8]) -> usize {
    #[derive(Clone, Copy)]
    enum St {
        Normal,
        Esc,
        Csi,
        Osc,
        OscEsc,
    }
    let mut st = St::Normal;
    let mut count = 0usize;
    for &b in chunk {
        match st {
            St::Normal => {
                if b == 0x1b {
                    st = St::Esc;
                } else if b >= 0x20 && b != 0x7f {
                    count += 1;
                }
            }
            St::Esc => match b {
                b'[' => st = St::Csi,
                b']' => st = St::Osc,
                _ => st = St::Normal,
            },
            St::Csi => {
                if (0x40..=0x7e).contains(&b) {
                    st = St::Normal;
                }
            }
            St::Osc => {
                if b == 0x07 {
                    st = St::Normal;
                } else if b == 0x1b {
                    st = St::OscEsc;
                }
            }
            St::OscEsc => {
                if b == b'\\' || b == 0x07 {
                    st = St::Normal;
                } else if b != 0x1b {
                    st = St::Osc;
                }
            }
        }
    }
    count
}

/// Stateful cross-chunk scanner distinguishing genuine standalone terminal BEL (`0x07`)
/// notifications from `0x07` terminators of OSC sequences split across PTY read boundaries.
#[derive(Debug, Default)]
pub struct BelOscState {
    in_esc: bool,
    in_osc: bool,
    in_osc_esc: bool,
}

impl BelOscState {
    pub fn scan_for_bel(&mut self, chunk: &[u8]) -> bool {
        let mut saw_standalone_bel = false;
        for &b in chunk {
            if self.in_osc {
                if self.in_osc_esc {
                    self.in_osc_esc = false;
                    if b == b'\\' || b == 0x07 {
                        self.in_osc = false;
                    } else if b == 0x1b {
                        self.in_osc_esc = true;
                    }
                } else if b == 0x07 {
                    self.in_osc = false;
                } else if b == 0x1b {
                    self.in_osc_esc = true;
                }
            } else if self.in_esc {
                self.in_esc = false;
                if b == b']' {
                    self.in_osc = true;
                }
            } else if b == 0x1b {
                self.in_esc = true;
            } else if b == 0x07 {
                saw_standalone_bel = true;
            }
        }
        saw_standalone_bel
    }
}

fn is_partial_prefix(tail: &[u8], prefixes: &[&[u8]]) -> bool {
    !tail.is_empty()
        && prefixes
            .iter()
            .any(|p| tail.len() < p.len() && p.starts_with(tail))
}

/// Capability reply for an OSC 7501 feature-detection query (`ESC ] 7501 ; ? ST`).
/// Pi, Antigravity CLI and OpenCode/OpenTUI only emit OSC 7501 program-status reports after
/// the terminal answers this query; Breso advertises every state/kind it can parse.
pub const OSC7501_CAPABILITY_REPLY: &[u8] =
    b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\";

/// Scans raw PTY output for OSC 7501 capability queries (`ESC ] 7501 ; ? ... BEL|ST`).
/// Handles queries split across chunks via `carry` and returns true when at least one
/// complete query was seen in this chunk. Report sequences (`state=...`) are not queries.
pub fn extract_osc7501_queries(carry: &mut Vec<u8>, chunk: &[u8]) -> bool {
    let mut combined = Vec::with_capacity(carry.len() + chunk.len());
    combined.extend_from_slice(carry);
    combined.extend_from_slice(chunk);
    carry.clear();

    const PREFIX: &[u8] = b"\x1b]7501;?";
    let mut found = false;
    let mut i = 0;
    while i < combined.len() {
        if combined[i] == 0x1b {
            let tail = &combined[i..];
            if tail.len() < PREFIX.len() {
                if PREFIX.starts_with(tail) {
                    carry.extend_from_slice(tail);
                    break;
                }
            } else if tail.starts_with(PREFIX) {
                let start = i + PREFIX.len();
                let mut j = start;
                let mut end = None;
                while j < combined.len() {
                    if combined[j] == 0x07 {
                        end = Some(j + 1);
                        break;
                    }
                    if combined[j] == 0x1b && combined.get(j + 1) == Some(&b'\\') {
                        end = Some(j + 2);
                        break;
                    }
                    j += 1;
                }
                if let Some(next_i) = end {
                    found = true;
                    i = next_i;
                    continue;
                } else {
                    if tail.len() < 512 {
                        carry.extend_from_slice(tail);
                    }
                    break;
                }
            }
        }
        i += 1;
    }
    found
}

/// Source protocol of a parsed terminal status sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OscStatusSource {
    /// Rich lifecycle protocol (`ESC ] 7501 ; state=...`).
    Osc7501,
    /// Progress-bar protocol (`ESC ] 9 ; 4 ; <code>`). Lower fidelity; must not override OSC 7501.
    Osc9_4,
}

/// Parses standard terminal status protocols from raw PTY output in order:
/// - OSC 7501 (`ESC ] 7501 ; state=working[:kind=permission...] BEL|ST`)
/// - OSC 9;4  (`ESC ] 9 ; 4 ; <state>[;<progress>] BEL|ST`)
pub fn extract_osc_status_events(
    carry: &mut Vec<u8>,
    chunk: &[u8],
) -> Vec<(DeterministicStatus, OscStatusSource)> {
    let mut combined = Vec::with_capacity(carry.len() + chunk.len());
    combined.extend_from_slice(carry);
    combined.extend_from_slice(chunk);
    carry.clear();

    const PREFIXES: &[&[u8]] = &[b"\x1b]7501;", b"\x1b]9;4;"];
    let mut events = Vec::new();
    let mut i = 0;
    while i < combined.len() {
        if combined[i] == 0x1b {
            let tail = &combined[i..];
            if is_partial_prefix(tail, PREFIXES) {
                carry.extend_from_slice(tail);
                break;
            }
            let is_7501 = tail.starts_with(b"\x1b]7501;");
            let is_9_4 = tail.starts_with(b"\x1b]9;4;");
            if is_7501 || is_9_4 {
                let prefix_len = if is_7501 { 7 } else { 6 };
                let start = i + prefix_len;
                let mut end = None;
                let mut j = start;
                while j < combined.len() {
                    if combined[j] == 0x07 {
                        end = Some((j, j + 1));
                        break;
                    }
                    if combined[j] == 0x1b && combined.get(j + 1) == Some(&b'\\') {
                        end = Some((j, j + 2));
                        break;
                    }
                    j += 1;
                }
                if let Some((text_end, next_i)) = end {
                    if let Ok(payload) = std::str::from_utf8(&combined[start..text_end]) {
                        if is_7501 {
                            if let Some(st) = parse_osc7501_payload(payload) {
                                events.push((st, OscStatusSource::Osc7501));
                            }
                        } else if let Some(st) = parse_osc9_4_payload(payload) {
                            events.push((st, OscStatusSource::Osc9_4));
                        }
                    }
                    i = next_i;
                    continue;
                } else {
                    if tail.len() < 512 {
                        carry.extend_from_slice(tail);
                    }
                    break;
                }
            }
        }
        i += 1;
    }
    events
}

#[allow(dead_code)]
pub fn extract_osc_status(carry: &mut Vec<u8>, chunk: &[u8]) -> Vec<DeterministicStatus> {
    extract_osc_status_events(carry, chunk)
        .into_iter()
        .map(|(st, _)| st)
        .collect()
}

fn parse_osc7501_payload(payload: &str) -> Option<DeterministicStatus> {
    for part in payload.split(':') {
        if let Some((k, v)) = part.split_once('=') {
            if k.trim().eq_ignore_ascii_case("state") {
                return DeterministicStatus::parse_event(v);
            }
        }
    }
    None
}

fn parse_osc9_4_payload(payload: &str) -> Option<DeterministicStatus> {
    let state_code = payload.split(';').next()?.trim();
    match state_code {
        "1" | "3" => Some(DeterministicStatus::Working),
        "2" | "4" => Some(DeterministicStatus::Attention),
        "0" => Some(DeterministicStatus::Done),
        _ => None,
    }
}

/// Extracts the latest OSC 7 `file://<host><path>` working directory update from PTY output.
pub fn extract_osc7_cwd(carry: &mut Vec<u8>, chunk: &[u8]) -> Option<String> {
    let mut combined = Vec::with_capacity(carry.len() + chunk.len());
    combined.extend_from_slice(carry);
    combined.extend_from_slice(chunk);
    carry.clear();

    const PREFIXES: &[&[u8]] = &[b"\x1b]7;"];
    let mut latest: Option<String> = None;
    let mut i = 0;
    while i < combined.len() {
        if combined[i] == 0x1b {
            let tail = &combined[i..];
            if is_partial_prefix(tail, PREFIXES) {
                carry.extend_from_slice(tail);
                break;
            }
            if tail.starts_with(b"\x1b]7;") {
                let start = i + 4;
                let mut end = None;
                let mut j = start;
                while j < combined.len() {
                    if combined[j] == 0x07 {
                        end = Some((j, j + 1));
                        break;
                    }
                    if combined[j] == 0x1b && combined.get(j + 1) == Some(&b'\\') {
                        end = Some((j, j + 2));
                        break;
                    }
                    j += 1;
                }
                if let Some((text_end, next_i)) = end {
                    if let Ok(raw) = std::str::from_utf8(&combined[start..text_end]) {
                        if let Some(path) = parse_osc7_uri(raw) {
                            latest = Some(path);
                        }
                    }
                    i = next_i;
                    continue;
                } else {
                    if tail.len() < 512 {
                        carry.extend_from_slice(tail);
                    }
                    break;
                }
            }
        }
        i += 1;
    }
    latest
}

fn parse_osc7_uri(uri: &str) -> Option<String> {
    crate::platform::normalize_file_uri_path(uri, cfg!(windows))
}

/// Extracts the latest OSC 0 or OSC 2 window title from terminal output bytes.
pub fn extract_osc_title(carry: &mut Vec<u8>, chunk: &[u8]) -> Option<String> {
    let mut combined = Vec::with_capacity(carry.len() + chunk.len());
    combined.extend_from_slice(carry);
    combined.extend_from_slice(chunk);
    carry.clear();

    const PREFIXES: &[&[u8]] = &[b"\x1b]0;", b"\x1b]2;"];
    let mut latest: Option<String> = None;
    let mut i = 0;
    while i < combined.len() {
        if combined[i] == 0x1b {
            let tail = &combined[i..];
            if is_partial_prefix(tail, PREFIXES) {
                carry.extend_from_slice(tail);
                break;
            }
            if tail.starts_with(b"\x1b]0;") || tail.starts_with(b"\x1b]2;") {
                let start = i + 4;
                let mut end = None;
                let mut j = start;
                while j < combined.len() {
                    if combined[j] == 0x07 {
                        end = Some((j, j + 1));
                        break;
                    }
                    if combined[j] == 0x1b && combined.get(j + 1) == Some(&b'\\') {
                        end = Some((j, j + 2));
                        break;
                    }
                    j += 1;
                }
                if let Some((text_end, next_i)) = end {
                    if let Ok(s) = std::str::from_utf8(&combined[start..text_end]) {
                        latest = Some(s.to_string());
                    }
                    i = next_i;
                    continue;
                } else {
                    if tail.len() < 256 {
                        carry.extend_from_slice(tail);
                    }
                    break;
                }
            }
        }
        i += 1;
    }
    latest
}

/// Filters noisy shell titles (like bare paths, `zsh`, `user@host`) and escape garbage.
pub fn sanitize_auto_title(raw: &str) -> Option<String> {
    let cleaned = raw
        .trim()
        .trim_start_matches([
            '✳', '•', '·', '●', '⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏', ' ',
        ])
        .trim();
    if cleaned.chars().count() < 2
        || credential_guard::is_sensitive_auto_title(cleaned)
        || !is_plausible_human_title(cleaned)
    {
        return None;
    }
    let lower = cleaned.to_ascii_lowercase();
    let first_word = lower
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_end_matches(".exe");
    let is_windows_drive_path = cleaned.len() >= 3
        && cleaned.as_bytes()[0].is_ascii_alphabetic()
        && cleaned.as_bytes()[1] == b':'
        && (cleaned.as_bytes()[2] == b'\\' || cleaned.as_bytes()[2] == b'/');
    if matches!(
        first_word,
        "zsh"
            | "bash"
            | "sh"
            | "fish"
            | "pwsh"
            | "powershell"
            | "cmd"
            | "conhost"
            | "wsl"
            | "login"
            | "agy"
            | "claude"
            | "codex"
            | "gemini"
            | "opencode"
            | "pi"
            | "copilot"
            | "cursor-agent"
            | "qwen"
            | "amp"
            | "cline"
            | "kilo"
            | "node"
            | "python"
            | "python3"
            | "ls"
            | "ll"
            | "la"
            | "cd"
            | "cat"
            | "less"
            | "more"
            | "head"
            | "tail"
            | "grep"
            | "rg"
            | "find"
            | "fd"
            | "vim"
            | "nvim"
            | "nano"
            | "git"
            | "rm"
            | "cp"
            | "mv"
            | "mkdir"
            | "touch"
            | "pwd"
            | "echo"
            | "clear"
            | "ps"
            | "top"
            | "htop"
            | "kill"
            | "curl"
            | "wget"
            | "ssh"
            | "scp"
            | "brew"
            | "npm"
            | "pnpm"
            | "yarn"
            | "cargo"
            | "make"
            | "docker"
            | "kubectl"
    ) || cleaned.starts_with('/')
        || cleaned.starts_with("~/")
        || cleaned.starts_with("..")
        || is_windows_drive_path
        || cleaned.contains('@')
    {
        return None;
    }
    Some(truncate_title(cleaned, 28))
}

/// Turns the user's first substantive prompt line into a short, readable sidebar title.
pub fn summarize_prompt_to_title(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.chars().count() < 4
        || !credential_guard::looks_like_natural_prompt(trimmed)
        || credential_guard::is_sensitive_auto_title(trimmed)
        || !is_plausible_human_title(trimmed)
    {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.starts_with('/')
        || matches!(
            lower.as_str(),
            "yes" | "no" | "ok" | "exit" | "quit" | "clear" | "ls" | "ll" | "pwd" | "git status"
        )
        || lower.starts_with("cd ")
    {
        return None;
    }
    Some(truncate_title(trimmed, 24))
}

fn is_plausible_human_title(s: &str) -> bool {
    if task_store::looks_like_escape_garbage(s) {
        return false;
    }
    if s.chars().any(|c| c.is_control()) {
        return false;
    }
    let mut non_ws = 0usize;
    let mut letter_like = 0usize;
    for c in s.chars() {
        if c.is_whitespace() {
            continue;
        }
        non_ws += 1;
        if c.is_alphabetic() {
            letter_like += 1;
        }
    }
    if non_ws == 0 || letter_like < 2 {
        return false;
    }
    letter_like * 2 >= non_ws
}

fn truncate_title(s: &str, max_chars: usize) -> String {
    let single_line: String = s
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    let compact = single_line.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = compact.chars().count();
    if count <= max_chars {
        compact
    } else {
        let mut out: String = compact.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_and_sanitizes_osc_titles() {
        let mut carry = Vec::new();
        let bytes = b"hello \x1b]0;Fix OAuth login timeout\x07 world";
        let title = extract_osc_title(&mut carry, bytes).unwrap();
        assert_eq!(title, "Fix OAuth login timeout");
        assert_eq!(
            sanitize_auto_title(&title).as_deref(),
            Some("Fix OAuth login timeout")
        );
        assert!(sanitize_auto_title("~/projects/breso").is_none());
        assert!(sanitize_auto_title("zsh").is_none());
        assert!(sanitize_auto_title("ls -G").is_none());
        assert!(sanitize_auto_title("git status").is_none());
        assert!(sanitize_auto_title("cd ../other").is_none());
    }

    #[test]
    fn rejects_credentials_and_secret_prompts_as_titles() {
        assert!(summarize_prompt_to_title("sk-ant-api03-AbCdEf1234567890abcdef").is_none());
        assert!(summarize_prompt_to_title("ANTHROPIC_API_KEY=sk-test-1234567890").is_none());
        assert!(summarize_prompt_to_title("cline --api-key sk-123456789012").is_none());
        assert!(summarize_prompt_to_title("password=hunter2").is_none());
        assert!(summarize_prompt_to_title("hunter2").is_none());
        assert!(summarize_prompt_to_title("mypassword").is_none());
        assert!(summarize_prompt_to_title("Correct horse battery staple").is_some());
        assert!(sanitize_auto_title("sk-ant-api03-AbCdEf1234567890abcdef").is_none());
        assert!(sanitize_auto_title("ghp_1234567890abcdefABCDEF1234567890").is_none());
        assert!(sanitize_auto_title("ANTHROPIC_API_KEY=sk-test-1234567890").is_none());
        assert!(sanitize_auto_title("Password:").is_none());
        assert!(sanitize_auto_title("Enter your API key:").is_none());
        assert!(sanitize_auto_title("Enter code: ABCD-1234").is_none());
        assert!(sanitize_auto_title("API Key").is_none());
        // Normal prose mentioning auth terms is still usable.
        assert_eq!(
            summarize_prompt_to_title("Fix password reset flow").as_deref(),
            Some("Fix password reset flow")
        );
        assert_eq!(
            sanitize_auto_title("Fix API key rotation").as_deref(),
            Some("Fix API key rotation")
        );
    }

    #[test]
    fn summarizes_first_prompt_concisely() {
        assert!(summarize_prompt_to_title("ls").is_none());
        assert!(summarize_prompt_to_title("/help").is_none());
        assert!(summarize_prompt_to_title("[?2026;0$y[?2027;0$y]11").is_none());
        assert_eq!(
            summarize_prompt_to_title("帮我重构一下本地代理的超时重连逻辑和单测").as_deref(),
            Some("帮我重构一下本地代理的超时重连逻辑和单测")
        );
    }

    #[test]
    fn strips_terminal_escape_replies_from_prompt_capture() {
        let mut cap = PromptInputCapture::default();
        let noise = "\x1b[?2026;0$y\x1b[?2027;0$y\x1b]11;rgb:2828/2c2c/3434\x1b\\\x1b[20;1R\x1b[<64;10;5M\r";
        assert!(cap.feed(noise).is_none());
        assert!(cap.feed("\x1b[A\x1b[B\r").is_none());

        let pasted = "\x1b[200~Fix OAuth refresh race condition\x1b[201~\r";
        assert_eq!(
            cap.feed(pasted).as_deref(),
            Some("Fix OAuth refresh race …")
        );

        let mut cap2 = PromptInputCapture::default();
        assert!(cap2.feed("\x1b[?2026;").is_none());
        assert!(cap2.feed("0$y排查登录超时问题\r").as_deref() == Some("排查登录超时问题"));
    }

    #[test]
    fn suppressed_secret_line_survives_redraw_until_enter() {
        let mut cap = PromptInputCapture::default();
        cap.suppress_current_line();
        assert!(cap.feed("correct horse ").is_none());
        assert!(cap.feed("battery staple\r").is_none());
        assert_eq!(
            cap.feed("Fix login timeout\r").as_deref(),
            Some("Fix login timeout")
        );

        // Ctrl+C cancels the suppressed line so the next prompt can be titled normally.
        cap.suppress_current_line();
        assert!(cap.feed("\x03").is_none());
        assert_eq!(
            cap.feed("Check billing flow\r").as_deref(),
            Some("Check billing flow")
        );
    }

    #[test]
    fn extracts_osc7_cwd_including_spaces_and_split_chunks() {
        let mut carry = Vec::new();
        let path = extract_osc7_cwd(
            &mut carry,
            b"prompt \x1b]7;file://MacBook.local/Users/alice/My%20Projects/demo-app\x07$ ",
        );
        assert_eq!(path.as_deref(), Some("/Users/alice/My Projects/demo-app"));

        assert!(extract_osc7_cwd(&mut carry, b"\x1b]7;file://localhost/tmp/").is_none());
        assert_eq!(
            extract_osc7_cwd(&mut carry, b"demo-repo\x1b\\").as_deref(),
            Some("/tmp/demo-repo")
        );
    }

    #[test]
    fn activity_tracker_ignores_echo_resize_and_escape_noise() {
        let t0 = Instant::now();
        let mut tracker = OutputActivityTracker::new(t0);

        assert!(!tracker.note_output(
            b"Welcome to agy v1.2\r\n> ",
            t0 + Duration::from_millis(500)
        ));

        let t_type = t0 + Duration::from_secs(5);
        tracker.note_input("h", t_type);
        assert!(!tracker.note_output(b"h", t_type + Duration::from_millis(20)));
        tracker.note_input("i", t_type + Duration::from_millis(100));
        assert!(!tracker.note_output(b"i", t_type + Duration::from_millis(120)));

        assert!(!tracker.note_output(
            b"\x1b[?25l\x1b[?25h\x1b]7;file://localhost/tmp\x07",
            t_type + Duration::from_secs(1)
        ));

        let t_res = t_type + Duration::from_secs(2);
        tracker.note_resize(t_res);
        assert!(!tracker.note_output(
            b"Full TUI border redraw after window resize --------------------------------------------",
            t_res + Duration::from_millis(100)
        ));

        let t_sub = t_res + Duration::from_secs(2);
        tracker.note_input("\r", t_sub);
        assert!(tracker.note_output(b"Thinking... 1s\r\n", t_sub + Duration::from_millis(200)));
        assert!(tracker.note_output(b"Thinking... 2s\r\n", t_sub + Duration::from_millis(1600)));
    }

    #[test]
    fn answers_osc7501_capability_queries_across_split_chunks() {
        let mut carry = Vec::new();
        assert!(!extract_osc7501_queries(&mut carry, b"hello \x1b]7501;"));
        assert!(!OSC7501_CAPABILITY_REPLY.is_empty());
        assert!(!extract_osc7501_queries(&mut carry, b"state=working\x07"));
        assert!(extract_osc7501_queries(&mut carry, b"\x1b]7501;?\x1b\\"));
        assert!(extract_osc7501_queries(
            &mut carry,
            b"\x1b]7501;?:states=idle,working\x07junk"
        ));
        assert!(!extract_osc7501_queries(
            &mut carry,
            b"\x1b]7501;state=done\x07"
        ));
        // Prefix split with no terminator yet is carried forward safely.
        assert!(!extract_osc7501_queries(&mut carry, b"\x1b]7501;?"));
        assert!(extract_osc7501_queries(&mut carry, b"\x07"));
        let reply = std::str::from_utf8(OSC7501_CAPABILITY_REPLY).unwrap();
        assert!(reply.starts_with("\x1b]7501;?:states="));
        assert!(reply.ends_with("\x1b\\"));
    }

    #[test]
    fn extracts_osc7501_and_osc9_4_status_signals() {
        let mut carry = Vec::new();
        assert_eq!(
            extract_osc_status(&mut carry, b"\x1b]7501;state=working:progress=40\x07"),
            vec![DeterministicStatus::Working]
        );
        assert_eq!(
            extract_osc_status(&mut carry, b"\x1b]7501;state=blocked:kind=permission\x1b\\"),
            vec![DeterministicStatus::Attention]
        );
        assert_eq!(
            extract_osc_status(&mut carry, b"\x1b]7501;state=done\x07"),
            vec![DeterministicStatus::Done]
        );
        assert_eq!(
            extract_osc_status(&mut carry, b"\x1b]9;4;3;0\x07"),
            vec![DeterministicStatus::Working]
        );
        assert_eq!(
            extract_osc_status(&mut carry, b"\x1b]9;4;0;0\x1b\\"),
            vec![DeterministicStatus::Done]
        );
        assert_eq!(
            extract_osc_status(
                &mut carry,
                b"\x1b]7501;state=working\x07mid\x1b]7501;state=done\x07"
            ),
            vec![DeterministicStatus::Working, DeterministicStatus::Done]
        );
        assert!(extract_osc_status(&mut carry, b"output \x1b]").is_empty());
        assert_eq!(
            extract_osc_status(&mut carry, b"7501;state=idle\x07"),
            vec![DeterministicStatus::Idle]
        );
        assert_eq!(
            extract_osc_status_events(
                &mut carry,
                b"\x1b]7501;state=idle:app=antigravity\x07\x1b]9;4;4;100\x07\x1b]9;4;0\x07"
            ),
            vec![
                (DeterministicStatus::Idle, OscStatusSource::Osc7501),
                (DeterministicStatus::Attention, OscStatusSource::Osc9_4),
                (DeterministicStatus::Done, OscStatusSource::Osc9_4),
            ]
        );
    }

    #[test]
    fn bel_scanner_ignores_split_osc_bel_and_detects_real_bel() {
        let mut st = BelOscState::default();
        assert!(!st.scan_for_bel(b"\x1b]0;title split"));
        assert!(!st.scan_for_bel(b" continued\x07"));
        assert!(st.scan_for_bel(b"\x1b]0;ok\x07and real bel\x07"));
    }

    #[test]
    fn activity_tracker_clear_running_measures_actual_work_span() {
        let t0 = Instant::now();
        let mut tracker = OutputActivityTracker::new(t0);
        tracker.note_input("\r", t0 + Duration::from_secs(3));
        assert!(tracker.note_output(
            b"short burst",
            t0 + Duration::from_secs(3) + Duration::from_millis(50)
        ));
        let span = tracker.clear_running().unwrap();
        assert!(span < Duration::from_secs(2));
    }

    #[test]
    fn activity_tracker_distinguishes_startup_replay_from_user_submitted_turn() {
        let t0 = Instant::now();
        let mut tracker = OutputActivityTracker::new(t0);

        // Simulated resume/replay burst 4 seconds after launch with NO user Enter
        let big_replay = vec![b'x'; 320];
        assert!(tracker.note_output(&big_replay, t0 + Duration::from_secs(4)));
        assert!(tracker.note_output(b"more replay", t0 + Duration::from_secs(10)));
        let (span, user_initiated) = tracker.clear_running_with_origin();
        assert!(span.unwrap() >= Duration::from_secs(4));
        assert!(
            !user_initiated,
            "unprompted replay must never be treated as a user-initiated turn"
        );

        // Now user submits a prompt with Enter
        let t_sub = t0 + Duration::from_secs(15);
        tracker.note_input("\r", t_sub);
        assert!(tracker.note_output(b"Thinking...", t_sub + Duration::from_millis(200)));
        assert!(tracker.note_output(b"Done!", t_sub + Duration::from_secs(6)));
        let (span2, user_initiated2) = tracker.clear_running_with_origin();
        assert!(span2.unwrap() >= Duration::from_secs(4));
        assert!(user_initiated2);

        // Next unprompted output burst (after submit window expires) must NOT inherit user_initiated
        let t_later = t_sub + Duration::from_secs(40);
        assert!(tracker.note_output(&big_replay, t_later));
        let (_, user_initiated3) = tracker.clear_running_with_origin();
        assert!(!user_initiated3);
    }
}
