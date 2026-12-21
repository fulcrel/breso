use std::io::{Read as _, Write as _};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use uuid::Uuid;

pub const HOOK_TOKEN_ENV: &str = "BRESO_HOOK_TOKEN";
pub const HOOK_TOKEN_HEADER: &str = "x-breso-token";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeterministicStatus {
    Working,
    Attention,
    Done,
    Idle,
}

impl DeterministicStatus {
    pub fn parse_event(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "working" | "running" | "busy" => Some(Self::Working),
            "attention" | "blocked" | "permission" | "question" | "error" => Some(Self::Attention),
            "done" | "complete" | "completed" | "stop" => Some(Self::Done),
            "idle" | "clear" => Some(Self::Idle),
            _ => None,
        }
    }
}

pub type HookCallback = Arc<dyn Fn(&str, Option<u64>, DeterministicStatus) + Send + Sync>;

/// Ultra-lightweight loopback-only (`127.0.0.1:0`) HTTP receiver for session-scoped
/// agent lifecycle hooks (Claude Code `--settings`, Codex `-c notify=...`).
/// Paired with Breso's self-invoked `--emit-hook` fast path for zero external tool
/// dependencies across macOS, Windows, and Linux.
pub struct HookServer {
    pub port: u16,
    pub token: String,
    task: JoinHandle<()>,
}

impl HookServer {
    pub async fn start(on_event: HookCallback) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("Failed binding local hook receiver: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("Failed reading hook receiver address: {e}"))?
            .port();
        let token = Uuid::new_v4().to_string();
        let expected_token = token.clone();
        let limiter = Arc::new(Semaphore::new(32));

        let task = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let Ok(permit) = Arc::clone(&limiter).try_acquire_owned() else {
                            continue;
                        };
                        let tok = expected_token.clone();
                        let cb = Arc::clone(&on_event);
                        tokio::spawn(async move {
                            let _permit = permit;
                            let _ = handle_hook_connection(stream, port, &tok, cb).await;
                        });
                    }
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
        });

        Ok(Self { port, token, task })
    }

    pub fn shutdown(&self) {
        self.task.abort();
    }
}

impl Drop for HookServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Fast-path CLI emitter invoked by agent lifecycle hooks:
/// `Breso --emit-hook --port <p> --sid <id> --run <r> --state <s>`
/// Runs synchronously before GPUI/Tokio startup (~2-5ms) and reads the auth token
/// from `BRESO_HOOK_TOKEN` so secrets never appear in URLs or process argv.
/// Any trailing positional args (such as Codex's JSON notify payload) are ignored.
pub fn emit_hook_from_cli(args: &[String]) -> i32 {
    let mut port: Option<u16> = None;
    let mut sid: Option<String> = None;
    let mut run_id: Option<u64> = None;
    let mut state: Option<String> = None;
    let mut token: Option<String> = std::env::var(HOOK_TOKEN_ENV).ok().filter(|v| !v.is_empty());

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port" if i + 1 < args.len() => {
                port = args[i + 1].parse::<u16>().ok();
                i += 2;
            }
            "--sid" if i + 1 < args.len() => {
                sid = Some(args[i + 1].clone());
                i += 2;
            }
            "--run" if i + 1 < args.len() => {
                run_id = args[i + 1].parse::<u64>().ok();
                i += 2;
            }
            "--state" if i + 1 < args.len() => {
                state = Some(args[i + 1].clone());
                i += 2;
            }
            "--token-file" if i + 1 < args.len() => {
                if token.is_none() {
                    token = std::fs::read_to_string(&args[i + 1])
                        .ok()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                }
                i += 2;
            }
            _ => {
                i += 1;
            }
        }
    }

    let (Some(port), Some(sid), Some(state), Some(token)) = (port, sid, state, token) else {
        return 0;
    };

    // Claude Code's Notification hook forwards both real permission prompts and benign
    // "waiting for input"/auth messages. Only promote actionable permission/approval payloads
    // to Attention; otherwise a finished turn would be mislabeled as needing approval 60s later.
    if state.eq_ignore_ascii_case("attention") {
        use std::io::{IsTerminal, Read as _};
        let stdin = std::io::stdin();
        if !stdin.is_terminal() {
            let mut payload = String::new();
            let _ = stdin.lock().take(8192).read_to_string(&mut payload);
            if !payload.trim().is_empty() && !attention_payload_is_actionable(&payload) {
                return 0;
            }
        }
    }

    let _ = send_hook_sync(port, &token, &sid, run_id, &state);
    0
}

