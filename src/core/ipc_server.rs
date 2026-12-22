use crate::platform;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcEndpointFile {
    pub port: u16,
    pub token: String,
    pub pid: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcSessionSummary {
    pub id: String,
    pub project_id: String,
    pub project_name: String,
    pub title: String,
    pub agent_id: String,
    pub status: String,
    pub cwd: String,
    pub is_live: bool,
    pub is_active: bool,
    pub is_ssh: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_branch: Option<String>,
    /// Composite Team parent/worker link, when this session belongs to a Team.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_handle: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcProjectSummary {
    pub id: String,
    pub name: String,
    pub path: String,
    pub is_ssh: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcListResponse {
    pub projects: Vec<IpcProjectSummary>,
    pub sessions: Vec<IpcSessionSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcNewRequest {
    pub project: String,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub worktree: bool,
    #[serde(default)]
    pub prompt: Option<String>,
    /// Optional Swarm team id: links the newly spawned task as a dynamic worker/verifier.
    #[serde(default)]
    pub team_id: Option<String>,
    /// Swarm member role from the fixed catalog (Planner, Implementer, Tester, Reviewer,
    /// Verifier, Researcher, Docs); synonyms normalize to the catalog. Defaults to Implementer.
    #[serde(default)]
    pub role: Option<String>,
    /// Swarm member handle such as @parser.
    #[serde(default)]
    pub handle: Option<String>,
    /// Ignored for Swarm members: the Swarm's persisted role mapping (auto-routed or manually assigned) chooses
    /// the harness and model. Kept for normal (non-Team) `new` requests.
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcTeamPostRequest {
    pub team: String,
    pub author: String,
    #[serde(default)]
    pub kind: Option<String>,
    pub text: String,
    #[serde(default)]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcTeamAskRequest {
    pub team: String,
    pub author: String,
    pub question: String,
    #[serde(default)]
    pub choices: Vec<String>,
    #[serde(default)]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcTeamAnswerRequest {
    pub team: String,
    #[serde(default)]
    pub question_id: Option<String>,
    pub answer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcSendRequest {
    pub target: String,
    pub text: String,
    #[serde(default)]
    pub no_enter: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcTailRequest {
    pub target: String,
    #[serde(default = "default_tail_lines")]
    pub lines: usize,
}

fn default_tail_lines() -> usize {
    40
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcFocusRequest {
    pub target: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcEventsRequest {
    #[serde(default)]
    pub since: u64,
    #[serde(default = "default_events_limit")]
    pub limit: usize,
    #[serde(default)]
    pub session: Option<String>,
}

fn default_events_limit() -> usize {
    50
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcAckRequest {
    pub target: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcBroadcastRequest {
    #[serde(default)]
    pub targets: Vec<String>,
    pub text: String,
    #[serde(default)]
    pub no_enter: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcCommand {
    List,
    New(IpcNewRequest),
    Send(IpcSendRequest),
    Broadcast(IpcBroadcastRequest),
    Ack(IpcAckRequest),
    Events(IpcEventsRequest),
    Tail(IpcTailRequest),
    Focus(IpcFocusRequest),
    TeamPost(IpcTeamPostRequest),
    TeamAsk(IpcTeamAskRequest),
    TeamAnswer(IpcTeamAnswerRequest),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl IpcResponse {
    pub fn ok(data: impl Serialize) -> Self {
        Self {
            ok: true,
            data: serde_json::to_value(data).ok(),
            error: None,
        }
    }

    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            data: None,
            error: Some(msg.into()),
        }
    }
}

pub struct IpcEnvelope {
    pub command: IpcCommand,
    pub reply: mpsc::Sender<IpcResponse>,
}

pub fn ipc_endpoint_path() -> PathBuf {
    platform::config_root_dir().join("ipc.json")
}

/// Cross-platform authenticated loopback IPC server for the `Breso` CLI control plane.
/// Binds exclusively to `127.0.0.1:0` and authenticates every request with a per-launch random token
/// persisted in `0600` `~/.config/breso/ipc.json`.
pub struct IpcServer {
    #[allow(dead_code)]
    pub port: u16,
    endpoint_path: PathBuf,
    stop: Arc<AtomicBool>,
}

impl IpcServer {
    pub fn start() -> Result<(Self, mpsc::Receiver<IpcEnvelope>), String> {
        Self::start_with_path(ipc_endpoint_path())
    }

    pub(crate) fn start_with_path(
        endpoint_path: PathBuf,
    ) -> Result<(Self, mpsc::Receiver<IpcEnvelope>), String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("Failed binding Breso IPC server: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("Failed reading IPC addr: {e}"))?
            .port();
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let endpoint = IpcEndpointFile {
            port,
            token: token.clone(),
            pid: std::process::id(),
        };
        if let Some(parent) = endpoint_path.parent() {
            crate::platform::ensure_private_dir(parent)?;
        }
        let json = serde_json::to_string_pretty(&endpoint)
            .map_err(|e| format!("Failed serializing ipc.json: {e}"))?;
        let tmp_path = endpoint_path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4()));
        crate::platform::write_private_file(&tmp_path, json.as_bytes())?;
        crate::platform::atomic_rename_with_retry(&tmp_path, &endpoint_path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp_path);
        })?;

        let (tx, rx) = mpsc::channel::<IpcEnvelope>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let token_bg = token.clone();
        let _ = listener.set_nonblocking(true);

        thread::Builder::new()
            .name("breso-ipc".to_string())
            .spawn(move || {
                while !stop_bg.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let tx_c = tx.clone();
                            let tok_c = token_bg.clone();
                            thread::spawn(move || handle_ipc_conn(stream, &tok_c, tx_c));
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(25));
                        }
                        Err(_) => {
                            thread::sleep(Duration::from_millis(100));
                        }
                    }
                }
            })
            .map_err(|e| format!("Failed spawning IPC thread: {e}"))?;

        Ok((
            Self {
                port,
                endpoint_path,
                stop,
            },
            rx,
        ))
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
        // Remove ipc.json only if it still belongs to our PID
        if let Ok(raw) = std::fs::read_to_string(&self.endpoint_path) {
            if let Ok(ep) = serde_json::from_str::<IpcEndpointFile>(&raw) {
                if ep.pid == std::process::id() {
                    let _ = std::fs::remove_file(&self.endpoint_path);
                }
            }
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn handle_ipc_conn(mut stream: TcpStream, expected_token: &str, tx: mpsc::Sender<IpcEnvelope>) {
    // Accepted sockets inherit O_NONBLOCK from a nonblocking TcpListener on macOS/BSD.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let mut raw = Vec::with_capacity(4096);
    let mut chunk = [0u8; 2048];
    let mut header_end: Option<usize> = None;
    let mut content_length: usize = 0;

    while raw.len() < 256 * 1024 {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&chunk[..n]);
                if header_end.is_none() {
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        let hdr_str = String::from_utf8_lossy(&raw[..pos]);
                        for line in hdr_str.lines().skip(1) {
                            if let Some((k, v)) = line.split_once(':') {
                                if k.trim().eq_ignore_ascii_case("content-length") {
                                    content_length = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                    }
                }
                if let Some(he) = header_end {
                    if raw.len() >= he + content_length {
                        break;
                    }
                }
            }
            Err(_) => break,
        }
    }

    let Some(he) = header_end else {
        write_http_json(
            &mut stream,
            400,
            &IpcResponse::err("Malformed HTTP request"),
        );
        return;
    };

    let headers = String::from_utf8_lossy(&raw[..he - 4]);
    let mut lines = headers.lines();
    let req_line = lines.next().unwrap_or("");
    if !req_line.starts_with("POST /ipc ") {
        write_http_json(&mut stream, 404, &IpcResponse::err("Not found"));
        return;
    }

    let mut token_ok = false;
    let mut host_ok = true;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            if k.eq_ignore_ascii_case("x-breso-token") {
                token_ok = constant_time_eq(v.as_bytes(), expected_token.as_bytes());
            } else if k.eq_ignore_ascii_case("host") {
                let host_only = v.split(':').next().unwrap_or(v);
                host_ok = host_only.eq_ignore_ascii_case("127.0.0.1")
                    || host_only.eq_ignore_ascii_case("localhost");
            }
        }
    }

    if !token_ok || !host_ok {
        write_http_json(&mut stream, 401, &IpcResponse::err("Unauthorized"));
        return;
    }

    let body = &raw[he..(he + content_length).min(raw.len())];
    let command: IpcCommand = match serde_json::from_slice(body) {
        Ok(c) => c,
        Err(e) => {
            write_http_json(
                &mut stream,
                400,
                &IpcResponse::err(format!("Invalid IPC JSON: {e}")),
            );
            return;
        }
    };

    let (reply_tx, reply_rx) = mpsc::channel();
    if tx
        .send(IpcEnvelope {
            command,
            reply: reply_tx,
        })
        .is_err()
    {
        write_http_json(
            &mut stream,
            503,
            &IpcResponse::err("Breso workspace is shutting down"),
        );
        return;
    }

    match reply_rx.recv_timeout(Duration::from_secs(10)) {
        Ok(resp) => write_http_json(&mut stream, if resp.ok { 200 } else { 400 }, &resp),
        Err(_) => write_http_json(
            &mut stream,
            504,
            &IpcResponse::err("Timed out waiting for Breso workspace"),
        ),
    }
}

fn write_http_json(stream: &mut TcpStream, status: u16, resp: &IpcResponse) {
    let body = serde_json::to_string(resp)
        .unwrap_or_else(|_| r#"{"ok":false,"error":"serialization error"}"#.to_string());
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Error",
    };
    let payload = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(payload.as_bytes());
    let _ = stream.flush();
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Sends a command to a running Breso GUI instance via `ipc.json`.
pub fn send_ipc_command(cmd: &IpcCommand) -> Result<IpcResponse, String> {
    send_ipc_command_with_path(cmd, &ipc_endpoint_path())
}

pub(crate) fn send_ipc_command_with_path(
    cmd: &IpcCommand,
    endpoint_path: &PathBuf,
) -> Result<IpcResponse, String> {
    let raw = std::fs::read_to_string(endpoint_path).map_err(|_| {
        "Breso is not running (no active IPC endpoint found). Launch Breso first.".to_string()
    })?;
    let ep: IpcEndpointFile =
        serde_json::from_str(&raw).map_err(|e| format!("Corrupt Breso ipc.json: {e}"))?;

    let addr = SocketAddr::from(([127, 0, 0, 1], ep.port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(|_| {
        format!(
            "Could not connect to Breso (PID {}, port {}). Is Breso running?",
            ep.pid, ep.port
        )
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(12)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let body = serde_json::to_string(cmd).map_err(|e| format!("Serialize error: {e}"))?;
    let req = format!(
        "POST /ipc HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Breso-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        ep.port,
        ep.token,
        body.len()
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("IPC write failed: {e}"))?;
    let _ = stream.flush();

    let mut resp_bytes = Vec::new();
    let _ = stream.read_to_end(&mut resp_bytes);
    let resp_str = String::from_utf8_lossy(&resp_bytes);
    let (_, body_part) = resp_str
        .split_once("\r\n\r\n")
        .ok_or_else(|| "Malformed IPC response from Breso".to_string())?;
    serde_json::from_str(body_part).map_err(|e| format!("Invalid JSON response: {e}"))
}

/// Fast-path CLI handler invoked from `main.rs` before GPUI/Tokio init (<5ms exit).
/// Returns `Some(exit_code)` if CLI args matched a control-plane subcommand, or `None` to start GUI.
pub fn maybe_handle_cli_subcommand(args: &[String]) -> Option<i32> {
    let sub = args.get(1)?.as_str();
    match sub {
        "list" | "ls" => Some(run_cli_list(&args[2..])),
        "new" => Some(run_cli_new(&args[2..])),
        "send" => Some(run_cli_send(&args[2..])),
        "broadcast" | "bcast" => Some(run_cli_broadcast(&args[2..])),
        "ack" | "dismiss" => Some(run_cli_ack(&args[2..])),
        "events" | "ev" => Some(run_cli_events(&args[2..])),
        "wait" => Some(run_cli_wait(&args[2..])),
        "tail" => Some(run_cli_tail(&args[2..])),
        "focus" => Some(run_cli_focus(&args[2..])),
        "team" => Some(run_cli_team(&args[2..])),
        "--help" | "-h" | "help" => {
            print_cli_help();
            Some(0)
        }
        "--skill" | "skill" => {
            print_cli_skill();
            Some(0)
        }
        _ => None,
    }
}

/// Concise agent-facing guide (`Breso --skill`): lets any CLI coding agent operate Breso's
/// control plane without external docs. Pure static text — no IPC/server needed.
fn print_cli_skill() {
    println!(
        "# Breso control plane for agents\n\
         \n\
         Breso runs real CLI coding agents in PTYs inside isolated Git worktrees.\n\
         You can inspect and drive the running desktop app from any shell with `Breso`.\n\
         \n\
         ## Commands\n\
         - `Breso list --json` — JSON `{{projects, sessions}}`; each session has\n\
           `id, project_id, project_name, title, agent_id, status, cwd, is_live,\n\
           is_active, is_ssh, worktree_branch`. `status` is one of\n\
           `starting | running | idle | attention | stopped | exited`.\n\
         - `Breso new --project <name|id|path> [--agent <id>] [--title <text>] [--worktree] [--prompt <text>] [--json]`\n\
           — create a task (use `--worktree` to isolate parallel work); prints the new `session_id`.\n\
         - `Breso new --project <project> --team <swarm-id> --role <Role> --handle @<name> --worktree --title <text> --prompt <brief> --json`\n\
           — create a Swarm member task in the Swarm's project. `Role` must be one of\n\
           Planner | Implementer | Tester | Reviewer | Verifier | Researcher | Docs; Breso\n\
           assigns the user-configured harness + model for that role (do not pass --agent/--model)\n\
           and returns `session_id`, `worktree_branch`, `role`, `handle`, `agent_id`, `model`.\n\
         - `Breso team post --team <swarm-id> --author <@handle> --kind <brief|question|result|diff|test|decision> --text <text>`\n\
           — append a post to the Swarm public Board.\n\
         - `Breso team ask --team <swarm-id> --author <@handle> --question <text> --choices '<Option A>|<Option B>' [--task <session-id>] [--json]`\n\
           — create a blocking decision gate for the user; it appears in Needs You / Team detail.\n\
           End your turn after asking; Breso wakes the target session with the user's answer.\n\
         - `Breso team answer --team <swarm-id> --answer <choice> [--question-id <id>] [--json]`\n\
           — answer the Team's pending decision gate from automation or a remote shell.\n\
         - `Breso send <session-id|title> <text> [--no-enter]` — type into a session.\n\
         - `Breso broadcast --targets <id,id,...> <text> [--no-enter] [--json]` — send one message to multiple sessions.\n\
         - `Breso ack <session-id|title>` — explicitly acknowledge/dismiss an Attention (waiting) session\n\
           without sending input to the agent.\n\
         - `Breso events [--since <seq>] [--limit N] [--session <id|title>] [--json]` — recent status\n\
           transitions (sequence + timestamp + status + attention_kind). Use `latest_seq` to poll incrementally.\n\
         - `Breso wait <session-id|title> [--until <states>] [--timeout <secs>] [--json]` — block until the\n\
           session enters a status in `--until` (default `attention,stopped,exited`; timeout 60s; exit 0\n\
           matched, 1 error, 2 timeout/usage). Aliases: done/finished -> attention, working -> running.\n\
         - `Breso tail <session-id|title> [--lines N] [--json]` — read recent plain-text output (default 40 lines).\n\
         - `Breso focus <session-id|title>` — bring Breso to front and focus the session.\n\
         - `Breso --demo` — launch an isolated synthetic fleet showcase (no real terminals/config writes).\n\
         \n\
         ## Deterministic status protocol (OSC 7501)\n\
         Any CLI agent or wrapper can report lifecycle state to Breso via terminal escape sequences\n\
         (BEL or ST terminated):\n\
         `ESC ] 7501 ; state=working`   (aliases: running, busy)\n\
         `ESC ] 7501 ; state=attention` (aliases: blocked, permission, question, error)\n\
         `ESC ] 7501 ; state=done`      (aliases: complete, completed, stop)\n\
         `ESC ] 7501 ; state=idle`      (aliases: clear)\n\
         OSC 9;4 progress sequences (1/3 working, 2/4 attention, 0 done) are also accepted.\n\
         Breso hooks (`Breso --emit-hook`) use the same state names.\n\
         \n\
         ## Practical loop\n\
         1. `Breso list --json` to see running tasks and worktree branches.\n\
         2. `Breso tail <id>` to read output; `Breso send <id> \"...\"` to steer an agent.\n\
         3. `Breso wait <id> --until attention` (or `Breso events --since <seq> --json`) to know when an\n\
            agent needs input instead of busy-polling.\n\
         4. Prefer creating new work with `--worktree` so parallel agents never fight over one checkout.\n"
    );
}

fn print_cli_help() {
    println!(
        "Breso — Native GPU workspace for parallel CLI coding agents\n\
         \n\
         USAGE:\n\
           Breso                                      Launch Breso desktop app\n\
           Breso list [--json]                        List projects & sessions in running Breso\n\
           Breso new --project <name|id|path> [opts]  Create a new agent task (supports --json)\n\
             --agent <id>                             Agent preset id (e.g. claude, codex, agy, shell)\n\
             --title <text>                           Optional task title\n\
             --worktree                               Isolate task in a dedicated Git worktree\n\
             --prompt <text>                          Initial prompt / command to send\n\
             --team <swarm-id>                        Attach as a dynamic member of a running Swarm\n\
             --role <role> --handle <@name>           Swarm member role and handle\n\
             --model <model>                          Optional model override (blank inherits coordinator model)\n\
           Breso team post --team <id> --author <who> --kind <kind> --text <text>\n\
                                                      Post an update to the Swarm Board\n\
           Breso team ask --team <id> --author <who> --question <text> --choices '<A>|<B>'\n\
                                                      Ask the user a blocking decision question\n\
           Breso team answer --team <id> --answer <choice> [--question-id <id>]\n\
                                                      Answer the pending Team decision question\n\
           Breso send <session-id|title> <text>       Send input to a running session\n\
             --no-enter                               Do not append Enter/CR\n\
           Breso tail <session-id|title> [--lines N]  Read recent terminal output (default 40)\n\
           Breso focus <session-id|title>             Focus Breso window and switch to session\n\
           Breso broadcast --targets <id,id> <text>   Send one message to multiple sessions (--json)\n\
           Breso ack <session-id|title>               Acknowledge/dismiss a waiting session\n\
           Breso events [--since N] [--json]          Show recent session status transitions\n\
           Breso wait <id> [--until <states>]         Wait for a session to reach a status (default 60s)\n\
           Breso --skill                              Print the agent-facing control-plane guide\n\
           Breso --demo                               Launch isolated synthetic fleet demo\n"
    );
}

fn run_cli_list(rest: &[String]) -> i32 {
    let json_mode = rest.iter().any(|a| a == "--json");
    match send_ipc_command(&IpcCommand::List) {
        Ok(resp) if resp.ok => {
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&resp.data.unwrap_or(serde_json::Value::Null))
                        .unwrap_or_default()
                );
            } else if let Some(val) = resp.data {
                if let Ok(list) = serde_json::from_value::<IpcListResponse>(val) {
                    if list.sessions.is_empty() {
                        println!("No sessions.");
                    } else {
                        for s in list.sessions {
                            let mark = if s.is_active { "*" } else { " " };
                            let wt = s
                                .worktree_branch
                                .as_deref()
                                .map(|b| format!(" [wt:{b}]"))
                                .unwrap_or_default();
                            println!(
                                "{mark} {}  {:<10} {:<10} {:<18} {}{}",
                                &s.id[..s.id.len().min(8)],
                                s.status,
                                s.agent_id,
                                s.project_name,
                                s.title,
                                wt
                            );
                        }
                    }
                }
            }
            0
        }
        Ok(resp) => {
            eprintln!("breso list error: {}", resp.error.unwrap_or_default());
            1
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn run_cli_new(rest: &[String]) -> i32 {
    let mut project = String::new();
    let mut agent = None;
    let mut title = None;
    let mut worktree = false;
    let mut prompt = None;
    let mut team_id = None;
    let mut role = None;
    let mut handle = None;
    let mut model = None;
    let mut json_mode = false;

    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--project" | "-p" => {
                if let Some(v) = rest.get(i + 1) {
                    project = v.clone();
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--agent" | "-a" => {
                if let Some(v) = rest.get(i + 1) {
                    agent = Some(v.clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--title" | "-t" => {
                if let Some(v) = rest.get(i + 1) {
                    title = Some(v.clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--worktree" | "-w" => {
                worktree = true;
                i += 1;
            }
            "--prompt" => {
                if let Some(v) = rest.get(i + 1) {
                    prompt = Some(v.clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--team" => {
                if let Some(v) = rest.get(i + 1) {
                    team_id = Some(v.clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--role" => {
                if let Some(v) = rest.get(i + 1) {
                    role = Some(v.clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--handle" => {
                if let Some(v) = rest.get(i + 1) {
                    handle = Some(v.clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--model" => {
                if let Some(v) = rest.get(i + 1) {
                    model = Some(v.clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--json" => {
                json_mode = true;
                i += 1;
            }
            other if project.is_empty() && !other.starts_with('-') => {
                project = other.to_string();
                i += 1;
            }
            _ => i += 1,
        }
    }

    if project.is_empty() {
        eprintln!("Usage: Breso new --project <name|id|path> [--agent <id>] [--title <title>] [--worktree] [--prompt <text>] [--team <swarm-id> --role <role> --handle @<name> --model <model>]");
        return 2;
    }

    let req = IpcNewRequest {
        project,
        agent,
        title,
        worktree,
        prompt,
        team_id,
        role,
        handle,
        model,
    };
    match send_ipc_command(&IpcCommand::New(req)) {
        Ok(resp) if resp.ok => {
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&resp.data.unwrap_or(serde_json::Value::Null))
                        .unwrap_or_default()
                );
            } else if let Some(id) = resp
                .data
                .as_ref()
                .and_then(|d| d.get("session_id"))
                .and_then(|v| v.as_str())
            {
                println!("{id}");
            }
            0
        }
        Ok(resp) => {
            eprintln!("breso new error: {}", resp.error.unwrap_or_default());
            1
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn run_cli_send(rest: &[String]) -> i32 {
    let mut no_enter = false;
    let mut json_mode = false;
    let mut pos = Vec::new();
    for a in rest {
        if a == "--no-enter" {
            no_enter = true;
        } else if a == "--json" {
            json_mode = true;
        } else {
            pos.push(a.clone());
        }
    }
    if pos.len() < 2 {
        eprintln!("Usage: Breso send <session-id|title> <text> [--no-enter]");
        return 2;
    }
    let target = pos[0].clone();
    let text = pos[1..].join(" ");
    match send_ipc_command(&IpcCommand::Send(IpcSendRequest {
        target,
        text,
        no_enter,
    })) {
        Ok(resp) if resp.ok => {
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&resp.data.unwrap_or(serde_json::Value::Null))
                        .unwrap_or_default()
                );
            }
            0
        }
        Ok(resp) => {
            eprintln!("breso send error: {}", resp.error.unwrap_or_default());
            1
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn run_cli_ack(rest: &[String]) -> i32 {
    let mut target = String::new();
    let mut json_mode = false;
    for a in rest {
        if a == "--json" {
            json_mode = true;
        } else if target.is_empty() && !a.starts_with('-') {
            target = a.clone();
        }
    }
    if target.is_empty() {
        eprintln!("Usage: Breso ack <session-id|title> [--json]");
        return 2;
    }
    match send_ipc_command(&IpcCommand::Ack(IpcAckRequest { target })) {
        Ok(resp) if resp.ok => {
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&resp.data.unwrap_or(serde_json::Value::Null))
                        .unwrap_or_default()
                );
            }
            0
        }
        Ok(resp) => {
            eprintln!("breso ack error: {}", resp.error.unwrap_or_default());
            1
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn run_cli_broadcast(rest: &[String]) -> i32 {
    let mut targets_raw: Vec<String> = Vec::new();
    let mut no_enter = false;
    let mut json_mode = false;
    let mut text_parts: Vec<String> = Vec::new();
    let mut i = 0;
    let mut after_sep = false;
    while i < rest.len() {
        match rest[i].as_str() {
            "--targets" | "--to" | "-t" => {
                if let Some(v) = rest.get(i + 1) {
                    targets_raw.push(v.clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--no-enter" => {
                no_enter = true;
                i += 1;
            }
            "--json" => {
                json_mode = true;
                i += 1;
            }
            "--" => {
                after_sep = true;
                i += 1;
            }
            other => {
                if !after_sep && other.starts_with('-') {
                    i += 1;
                } else {
                    text_parts.push(other.to_string());
                    i += 1;
                }
            }
        }
    }
    let targets = crate::core::broadcast::normalize_targets(&targets_raw);
    let text = text_parts.join(" ");
    if targets.is_empty() || text.trim().is_empty() {
        eprintln!("Usage: Breso broadcast --targets <id,id,...> <text> [--no-enter] [--json]");
        return 2;
    }
    let req = IpcBroadcastRequest {
        targets,
        text,
        no_enter,
    };
    match send_ipc_command(&IpcCommand::Broadcast(req)) {
        Ok(resp) if resp.ok => {
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&resp.data.unwrap_or(serde_json::Value::Null))
                        .unwrap_or_default()
                );
            } else if let Some(val) = resp.data {
                let delivered = val.get("delivered").and_then(|v| v.as_u64()).unwrap_or(0);
                let total = val.get("total").and_then(|v| v.as_u64()).unwrap_or(0);
                println!("broadcast: {delivered}/{total} delivered");
                if let Some(results) = val.get("results").and_then(|v| v.as_array()) {
                    for r in results {
                        let target = r.get("target").and_then(|v| v.as_str()).unwrap_or("?");
                        let outcome = r.get("outcome").and_then(|v| v.as_str()).unwrap_or("?");
                        if outcome != "delivered" {
                            eprintln!("  {target}: {outcome}");
                        }
                    }
                }
            }
            0
        }
        Ok(resp) => {
            eprintln!("breso broadcast error: {}", resp.error.unwrap_or_default());
            1
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn format_event_age(age_ms: u64) -> String {
    if age_ms < 1_000 {
        "0s".to_string()
    } else if age_ms < 60_000 {
        format!("{}s", age_ms / 1_000)
    } else if age_ms < 3_600_000 {
        format!("{}m", age_ms / 60_000)
    } else {
        format!("{}h", age_ms / 3_600_000)
    }
}

fn run_cli_events(rest: &[String]) -> i32 {
    let mut since = 0u64;
    let mut limit = 50usize;
    let mut session = None;
    let mut json_mode = false;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--since" | "-s" => {
                if let Some(v) = rest.get(i + 1) {
                    since = v.parse().unwrap_or(0);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--limit" | "-n" => {
                if let Some(v) = rest.get(i + 1) {
                    limit = v.parse().unwrap_or(50).clamp(1, 512);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--session" | "--target" => {
                if let Some(v) = rest.get(i + 1) {
                    session = Some(v.clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--json" => {
                json_mode = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    let req = IpcEventsRequest {
        since,
        limit,
        session,
    };
    match send_ipc_command(&IpcCommand::Events(req)) {
        Ok(resp) if resp.ok => {
            let data = resp.data.unwrap_or(serde_json::Value::Null);
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&data).unwrap_or_default()
                );
            } else if let Some(events) = data.get("events").and_then(|v| v.as_array()) {
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                for e in events {
                    let seq = e.get("seq").and_then(|v| v.as_u64()).unwrap_or(0);
                    let age = e
                        .get("ts_ms")
                        .and_then(|v| v.as_u64())
                        .map(|ts| format_event_age(now_ms.saturating_sub(ts)))
                        .unwrap_or_else(|| "?".to_string());
                    let sid = e.get("session_id").and_then(|v| v.as_str()).unwrap_or("");
                    let short = &sid[..sid.len().min(8)];
                    let title = e.get("title").and_then(|v| v.as_str()).unwrap_or("");
                    let status = e.get("status").and_then(|v| v.as_str()).unwrap_or("?");
                    let kind = e
                        .get("attention_kind")
                        .and_then(|v| v.as_str())
                        .map(|k| format!(" ({k})"))
                        .unwrap_or_default();
                    println!("{age:>6} ago  #{seq} {short} {status}{kind} {title}");
                }
            }
            0
        }
        Ok(resp) => {
            eprintln!("breso events error: {}", resp.error.unwrap_or_default());
            1
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn normalize_wait_status(raw: &str) -> Option<&'static str> {
    match raw.trim().to_lowercase().as_str() {
        "starting" => Some("starting"),
        "running" | "working" | "busy" => Some("running"),
        "idle" | "ready" => Some("idle"),
        "attention" | "waiting" | "needs-you" | "needs_you" | "needs" | "approval" | "question"
        | "error" | "done" | "finished" | "complete" | "completed" => Some("attention"),
        "stopped" | "stop" => Some("stopped"),
        "exited" | "exit" => Some("exited"),
        _ => None,
    }
}

fn find_cli_session<'a>(
    sessions: &'a [IpcSessionSummary],
    target: &str,
) -> Option<&'a IpcSessionSummary> {
    if let Some(s) = sessions.iter().find(|s| s.id == target) {
        return Some(s);
    }
    if target.len() >= 4 {
        let prefix_matches: Vec<&IpcSessionSummary> = sessions
            .iter()
            .filter(|s| s.id.starts_with(target))
            .collect();
        if prefix_matches.len() == 1 {
            return Some(prefix_matches[0]);
        }
    }
    let lower = target.to_lowercase();
    let exact: Vec<&IpcSessionSummary> = sessions
        .iter()
        .filter(|s| s.title.to_lowercase() == lower)
        .collect();
    if exact.len() == 1 {
        return Some(exact[0]);
    }
    let partial: Vec<&IpcSessionSummary> = sessions
        .iter()
        .filter(|s| s.title.to_lowercase().contains(&lower))
        .collect();
    if partial.len() == 1 {
        return Some(partial[0]);
    }
    None
}

fn run_cli_wait(rest: &[String]) -> i32 {
    let mut target = String::new();
    let mut until = vec!["attention", "stopped", "exited"];
    let mut timeout_secs = 60u64;
    let mut json_mode = false;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--until" | "-u" => {
                if let Some(v) = rest.get(i + 1) {
                    let mapped: Vec<&'static str> =
                        v.split(',').filter_map(normalize_wait_status).collect();
                    if mapped.is_empty() {
                        eprintln!("Invalid --until value: {v}");
                        return 2;
                    }
                    until = mapped;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--timeout" => {
                if let Some(v) = rest.get(i + 1) {
                    timeout_secs = v.parse().unwrap_or(60).clamp(1, 3600);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--json" => {
                json_mode = true;
                i += 1;
            }
            other if target.is_empty() && !other.starts_with('-') => {
                target = other.to_string();
                i += 1;
            }
            _ => i += 1,
        }
    }
    if target.is_empty() {
        eprintln!(
            "Usage: Breso wait <session-id|title> [--until attention,idle] [--timeout 60] [--json]"
        );
        return 2;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    loop {
        match send_ipc_command(&IpcCommand::List) {
            Ok(resp) if resp.ok => {
                let list = resp
                    .data
                    .and_then(|v| serde_json::from_value::<IpcListResponse>(v).ok());
                let Some(list) = list else {
                    eprintln!("breso wait error: invalid list response");
                    return 1;
                };
                let Some(s) = find_cli_session(&list.sessions, &target).cloned() else {
                    eprintln!("Session not found: {target}");
                    return 1;
                };
                if until.contains(&s.status.as_str()) {
                    if json_mode {
                        println!("{}", serde_json::to_string_pretty(&s).unwrap_or_default());
                    } else {
                        let short = &s.id[..s.id.len().min(8)];
                        println!("{short}  {}  {}", s.status, s.title);
                    }
                    return 0;
                }
                if std::time::Instant::now() >= deadline {
                    if json_mode {
                        println!("{}", serde_json::to_string_pretty(&s).unwrap_or_default());
                    } else {
                        let short = &s.id[..s.id.len().min(8)];
                        println!("{short}  {}  {}", s.status, s.title);
                    }
                    eprintln!("breso wait timed out after {timeout_secs}s");
                    return 2;
                }
            }
            Ok(resp) => {
                eprintln!("breso wait error: {}", resp.error.unwrap_or_default());
                return 1;
            }
            Err(e) => {
                eprintln!("{e}");
                return 1;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

fn run_cli_team(rest: &[String]) -> i32 {
    let Some(action) = rest.first().map(String::as_str) else {
        eprintln!(
            "Usage: Breso team post --team <id> --author <who> --kind <kind> --text <text>\n       Breso team ask --team <id> --author <who> --question <text> --choices \"<A>|<B>\"\n       Breso team answer --team <id> --answer <choice> [--question-id <id>]"
        );
        return 2;
    };
    match action {
        "post" => run_cli_team_post(&rest[1..]),
        "ask" => run_cli_team_ask(&rest[1..]),
        "answer" => run_cli_team_answer(&rest[1..]),
        _ => {
            eprintln!("Unknown team action: {action} (supported: post, ask, answer)");
            2
        }
    }
}

fn run_cli_team_post(rest: &[String]) -> i32 {
    let mut team = String::new();
    let mut author = String::new();
    let mut kind = None;
    let mut text = String::new();
    let mut task_id = None;
    let mut json_mode = false;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--team" => {
                if let Some(v) = rest.get(i + 1) {
                    team = v.clone();
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--author" => {
                if let Some(v) = rest.get(i + 1) {
                    author = v.clone();
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--kind" => {
                if let Some(v) = rest.get(i + 1) {
                    kind = Some(v.clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--text" | "--message" => {
                if let Some(v) = rest.get(i + 1) {
                    text = v.clone();
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--task" => {
                if let Some(v) = rest.get(i + 1) {
                    task_id = Some(v.clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--json" => {
                json_mode = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    if team.is_empty() || author.is_empty() || text.trim().is_empty() {
        eprintln!("Usage: Breso team post --team <id> --author <who> --kind brief --text <text>");
        return 2;
    }
    match send_ipc_command(&IpcCommand::TeamPost(IpcTeamPostRequest {
        team,
        author,
        kind,
        text,
        task_id,
    })) {
        Ok(resp) if resp.ok => {
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&resp.data.unwrap_or(serde_json::Value::Null))
                        .unwrap_or_default()
                );
            } else {
                println!("posted");
            }
            0
        }
        Ok(resp) => {
            eprintln!("breso team error: {}", resp.error.unwrap_or_default());
            1
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn run_cli_team_ask(rest: &[String]) -> i32 {
    let mut team = String::new();
    let mut author = String::new();
    let mut question = String::new();
    let mut choices: Vec<String> = Vec::new();
    let mut task_id = None;
    let mut json_mode = false;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--team" => {
                if let Some(v) = rest.get(i + 1) {
                    team = v.clone();
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--author" => {
                if let Some(v) = rest.get(i + 1) {
                    author = v.clone();
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--question" | "--text" => {
                if let Some(v) = rest.get(i + 1) {
                    question = v.clone();
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--choice" => {
                if let Some(v) = rest.get(i + 1) {
                    let v = v.trim();
                    if !v.is_empty() {
                        choices.push(v.to_string());
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--choices" => {
                if let Some(v) = rest.get(i + 1) {
                    for choice in v.split('|') {
                        let choice = choice.trim();
                        if !choice.is_empty() {
                            choices.push(choice.to_string());
                        }
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--task" => {
                if let Some(v) = rest.get(i + 1) {
                    task_id = Some(v.clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--json" => {
                json_mode = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    if team.is_empty() || author.is_empty() || question.trim().is_empty() || choices.is_empty() {
        eprintln!("Usage: Breso team ask --team <id> --author <who> --question <text> --choices \"<A>|<B>\"");
        return 2;
    }
    match send_ipc_command(&IpcCommand::TeamAsk(IpcTeamAskRequest {
        team,
        author,
        question,
        choices,
        task_id,
    })) {
        Ok(resp) if resp.ok => {
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&resp.data.unwrap_or(serde_json::Value::Null))
                        .unwrap_or_default()
                );
            } else {
                println!("question posted — end your turn and wait for the user's answer");
            }
            0
        }
        Ok(resp) => {
            eprintln!("breso team error: {}", resp.error.unwrap_or_default());
            1
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn run_cli_team_answer(rest: &[String]) -> i32 {
    let mut team = String::new();
    let mut question_id = None;
    let mut answer = String::new();
    let mut json_mode = false;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--team" => {
                if let Some(v) = rest.get(i + 1) {
                    team = v.clone();
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--question-id" | "--question" => {
                if let Some(v) = rest.get(i + 1) {
                    question_id = Some(v.clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--answer" | "--choice" => {
                if let Some(v) = rest.get(i + 1) {
                    answer = v.clone();
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--json" => {
                json_mode = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    if team.is_empty() || answer.trim().is_empty() {
        eprintln!("Usage: Breso team answer --team <id> --answer <choice> [--question-id <id>]");
        return 2;
    }
    match send_ipc_command(&IpcCommand::TeamAnswer(IpcTeamAnswerRequest {
        team,
        question_id,
        answer,
    })) {
        Ok(resp) if resp.ok => {
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&resp.data.unwrap_or(serde_json::Value::Null))
                        .unwrap_or_default()
                );
            } else {
                println!("answer delivered");
            }
            0
        }
        Ok(resp) => {
            eprintln!("breso team error: {}", resp.error.unwrap_or_default());
            1
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn run_cli_tail(rest: &[String]) -> i32 {
    let mut target = String::new();
    let mut lines = 40usize;
    let mut json_mode = false;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--json" => {
                json_mode = true;
                i += 1;
            }
            "--lines" | "-n" => {
                if let Some(v) = rest.get(i + 1) {
                    lines = v.parse().unwrap_or(40).clamp(1, 500);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            other if target.is_empty() && !other.starts_with('-') => {
                target = other.to_string();
                i += 1;
            }
            _ => i += 1,
        }
    }
    if target.is_empty() {
        eprintln!("Usage: Breso tail <session-id|title> [--lines 40]");
        return 2;
    }
    match send_ipc_command(&IpcCommand::Tail(IpcTailRequest { target, lines })) {
        Ok(resp) if resp.ok => {
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&resp.data.unwrap_or(serde_json::Value::Null))
                        .unwrap_or_default()
                );
            } else if let Some(txt) = resp
                .data
                .as_ref()
                .and_then(|d| d.get("output"))
                .and_then(|v| v.as_str())
            {
                println!("{txt}");
            }
            0
        }
        Ok(resp) => {
            eprintln!("breso tail error: {}", resp.error.unwrap_or_default());
            1
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn run_cli_focus(rest: &[String]) -> i32 {
    let Some(target) = rest.first().cloned() else {
        eprintln!("Usage: Breso focus <session-id|title>");
        return 2;
    };
    match send_ipc_command(&IpcCommand::Focus(IpcFocusRequest { target })) {
        Ok(resp) if resp.ok => 0,
        Ok(resp) => {
            eprintln!("breso focus error: {}", resp.error.unwrap_or_default());
            1
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_server_roundtrips_authenticated_commands_and_rejects_missing_token() {
        let ep_path =
            std::env::temp_dir().join(format!("breso-ipc-test-{}.json", uuid::Uuid::new_v4()));
        let (server, rx) = IpcServer::start_with_path(ep_path.clone()).expect("start ipc");

        let handler = thread::spawn(move || {
            let env = rx.recv_timeout(Duration::from_secs(3)).expect("recv env");
            assert!(matches!(env.command, IpcCommand::List));
            let _ = env.reply.send(IpcResponse::ok(IpcListResponse {
                projects: vec![],
                sessions: vec![],
            }));
        });

        // Unauthenticated raw request must get 401
        let mut raw_stream = TcpStream::connect(("127.0.0.1", server.port)).expect("connect raw");
        let bad_req = format!(
            "POST /ipc HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 14\r\nConnection: close\r\n\r\n{{\"cmd\":\"list\"}}",
            server.port
        );
        raw_stream.write_all(bad_req.as_bytes()).unwrap();
        let mut raw_resp = String::new();
        raw_stream.read_to_string(&mut raw_resp).unwrap();
        assert!(raw_resp.starts_with("HTTP/1.1 401"));

        // Authenticated client succeeds
        let resp = send_ipc_command_with_path(&IpcCommand::List, &ep_path).expect("ipc ok");
        assert!(resp.ok);

        handler.join().unwrap();
        server.shutdown();
        assert!(!ep_path.exists());
    }

    #[test]
    fn wait_until_aliases_and_target_matching_work() {
        assert_eq!(normalize_wait_status("working"), Some("running"));
        assert_eq!(normalize_wait_status("done"), Some("attention"));
        assert_eq!(normalize_wait_status("NEEDS-YOU"), Some("attention"));
        assert_eq!(normalize_wait_status("idle"), Some("idle"));
        assert_eq!(normalize_wait_status("bogus"), None);
        let sessions = vec![
            IpcSessionSummary {
                id: "abcdef12-0000".into(),
                project_id: "p".into(),
                project_name: "P".into(),
                title: "Fix checkout".into(),
                agent_id: "claude".into(),
                status: "running".into(),
                cwd: "/tmp".into(),
                is_live: true,
                is_active: false,
                is_ssh: false,
                worktree_branch: None,
                team_id: None,
                team_role: None,
                team_handle: None,
            },
            IpcSessionSummary {
                id: "abcdef99-0000".into(),
                project_id: "p".into(),
                project_name: "P".into(),
                title: "Other".into(),
                agent_id: "codex".into(),
                status: "idle".into(),
                cwd: "/tmp".into(),
                is_live: true,
                is_active: false,
                is_ssh: false,
                worktree_branch: None,
                team_id: None,
                team_role: None,
                team_handle: None,
            },
        ];
        assert_eq!(
            find_cli_session(&sessions, "abcdef12").map(|s| s.id.as_str()),
            Some("abcdef12-0000")
        );
        assert_eq!(
            find_cli_session(&sessions, "fix checkout").map(|s| s.id.as_str()),
            Some("abcdef12-0000")
        );
        assert!(find_cli_session(&sessions, "abcdef").is_none());
    }
}
