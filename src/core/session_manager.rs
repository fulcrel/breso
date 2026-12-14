use crate::artifacts::{SessionArtifactTracker, SessionArtifactsSnapshot};
use crate::git_info::read_git_branch;
use crate::hook_server::DeterministicStatus;
use crate::models::{
    AgentPreset, PersistedTask, ProxyMode, RuntimeKind, SessionInfo, SessionStatus,
};
use crate::pty_protocol::{
    extract_osc7_cwd, extract_osc_status, extract_osc_title, sanitize_auto_title,
    summarize_prompt_to_title, BelOscState, OutputActivityTracker, PromptInputCapture,
};
use crate::pty_shell::{
    apply_env_directly, build_non_zsh_launch_snippet, create_zsh_wrapper, inspect_foreground_agent,
    is_process_alive, ZshWrapperParams,
};
use crate::task_store;
use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as TermPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config as TermConfig, Term, TermMode};
use alacritty_terminal::vte::ansi::{self, Color, Handler, NamedColor};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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

#[derive(Clone)]
pub struct TermEventProxy {
    writer: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    dirty_gen: Arc<AtomicU64>,
}

impl EventListener for TermEventProxy {
    fn send_event(&self, event: TermEvent) {
        match event {
            TermEvent::PtyWrite(text) => {
                // Crucial for Claude Code / Codex / agy / vim TUI queries (DA1, DSR, OSC replies)
                let mut guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(w) = guard.as_mut() {
                    let _ = w.write_all(text.as_bytes());
                    let _ = w.flush();
                }
            }
            TermEvent::Wakeup => {
                self.dirty_gen.fetch_add(1, Ordering::Release);
            }
            _ => {}
        }
    }
}

pub struct LiveTerminalSession {
    pub info: Mutex<SessionInfo>,
    pub term: Arc<FairMutex<Term<TermEventProxy>>>,
    pub dirty_gen: Arc<AtomicU64>,
    writer: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    child: Mutex<Option<Box<dyn Child + Send + Sync>>>,
    run_id: AtomicU64,
    closed: AtomicBool,
    has_working_hook: AtomicBool,
    has_done_hook: AtomicBool,
    primary_agent_id: Mutex<String>,
    primary_agent_name: Mutex<String>,
    input_capture: Mutex<PromptInputCapture>,
    activity: Mutex<OutputActivityTracker>,
    last_cols: Mutex<usize>,
    last_rows: Mutex<usize>,
    zdotdir: Mutex<Option<PathBuf>>,
    pub child_pid: Mutex<Option<u32>>,
    pub master_raw_fd: Mutex<Option<i32>>,
    pub session_started_at: AtomicU64,
    artifacts: Mutex<SessionArtifactTracker>,
}

impl LiveTerminalSession {
    pub fn started_at_secs(&self) -> u64 {
        self.session_started_at.load(Ordering::Acquire)
    }