pub fn attention_payload_is_actionable(payload: &str) -> bool {
    let lower = payload.to_lowercase();
    let permission = [
        "permission_prompt",
        "permission",
        "needs your approval",
        "requires approval",
        "needs approval",
        "approve",
        "allow ",
        "run this command",
    ]
    .iter()
    .any(|k| lower.contains(k));
    let benign = ["idle_prompt", "auth_success", "waiting for your input"]
        .iter()
        .any(|k| lower.contains(k));
    permission || (lower.contains("notification") && !benign)
}

pub fn send_hook_sync(
    port: u16,
    token: &str,
    sid: &str,
    run_id: Option<u64>,
    state: &str,
) -> Result<(), String> {
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let mut stream = std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(300))
        .map_err(|e| format!("Hook connect failed: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(350)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(350)));

    let mut query = format!(
        "sid={}&state={}",
        url_encode_simple(sid),
        url_encode_simple(state)
    );
    if let Some(run) = run_id {
        query.push_str(&format!("&run={run}"));
    }

    let req = format!(
        "POST /hook?{query} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Breso-Token: {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("Hook write failed: {e}"))?;
    let _ = stream.flush();

    let mut resp = [0u8; 64];
    let _ = stream.read(&mut resp);
    Ok(())
}

fn url_encode_simple(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

async fn handle_hook_connection(
    mut stream: TcpStream,
    expected_port: u16,
    expected_token: &str,
    on_event: HookCallback,
) -> Result<(), String> {
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    let header_end = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let n = stream
                .read(&mut chunk)
                .await
                .map_err(|e| format!("Hook read failed: {e}"))?;
            if n == 0 {
                return Ok(None);
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                return Ok(Some(pos));
            }
            if buf.len() >= 4096 {
                return Err("Hook request too large".to_string());
            }
        }
    })
    .await
    .map_err(|_| "Hook read timeout".to_string())??;

    let Some(header_end) = header_end else {
        return Ok(());
    };

    let req = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = req.lines();
    let first_line = lines.next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");

    // Only accept POST to prevent accidental GET/<img> SSRF triggers
    if !method.eq_ignore_ascii_case("POST") {
        let _ = stream
            .write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n")
            .await;
        return Ok(());
    }

    let mut host_header: Option<&str> = None;
    let mut header_token: Option<&str> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("host") {
                host_header = Some(val);
            } else if key.eq_ignore_ascii_case(HOOK_TOKEN_HEADER) {
                header_token = Some(val);
            }
        }
    }

    // Reject DNS rebinding attempts: Host must strictly be loopback
    let expected_host_ip = format!("127.0.0.1:{expected_port}");
    let expected_host_local = format!("localhost:{expected_port}");
    let host_ok = host_header.is_some_and(|h| {
        h.eq_ignore_ascii_case(&expected_host_ip)
            || h.eq_ignore_ascii_case(&expected_host_local)
            || h.eq_ignore_ascii_case("127.0.0.1")
            || h.eq_ignore_ascii_case("localhost")
    });
    if !host_ok {
        let _ = stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
            .await;
        return Ok(());
    }

    let Some((path, query)) = target.split_once('?') else {
        let _ = stream
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await;
        return Ok(());
    };
    if path != "/hook" {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
            .await;
        return Ok(());
    }

    let mut sid: Option<String> = None;
    let mut query_token: Option<String> = None;
    let mut state: Option<String> = None;
    let mut run_id: Option<u64> = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            let decoded = percent_encoding::percent_decode_str(v)
                .decode_utf8_lossy()
                .into_owned();
            match k {
                "sid" => sid = Some(decoded),
                "token" => query_token = Some(decoded),
                "state" => state = Some(decoded),
                "run" => run_id = decoded.parse::<u64>().ok(),
                _ => {}
            }
        }
    }

    // Prefer X-Breso-Token header; accept query token fallback for POST compatibility
    let token_valid =
        header_token == Some(expected_token) || query_token.as_deref() == Some(expected_token);
    if !token_valid {
        let _ = stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
            .await;
        return Ok(());
    }

    if let (Some(session_id), Some(status)) = (
        sid.filter(|s| !s.is_empty()),
        state.as_deref().and_then(DeterministicStatus::parse_event),
    ) {
        let _ = tokio::task::spawn_blocking(move || {
            on_event(&session_id, run_id, status);
        })
        .await;
        let _ = stream
            .write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
            .await;
    } else {
        let _ = stream
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[tokio::test]
    async fn hook_server_validates_method_host_header_token_and_fragmented_reads() {
        type RecordedEvent = (String, Option<u64>, DeterministicStatus);
        let events: Arc<Mutex<Vec<RecordedEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let events_cb = Arc::clone(&events);

        let server = HookServer::start(Arc::new(move |sid, run, st| {
            events_cb.lock().unwrap().push((sid.to_string(), run, st));
        }))
        .await
        .unwrap();

        // 1) GET rejected with 405
        let mut s_get = TcpStream::connect(("127.0.0.1", server.port))
            .await
            .unwrap();
        let get_req = format!(
            "GET /hook?sid=abc&state=working HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Breso-Token: {}\r\n\r\n",
            server.port, server.token
        );
        s_get.write_all(get_req.as_bytes()).await.unwrap();
        let mut r = [0u8; 128];
        let n = s_get.read(&mut r).await.unwrap();
        assert!(String::from_utf8_lossy(&r[..n]).contains("405 Method Not Allowed"));

        // 2) DNS rebinding Host rejected with 403
        let mut s_host = TcpStream::connect(("127.0.0.1", server.port))
            .await
            .unwrap();
        let host_req = format!(
            "POST /hook?sid=abc&state=working HTTP/1.1\r\nHost: evil.example:80\r\nX-Breso-Token: {}\r\n\r\n",
            server.token
        );
        s_host.write_all(host_req.as_bytes()).await.unwrap();
        let n = s_host.read(&mut r).await.unwrap();
        assert!(String::from_utf8_lossy(&r[..n]).contains("403 Forbidden"));

        // 3) Wrong token -> 403 Forbidden
        let mut s1 = TcpStream::connect(("127.0.0.1", server.port))
            .await
            .unwrap();
        let bad_req = format!(
            "POST /hook?sid=abc&state=working HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Breso-Token: wrong\r\n\r\n",
            server.port
        );
        s1.write_all(bad_req.as_bytes()).await.unwrap();
        let n1 = s1.read(&mut r).await.unwrap();
        assert!(String::from_utf8_lossy(&r[..n1]).contains("403 Forbidden"));

        // 4) Fragmented TCP writes + valid X-Breso-Token header -> 204 No Content
        let mut s2 = TcpStream::connect(("127.0.0.1", server.port))
            .await
            .unwrap();
        let part1 = format!(
            "POST /hook?sid=sess-42&run=7&state=attention HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n",
            server.port
        );
        let part2 = format!("X-Breso-Token: {}\r\n\r\n", server.token);
        s2.write_all(part1.as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        s2.write_all(part2.as_bytes()).await.unwrap();
        let n2 = s2.read(&mut r).await.unwrap();
        assert!(String::from_utf8_lossy(&r[..n2]).contains("204 No Content"));

        // 5) Fast-path synchronous emitter
        let port = server.port;
        let tok = server.token.clone();
        tokio::task::spawn_blocking(move || {
            send_hook_sync(port, &tok, "sess-sync", Some(9), "done").unwrap();
        })
        .await
        .unwrap();

        let recorded = events.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert_eq!(
            recorded[0],
            (
                "sess-42".to_string(),
                Some(7),
                DeterministicStatus::Attention
            )
        );
        assert_eq!(
            recorded[1],
            ("sess-sync".to_string(), Some(9), DeterministicStatus::Done)
        );

        server.shutdown();
    }

    #[test]
    fn notification_payload_filter_keeps_permission_and_drops_idle() {
        assert!(attention_payload_is_actionable(
            r#"{"notification_type":"permission_prompt","message":"Claude needs your permission to use Bash"}"#
        ));
        assert!(attention_payload_is_actionable(
            r#"{"message":"Allow this command to run?"}"#
        ));
        assert!(!attention_payload_is_actionable(
            r#"{"notification_type":"idle_prompt","message":"Claude is waiting for your input"}"#
        ));
        assert!(!attention_payload_is_actionable(
            r#"{"notification_type":"auth_success"}"#
        ));
    }
}
