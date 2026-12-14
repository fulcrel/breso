use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use uuid::Uuid;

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
/// Requires zero external tools beyond macOS built-in `/usr/bin/curl`.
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

        let task = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let tok = expected_token.clone();
                        let cb = Arc::clone(&on_event);
                        tokio::spawn(async move {
                            let _ = handle_hook_connection(stream, &tok, cb).await;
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

async fn handle_hook_connection(
    mut stream: TcpStream,
    expected_token: &str,
    on_event: HookCallback,
) -> Result<(), String> {
    let mut buf = [0u8; 2048];
    let n = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut buf))
        .await
        .map_err(|_| "Hook read timeout".to_string())?
        .map_err(|e| format!("Hook read failed: {e}"))?;
    if n == 0 {
        return Ok(());
    }

    let req = String::from_utf8_lossy(&buf[..n]);
    let first_line = req.lines().next().unwrap_or("");
    let target = first_line.split_whitespace().nth(1).unwrap_or("");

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

    let mut sid: Option<&str> = None;
    let mut token: Option<&str> = None;
    let mut state: Option<&str> = None;
    let mut run_id: Option<u64> = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "sid" => sid = Some(v),
                "token" => token = Some(v),
                "state" => state = Some(v),
                "run" => run_id = v.parse::<u64>().ok(),
                _ => {}
            }
        }
    }

    if token != Some(expected_token) {
        let _ = stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
            .await;
        return Ok(());
    }

    if let (Some(session_id), Some(status)) = (
        sid.filter(|s| !s.is_empty()).map(str::to_string),
        state.and_then(DeterministicStatus::parse_event),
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
    async fn hook_server_validates_token_and_dispatches_status() {
        type RecordedEvent = (String, Option<u64>, DeterministicStatus);
        let events: Arc<Mutex<Vec<RecordedEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let events_cb = Arc::clone(&events);

        let server = HookServer::start(Arc::new(move |sid, run, st| {
            events_cb.lock().unwrap().push((sid.to_string(), run, st));
        }))
        .await
        .unwrap();

        // 1) Wrong token -> 403 Forbidden
        let mut s1 = TcpStream::connect(("127.0.0.1", server.port))
            .await
            .unwrap();
        s1.write_all(
            b"POST /hook?sid=abc&token=wrong&state=working HTTP/1.1\r\nHost: localhost\r\n\r\n",
        )
        .await
        .unwrap();
        let mut r1 = [0u8; 128];
        let n1 = s1.read(&mut r1).await.unwrap();
        assert!(String::from_utf8_lossy(&r1[..n1]).contains("403 Forbidden"));

        // 2) Valid token + run -> 204 No Content & callback invoked
        let mut s2 = TcpStream::connect(("127.0.0.1", server.port))
            .await
            .unwrap();
        let req = format!(
            "POST /hook?sid=sess-42&run=7&token={}&state=attention HTTP/1.1\r\nHost: localhost\r\n\r\n",
            server.token
        );
        s2.write_all(req.as_bytes()).await.unwrap();
        let mut r2 = [0u8; 128];
        let n2 = s2.read(&mut r2).await.unwrap();
        assert!(String::from_utf8_lossy(&r2[..n2]).contains("204 No Content"));

        let recorded = events.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(
            recorded[0],
            (
                "sess-42".to_string(),
                Some(7),
                DeterministicStatus::Attention
            )
        );

        server.shutdown();
    }
}