    pub fn artifacts_snapshot(&self) -> SessionArtifactsSnapshot {
        self.artifacts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot()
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
        let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(writer) = w.as_mut() {
            let _ = writer.write_all(bytes);
            let _ = writer.flush();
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
                let info = self.info.lock().unwrap_or_else(|e| e.into_inner());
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
                        task_store::update_task_title(&sid, &summary, false);
                    }
                }
            }
        }
        {
            let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(writer) = w.as_mut() {
                let _ = writer.write_all(bytes);
                let _ = writer.flush();
            }
        }
        self.dirty_gen.fetch_add(1, Ordering::Release);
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
        self.dirty_gen.fetch_add(1, Ordering::Release);
    }

    pub fn scroll_lines(&self, delta: i32) {
        let mut t = self.term.lock();
        t.scroll_display(Scroll::Delta(delta));
        self.dirty_gen.fetch_add(1, Ordering::Release);
    }

    pub fn scroll_to_bottom(&self) {
        let mut t = self.term.lock();
        if t.grid().display_offset() > 0 {
            t.scroll_display(Scroll::Bottom);
            self.dirty_gen.fetch_add(1, Ordering::Release);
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
        self.dirty_gen.fetch_add(1, Ordering::Release);
    }

    pub fn update_selection(&self, col: usize, row: usize, side: Side) {
        let mut t = self.term.lock();
        let display_offset = t.grid().display_offset() as i32;
        let line = Line(row as i32 - display_offset);
        if let Some(sel) = t.selection.as_mut() {
            sel.update(TermPoint::new(line, Column(col)), side);
        }
        self.dirty_gen.fetch_add(1, Ordering::Release);
    }

    pub fn clear_selection(&self) {
        let mut t = self.term.lock();
        if t.selection.take().is_some() {
            self.dirty_gen.fetch_add(1, Ordering::Release);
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
            self.dirty_gen.fetch_add(1, Ordering::Release);
        }
        if self.is_live() {
            // Request redraw without injecting noise into prompt/activity trackers
            self.write_raw_pty(b"\x0c");
        }
    }

    /// Extract visible + recent scrollback lines as clean ANSI text for cold-restart snapshot.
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
            let mut cur_bold = false;
            for col in 0..=end_col {
                let cell = &row[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                let bold = cell.flags.contains(Flags::BOLD);
                if cell.fg != cur_fg || bold != cur_bold {
                    out.push_str("\x1b[0");
                    if bold {
                        out.push_str(";1");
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
                    out.push('m');
                    cur_fg = cell.fg;
                    cur_bold = bold;
                }
                out.push(cell.c);
            }
            if cur_fg != Color::Named(NamedColor::Foreground) || cur_bold {
                out.push_str("\x1b[0m");
            }
            lines_out.push(out);
        }

        // Trim trailing blank rows
        while lines_out.last().is_some_and(|l| l.is_empty()) {
            lines_out.pop();
        }
        lines_out.join("\r\n")
    }

    pub fn terminate_process(&self) {
        self.closed.store(true, Ordering::Release);
        self.writer.lock().unwrap_or_else(|e| e.into_inner()).take();
        self.master.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(mut child) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            #[cfg(unix)]
            if let Some(pid) = child.process_id() {
                unsafe {
                    let _ = libc::kill(-(pid as i32), libc::SIGHUP);
                    let _ = libc::kill(-(pid as i32), libc::SIGTERM);
                }
            }
            let _ = child.kill();
            for _ in 0..8 {
                match child.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) => std::thread::sleep(Duration::from_millis(12)),
                }
            }
            let _ = child.try_wait();
        }
        if let Some(zdir) = self
            .zdotdir
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = fs::remove_dir_all(zdir);
        }
    }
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

pub struct SpawnSessionRequest {
    pub session_id: String,
    pub project_id: String,
    pub cwd: String,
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
    sessions: Mutex<HashMap<String, Arc<LiveTerminalSession>>>,
    next_run_id: AtomicU64,
    pub ui_version: Arc<AtomicU64>,
}

