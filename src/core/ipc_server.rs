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
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcCommand {
    List,
    New(IpcNewRequest),
    Send(IpcSendRequest),
    Tail(IpcTailRequest),
    Focus(IpcFocusRequest),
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
            let _ = std::fs::create_dir_all(parent);
        }
        let json = serde_json::to_string_pretty(&endpoint)
            .map_err(|e| format!("Failed serializing ipc.json: {e}"))?;
        std::fs::write(&endpoint_path, json)
            .map_err(|e| format!("Failed writing ipc.json: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ =
                std::fs::set_permissions(&endpoint_path, std::fs::Permissions::from_mode(0o600));
        }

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
                host_ok = v.starts_with("127.0.0.1") || v.starts_with("localhost");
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
        "tail" => Some(run_cli_tail(&args[2..])),
        "focus" => Some(run_cli_focus(&args[2..])),
        "--help" | "-h" | "help" => {
            print_cli_help();
            Some(0)
        }
        _ => None,
    }
}

fn print_cli_help() {
    println!(
        "Breso — Native GPU workspace for parallel CLI coding agents\n\
         \n\
         USAGE:\n\
           Breso                                      Launch Breso desktop app\n\
           Breso list [--json]                        List projects & sessions in running Breso\n\
           Breso new --project <name|id|path> [opts]  Create a new agent task\n\
             --agent <id>                             Agent preset id (e.g. claude, codex, agy, shell)\n\
             --title <text>                           Optional task title\n\
             --worktree                               Isolate task in a dedicated Git worktree\n\
             --prompt <text>                          Initial prompt / command to send\n\
           Breso send <session-id|title> <text>       Send input to a running session\n\
             --no-enter                               Do not append Enter/CR\n\
           Breso tail <session-id|title> [--lines N]  Read recent terminal output (default 40)\n\
           Breso focus <session-id|title>             Focus Breso window and switch to session\n"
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
        eprintln!("Usage: Breso new --project <name|id|path> [--agent <id>] [--title <title>] [--worktree] [--prompt <text>]");
        return 2;
    }

    let req = IpcNewRequest {
        project,
        agent,
        title,
        worktree,
        prompt,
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
    let mut pos = Vec::new();
    for a in rest {
        if a == "--no-enter" {
            no_enter = true;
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
        Ok(resp) if resp.ok => 0,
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

fn run_cli_tail(rest: &[String]) -> i32 {
    let mut target = String::new();
    let mut lines = 40usize;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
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
            if let Some(txt) = resp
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
}