impl SessionManager {
    pub fn new() -> Self {
        cleanup_stale_zdotdirs();
        Self {
            sessions: Mutex::new(HashMap::new()),
            next_run_id: AtomicU64::new(1),
            ui_version: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn bump_ui(&self) {
        self.ui_version.fetch_add(1, Ordering::Release);
    }

    /// Ensure a stopped/historical persisted task has an `alacritty_terminal` view loaded with its saved ANSI snapshot.
    pub fn ensure_stopped_session(&self, task: &PersistedTask) -> Arc<LiveTerminalSession> {
        let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.get(&task.id) {
            return Arc::clone(existing);
        }
        let info = task.to_stopped_session_info();
        let writer = Arc::new(Mutex::new(None));
        let dirty_gen = Arc::new(AtomicU64::new(1));
        let proxy = TermEventProxy {
            writer: Arc::clone(&writer),
            dirty_gen: Arc::clone(&dirty_gen),
        };
        let mut term = Term::new(
            TermConfig {
                scrolling_history: 10_000,
                ..TermConfig::default()
            },
            &GridSize {
                cols: 100,
                rows: 32,
            },
            proxy,
        );
        let mut artifacts = SessionArtifactTracker::default();
        if let Some(snapshot) = task_store::load_snapshot_text(&task.id) {
            let mut proc: ansi::Processor = ansi::Processor::new();
            proc.advance(&mut term, snapshot.as_bytes());
            artifacts.ingest(snapshot.as_bytes(), &task.cwd);
        }
        let handle = Arc::new(LiveTerminalSession {
            info: Mutex::new(info),
            term: Arc::new(FairMutex::new(term)),
            dirty_gen,
            writer,
            master: Mutex::new(None),
            child: Mutex::new(None),
            run_id: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            has_working_hook: AtomicBool::new(false),
            has_done_hook: AtomicBool::new(false),
            primary_agent_id: Mutex::new(task.agent_id.clone()),
            primary_agent_name: Mutex::new(task.agent_name.clone()),
            input_capture: Mutex::new(PromptInputCapture::default()),
            activity: Mutex::new(OutputActivityTracker::new(Instant::now())),
            last_cols: Mutex::new(100),
            last_rows: Mutex::new(32),
            zdotdir: Mutex::new(None),
            child_pid: Mutex::new(None),
            master_raw_fd: Mutex::new(None),
            session_started_at: AtomicU64::new(task.last_active_at),
            artifacts: Mutex::new(artifacts),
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
        let run_id = self.next_run_id.fetch_add(1, Ordering::Relaxed);
        let cols = req.cols.max(20);
        let rows = req.rows.max(6);
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: rows as u16,
                cols: cols as u16,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("Failed to open PTY: {e}"))?;

        let master_raw_fd = pair.master.as_raw_fd();
        let mut cmd = CommandBuilder::new(&req.shell);
        cmd.cwd(&req.cwd);
        cmd.env("PWD", &req.cwd);
        cmd.env_remove("OLDPWD");
        // Scrub leaked parent agent/IDE session env vars so child CLIs never bind to a parent
        // workspace or conversation when Breso itself is launched from an agent/IDE shell.
        for leaked_key in [
            "ANTIGRAVITY_AGENT",
            "ANTIGRAVITY_TRAJECTORY_ID",
            "ANTIGRAVITY_CONVERSATION_ID",
            "ANTIGRAVITY_PROJECT_ID",
            "ANTIGRAVITY_SOURCE_METADATA",
            "ANTIGRAVITY_AGENTAPI_EXE",
            "ANTIGRAVITY_APP_DATA_DIR",
            "ANTIGRAVITY_CSRF_TOKEN",
            "ANTIGRAVITY_LS_ADDRESS",
            "ANTIGRAVITY_LS_VERSION",
            "CLAUDECODE",
            "CLAUDE_CODE_ENTRYPOINT",
            "CODEX_THREAD_ID",
        ] {
            cmd.env_remove(leaked_key);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "Breso");
        if std::env::var("LANG").is_err() {
            cmd.env("LANG", "en_US.UTF-8");
        }
        cmd.env("LC_CTYPE", "UTF-8");

        let is_zsh = req.shell.ends_with("/zsh") || req.shell == "zsh";
        let hook_ref = req
            .hook_endpoint
            .as_ref()
            .map(|(port, tok)| (*port, tok.as_str()));

        let created_zdotdir = if is_zsh {
            let zdir = create_zsh_wrapper(&ZshWrapperParams {
                session_id: &req.session_id,
                run_id,
                cwd: &req.cwd,
                proxy_mode: &req.proxy_mode,
                local_proxy_port: req.local_proxy_port,
                no_proxy_rules: &req.no_proxy_rules,
                ca_cert_path: req.ca_cert_path.as_deref(),
                agent: &req.agent,
                override_args: req.override_args.as_deref(),
                initial_command: req.initial_command.as_deref(),
                hook_endpoint: hook_ref,
            })?;
            let orig_zdotdir = std::env::var("ZDOTDIR")
                .ok()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| {
                    dirs::home_dir()
                        .map(|h| h.to_string_lossy().to_string())
                        .unwrap_or_default()
                });
            cmd.env("BRESO_ORIG_ZDOTDIR", orig_zdotdir);
            cmd.env("ZDOTDIR", zdir.to_string_lossy().to_string());
            cmd.arg("-i");
            cmd.arg("-l");
            Some(zdir)
        } else {
            apply_env_directly(
                &mut cmd,
                &req.proxy_mode,
                req.local_proxy_port,
                &req.no_proxy_rules,
                req.ca_cert_path.as_deref(),
                &req.agent,
            );
            if let Some(snippet) = build_non_zsh_launch_snippet(
                &req.shell,
                &req.agent,
                &[],
                req.override_args.as_deref(),
                req.initial_command.as_deref(),
            ) {
                cmd.arg("-l");
                cmd.arg("-c");
                cmd.arg(snippet);
            } else {
                cmd.arg("-i");
                cmd.arg("-l");
            }
            None
        };

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("Failed to spawn terminal process: {e}"))?;
        let child_pid = child.process_id();
        drop(pair.slave);

        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("Failed to clone PTY reader: {e}"))?;
        let writer_box = pair
            .master
            .take_writer()
            .map_err(|e| format!("Failed to acquire PTY writer: {e}"))?;

        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let initial_branch = read_git_branch(&req.cwd);

        let info = SessionInfo {
            id: req.session_id.clone(),
            project_id: req.project_id.clone(),
            agent_id: req.agent.id.clone(),
            agent_name: req.agent.name.clone(),
            title: req.title.clone(),
            custom_title: req.custom_title,
            cwd: req.cwd.clone(),
            git_branch: initial_branch,
            runtime: RuntimeKind::BuiltinPty,
            status: SessionStatus::Idle,
            is_live: true,
            proxy_mode: req.proxy_mode.clone(),
            local_proxy_port: req.local_proxy_port,
            router_wired: req.local_proxy_port.is_some(),
            created_at: now_secs,
        };

        let has_working_hook = hook_ref.is_some() && req.agent.id == "claude";
        let has_done_hook =
            hook_ref.is_some() && (req.agent.id == "claude" || req.agent.id == "codex");

        // Reuse existing Term if present (preserving scrollback on resume) or create fresh
        let session = {
            let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = guard.get(&req.session_id).cloned() {
                existing.terminate_process();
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
                *existing.info.lock().unwrap_or_else(|e| e.into_inner()) = info;
                *existing.writer.lock().unwrap_or_else(|e| e.into_inner()) = Some(writer_box);
                *existing.master.lock().unwrap_or_else(|e| e.into_inner()) = Some(pair.master);
                *existing.child.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
                *existing.zdotdir.lock().unwrap_or_else(|e| e.into_inner()) = created_zdotdir;
                *existing.child_pid.lock().unwrap_or_else(|e| e.into_inner()) = child_pid;
                *existing
                    .master_raw_fd
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = master_raw_fd;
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
                let writer_arc = Arc::new(Mutex::new(Some(writer_box)));
                let dirty_gen = Arc::new(AtomicU64::new(1));
                let proxy = TermEventProxy {
                    writer: Arc::clone(&writer_arc),
                    dirty_gen: Arc::clone(&dirty_gen),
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
                    writer: writer_arc,
                    master: Mutex::new(Some(pair.master)),
                    child: Mutex::new(Some(child)),
                    run_id: AtomicU64::new(run_id),
                    closed: AtomicBool::new(false),
                    has_working_hook: AtomicBool::new(has_working_hook),
                    has_done_hook: AtomicBool::new(has_done_hook),
                    primary_agent_id: Mutex::new(req.agent.id.clone()),
                    primary_agent_name: Mutex::new(req.agent.name.clone()),
                    input_capture: Mutex::new(PromptInputCapture::default()),
                    activity: Mutex::new(OutputActivityTracker::new(Instant::now())),
                    last_cols: Mutex::new(cols),
                    last_rows: Mutex::new(rows),
                    zdotdir: Mutex::new(created_zdotdir),
                    child_pid: Mutex::new(child_pid),
                    master_raw_fd: Mutex::new(master_raw_fd),
                    session_started_at: AtomicU64::new(now_secs.saturating_sub(2)),
                    artifacts: Mutex::new(SessionArtifactTracker::default()),
                });
                guard.insert(req.session_id.clone(), Arc::clone(&s));
                s
            }
        };

        // Background PTY reader: feeds alacritty_terminal directly (zero IPC/base64 overhead!)
        let session_for_reader = Arc::clone(&session);
        let ui_ver_reader = Arc::clone(&self.ui_version);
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
                                break;
                            }
                            let slice = &buf[..n];
                            {
                                let mut t = session_for_reader.term.lock();
                                processor.advance(&mut *t, slice);
                            }
                            session_for_reader.dirty_gen.fetch_add(1, Ordering::Release);

                            // Real-time structured link & file extraction for the right-hand Artifacts panel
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

                            // BEL detection (skipping BEL inside OSC terminators)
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
                            if !uses_working_hook {
                                let now = Instant::now();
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
                            }
                            if saw_real_bel {
                                let mut info = session_for_reader
                                    .info
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner());
                                if info.status == SessionStatus::Running {
                                    info.status = SessionStatus::Attention;
                                    ui_ver_reader.fetch_add(1, Ordering::Release);
                                }
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }

                // Mark session exited if this run wasn't replaced or explicitly closed
                if session_for_reader.run_id.load(Ordering::Acquire) == run_id
                    && !session_for_reader.closed.load(Ordering::Acquire)
                {
                    let mut info = session_for_reader
                        .info
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    info.status = SessionStatus::Exited;
                    info.is_live = false;
                    drop(info);
                    ui_ver_reader.fetch_add(1, Ordering::Release);
                }
            })
            .map_err(|e| format!("Failed to spawn PTY reader thread: {e}"))?;

        // Background watcher: idle decay + foreground agent/git branch sync
        let session_for_watch = Arc::clone(&session);
        let ui_ver_watch = Arc::clone(&self.ui_version);
        let all_agents = req.all_agents;
        std::thread::Builder::new()
            .name(format!(
                "breso-watch-{}",
                &req.session_id[..req.session_id.len().min(8)]
            ))
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(900));
                    if session_for_watch.run_id.load(Ordering::Acquire) != run_id
                        || session_for_watch.closed.load(Ordering::Acquire)
                    {
                        break;
                    }
                    let (cur_status, cur_cwd, cur_branch, is_live) = {
                        let info = session_for_watch
                            .info
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        (
                            info.status.clone(),
                            info.cwd.clone(),
                            info.git_branch.clone(),
                            info.is_live,
                        )
                    };
                    if !is_live || cur_status == SessionStatus::Exited {
                        break;
                    }

                    // Poll git branch (pure .git/HEAD file read)
                    let fresh_branch = read_git_branch(&cur_cwd);
                    if fresh_branch != cur_branch {
                        session_for_watch
                            .info
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .git_branch = fresh_branch;
                        ui_ver_watch.fetch_add(1, Ordering::Release);
                    }

                    // Layer 2: Pure OS foreground process group check for Shell tabs
                    let fd = *session_for_watch
                        .master_raw_fd
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let shell_pid = *session_for_watch
                        .child_pid
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let primary_id = session_for_watch
                        .primary_agent_id
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();

                    if primary_id == "shell" {
                        if let Some(raw_fd) = fd {
                            let _ = shell_pid;
                            let detected = inspect_foreground_agent(raw_fd, &all_agents);
                            if let Some((aid, aname)) = detected {
                                let mut info = session_for_watch
                                    .info
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner());
                                if info.agent_id != aid {
                                    info.agent_id = aid;
                                    info.agent_name = aname;
                                    ui_ver_watch.fetch_add(1, Ordering::Release);
                                }
                            } else {
                                let mut info = session_for_watch
                                    .info
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner());
                                if info.agent_id != "shell" {
                                    info.agent_id = "shell".to_string();
                                    info.agent_name = "Shell".to_string();
                                    ui_ver_watch.fetch_add(1, Ordering::Release);
                                }
                            }
                        }
                    }

                    // Layer 3: Idle decay from Running -> Attention/Idle when no done hook owns it
                    let uses_done_hook = session_for_watch.has_done_hook.load(Ordering::Acquire);
                    if !uses_done_hook && cur_status == SessionStatus::Running {
                        let now = Instant::now();
                        let mut act = session_for_watch
                            .activity
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let quiet_for = now.saturating_duration_since(act.last_substantive_output);
                        if quiet_for >= Duration::from_millis(2400) {
                            let ran_for = act.clear_running().unwrap_or_default();
                            drop(act);
                            let next = if ran_for >= Duration::from_secs(4) {
                                SessionStatus::Attention
                            } else {
                                SessionStatus::Idle
                            };
                            session_for_watch
                                .info
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .status = next;
                            ui_ver_watch.fetch_add(1, Ordering::Release);
                        }
                    }
                }
            })
            .ok();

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
                info.router_wired = true;
            }
            drop(info);
            self.bump_ui();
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
            sess.terminate_process();
            self.bump_ui();
        }
    }

    /// Periodically persists clean ANSI snapshots for live sessions so crashes/reboots preserve context.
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
            let snap = sess.serialize_ansi_snapshot(200);
            if !snap.trim().is_empty() {
                let _ = task_store::save_clean_snapshot(&sid, &snap);
            }
        }
    }

    pub fn save_all_snapshots_and_shutdown(&self) {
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

fn apply_deterministic_status(
    sess: &LiveTerminalSession,
    ui_version: &Arc<AtomicU64>,
    signal: DeterministicStatus,
) {
    let next = match signal {
        DeterministicStatus::Working => {
            sess.activity
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .note_running_external(Instant::now());
            SessionStatus::Running
        }
        DeterministicStatus::Attention | DeterministicStatus::Done => {
            sess.activity
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_running();
            SessionStatus::Attention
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

fn cleanup_stale_zdotdirs() {
    let tmp = std::env::temp_dir();
    let Ok(entries) = fs::read_dir(&tmp) else {
        return;
    };
    let my_pid = std::process::id();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let Some(rest) = name_str.strip_prefix("breso-zdot-") else {
            continue;
        };
        let pid_part = rest.split('-').next().unwrap_or("");
        if let Ok(pid) = pid_part.parse::<u32>() {
            if pid != my_pid && !is_process_alive(pid) {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_colored_terminal_grid_to_ansi_snapshot() {
        let writer = Arc::new(Mutex::new(None));
        let dirty = Arc::new(AtomicU64::new(1));
        let proxy = TermEventProxy {
            writer: Arc::clone(&writer),
            dirty_gen: Arc::clone(&dirty),
        };
        let mut term = Term::new(
            TermConfig::default(),
            &GridSize { cols: 40, rows: 10 },
            proxy,
        );
        let mut proc: ansi::Processor = ansi::Processor::new();
        proc.advance(&mut term, b"\x1b[1;32mBreso\x1b[0m ready\r\nline 2");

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
                    proxy_mode: ProxyMode::Direct,
                    created_at: 1,
                    last_active_at: 1,
                }
                .to_stopped_session_info(),
            ),
            term: Arc::new(FairMutex::new(term)),
            dirty_gen: dirty,
            writer,
            master: Mutex::new(None),
            child: Mutex::new(None),
            run_id: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            has_working_hook: AtomicBool::new(false),
            has_done_hook: AtomicBool::new(false),
            primary_agent_id: Mutex::new("shell".into()),
            primary_agent_name: Mutex::new("Shell".into()),
            input_capture: Mutex::new(PromptInputCapture::default()),
            activity: Mutex::new(OutputActivityTracker::new(Instant::now())),
            last_cols: Mutex::new(40),
            last_rows: Mutex::new(10),
            zdotdir: Mutex::new(None),
            child_pid: Mutex::new(None),
            master_raw_fd: Mutex::new(None),
            session_started_at: AtomicU64::new(0),
            artifacts: Mutex::new(SessionArtifactTracker::default()),
        };

        let snap = sess.serialize_ansi_snapshot(100);
        assert!(snap.contains("Breso"));
        assert!(snap.contains("ready"));
        assert!(snap.contains("line 2"));
        assert!(snap.contains("\x1b[0;1;32m"));
    }
}
