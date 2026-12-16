use crate::platform;
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use std::collections::{HashMap, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const MAX_MOUNTS: usize = 32;
const MAX_REQUEST_BYTES: usize = 16 * 1024;
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;

const PATH_SEGMENT_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

#[derive(Default)]
struct MountTable {
    order: VecDeque<String>,
    roots: HashMap<String, PathBuf>,
}

impl MountTable {
    fn register(&mut self, root_dir: PathBuf) -> String {
        // Reuse existing mount token for the same canonical root directory to avoid churn
        if let Some((existing_tok, _)) = self.roots.iter().find(|(_, p)| *p == &root_dir) {
            return existing_tok.clone();
        }
        let token = uuid::Uuid::new_v4().simple().to_string();
        self.roots.insert(token.clone(), root_dir);
        self.order.push_back(token.clone());
        while self.order.len() > MAX_MOUNTS {
            if let Some(evicted) = self.order.pop_front() {
                self.roots.remove(&evicted);
            }
        }
        token
    }

    fn resolve(&self, token: &str) -> Option<PathBuf> {
        self.roots.get(token).cloned()
    }
}

struct PreviewServerHandle {
    port: u16,
    mounts: Arc<Mutex<MountTable>>,
}

static PREVIEW_SERVER: OnceLock<Result<PreviewServerHandle, String>> = OnceLock::new();

/// Returns true for local files that benefit from live HTTP browser rendering
/// (solving `file://` CORS / ES Module / relative asset errors).
pub fn is_browser_previewable_path(path: &str) -> bool {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    matches!(ext.as_deref(), Some("html" | "htm" | "xhtml" | "svg"))
}

/// Starts (lazily, once per app lifecycle) a loopback-only static file server on `127.0.0.1:0`,
/// mounts the file's parent directory under an unguessable token, and opens the live preview URL
/// in the system default browser.
pub fn open_local_html_preview(file_path: &Path) -> Result<String, String> {
    let url = register_local_preview_url(file_path)?;
    crate::artifacts::open_url_in_browser(&url);
    Ok(url)
}

pub fn register_local_preview_url(file_path: &Path) -> Result<String, String> {
    let server = ensure_server()?;
    register_on_server(server, file_path)
}

fn ensure_server() -> Result<&'static PreviewServerHandle, String> {
    let res = PREVIEW_SERVER.get_or_init(start_preview_server);
    match res {
        Ok(h) => Ok(h),
        Err(e) => Err(e.clone()),
    }
}

fn start_preview_server() -> Result<PreviewServerHandle, String> {
    let std_listener = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("Failed binding local preview server: {e}"))?;
    std_listener
        .set_nonblocking(true)
        .map_err(|e| format!("Failed configuring preview listener: {e}"))?;
    let port = std_listener
        .local_addr()
        .map_err(|e| format!("Failed reading preview port: {e}"))?
        .port();
    let mounts = Arc::new(Mutex::new(MountTable::default()));
    let mounts_bg = mounts.clone();

    std::thread::Builder::new()
        .name("breso-html-preview".to_string())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                let Ok(listener) = TcpListener::from_std(std_listener) else {
                    return;
                };
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        continue;
                    };
                    let m = mounts_bg.clone();
                    tokio::spawn(async move {
                        let _ = handle_preview_connection(stream, port, m).await;
                    });
                }
            });
        })
        .map_err(|e| format!("Failed spawning preview server thread: {e}"))?;

    Ok(PreviewServerHandle { port, mounts })
}

fn register_on_server(server: &PreviewServerHandle, file_path: &Path) -> Result<String, String> {
    let canon_file = platform::canonicalize_clean(file_path)
        .map_err(|e| format!("File not found ({}): {e}", file_path.display()))?;
    if !canon_file.is_file() {
        return Err(format!("Not a regular file: {}", canon_file.display()));
    }
    let parent = canon_file
        .parent()
        .ok_or_else(|| "File has no parent directory".to_string())?
        .to_path_buf();
    let filename = canon_file
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Invalid UTF-8 filename".to_string())?;
    let token = {
        let mut guard = server.mounts.lock().unwrap_or_else(|e| e.into_inner());
        guard.register(parent)
    };
    let encoded_name = utf8_percent_encode(filename, PATH_SEGMENT_ENCODE_SET);
    Ok(format!(
        "http://127.0.0.1:{}/{token}/{encoded_name}",
        server.port
    ))
}

async fn handle_preview_connection(
    mut stream: TcpStream,
    port: u16,
    mounts: Arc<Mutex<MountTable>>,
) -> Result<(), std::io::Error> {
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 2048];
    let header_end = loop {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() >= MAX_REQUEST_BYTES {
            write_simple_response(&mut stream, 431, "Request Header Fields Too Large", b"").await?;
            return Ok(());
        }
    };

    let head = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("");

    if method != "GET" && method != "HEAD" {
        write_simple_response(
            &mut stream,
            405,
            "Method Not Allowed",
            b"Method Not Allowed",
        )
        .await?;
        return Ok(());
    }

    // DNS-rebinding protection: only allow loopback Host headers matching our port
    let mut host_header: Option<&str> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("host") {
                host_header = Some(v.trim());
                break;
            }
        }
    }
    let expected_ip = format!("127.0.0.1:{port}");
    let expected_lh = format!("localhost:{port}");
    let host_ok = host_header.is_some_and(|h| {
        h.eq_ignore_ascii_case(&expected_ip) || h.eq_ignore_ascii_case(&expected_lh)
    });
    if !host_ok {
        write_simple_response(&mut stream, 403, "Forbidden", b"Forbidden host").await?;
        return Ok(());
    }

    let path_only = raw_target.split(['?', '#']).next().unwrap_or("");
    let trimmed = path_only.trim_start_matches('/');
    let (token, rel_raw) = match trimmed.split_once('/') {
        Some((t, r)) => (t, r),
        None => {
            write_simple_response(&mut stream, 404, "Not Found", b"Not Found").await?;
            return Ok(());
        }
    };

    let root = {
        let guard = mounts.lock().unwrap_or_else(|e| e.into_inner());
        guard.resolve(token)
    };
    let Some(root_dir) = root else {
        write_simple_response(&mut stream, 404, "Not Found", b"Mount not found").await?;
        return Ok(());
    };

    let Some(target_file) = resolve_safe_mounted_file(&root_dir, rel_raw) else {
        write_simple_response(&mut stream, 403, "Forbidden", b"Path outside preview root").await?;
        return Ok(());
    };

    let Ok(meta) = std::fs::metadata(&target_file) else {
        write_simple_response(&mut stream, 404, "Not Found", b"Not Found").await?;
        return Ok(());
    };
    if !meta.is_file() {
        write_simple_response(&mut stream, 404, "Not Found", b"Not Found").await?;
        return Ok(());
    }
    if meta.len() > MAX_FILE_BYTES {
        write_simple_response(
            &mut stream,
            413,
            "Payload Too Large",
            b"File exceeds 32 MiB preview limit",
        )
        .await?;
        return Ok(());
    }

    let Ok(body) = std::fs::read(&target_file) else {
        write_simple_response(&mut stream, 500, "Internal Server Error", b"Read failed").await?;
        return Ok(());
    };
    let content_type = mime_type_for_path(&target_file);
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    if method == "GET" {
        stream.write_all(&body).await?;
    }
    stream.flush().await?;
    Ok(())
}

async fn write_simple_response(
    stream: &mut TcpStream,
    code: u16,
    reason: &str,
    body: &[u8],
) -> Result<(), std::io::Error> {
    let header = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await
}

fn resolve_safe_mounted_file(root_dir: &Path, rel_encoded: &str) -> Option<PathBuf> {
    let decoded = percent_decode_str(rel_encoded).decode_utf8().ok()?;
    if decoded.contains('\0') {
        return None;
    }
    let rel_path = Path::new(decoded.as_ref());
    let mut joined = root_dir.to_path_buf();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(seg) => joined.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if joined.is_dir() {
        joined.push("index.html");
    }
    let canon_root = platform::canonicalize_clean(root_dir).ok()?;
    let canon_target = platform::canonicalize_clean(&joined).ok()?;
    if !canon_target.starts_with(&canon_root) {
        return None;
    }
    Some(canon_target)
}

pub(crate) fn mime_type_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("xhtml") => "application/xhtml+xml; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs" | "cjs") => "application/javascript; charset=utf-8",
        Some("json" | "map") => "application/json; charset=utf-8",
        Some("xml") => "application/xml; charset=utf-8",
        Some("txt" | "md") => "text/plain; charset=utf-8",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn identifies_browser_previewable_extensions() {
        assert!(is_browser_previewable_path("/tmp/report.html"));
        assert!(is_browser_previewable_path("/tmp/INDEX.HTM"));
        assert!(is_browser_previewable_path("/tmp/diagram.svg"));
        assert!(!is_browser_previewable_path("/tmp/main.rs"));
        assert!(!is_browser_previewable_path("/tmp/notes.md"));
    }

    #[test]
    fn serves_html_and_relative_assets_while_blocking_traversal_and_bad_host() {
        let dir = std::env::temp_dir().join(format!("breso-preview-{}", uuid::Uuid::new_v4()));
        let sub = dir.join("assets");
        std::fs::create_dir_all(&sub).unwrap();
        let html = dir.join("演示 report.html");
        let js = sub.join("app.mjs");
        std::fs::write(
            &html,
            "<!doctype html><script type=module src='./assets/app.mjs'></script>",
        )
        .unwrap();
        std::fs::write(&js, "export const ok = 42;\n").unwrap();

        let server = start_preview_server().expect("preview server starts");
        let url = register_on_server(&server, &html).expect("registers html mount");
        let parsed = url::Url::parse(&url).unwrap();
        let port = parsed.port().unwrap();
        let path_html = parsed.path().to_string();
        let token = path_html.trim_start_matches('/').split('/').next().unwrap();

        let send_req = |req: &str| -> String {
            let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.write_all(req.as_bytes()).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        };

        // 1) Valid HTML fetch (with CJK + space percent-encoded filename)
        let r1 = send_req(&format!(
            "GET {path_html} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ));
        assert!(r1.starts_with("HTTP/1.1 200 OK"));
        assert!(r1.contains("Content-Type: text/html; charset=utf-8"));
        assert!(r1.contains("Cache-Control: no-store"));
        assert!(r1.contains("app.mjs"));

        // 2) Relative ES module fetch inside same mount
        let r2 = send_req(&format!(
            "GET /{token}/assets/app.mjs HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ));
        assert!(r2.starts_with("HTTP/1.1 200 OK"));
        assert!(r2.contains("Content-Type: application/javascript; charset=utf-8"));
        assert!(r2.contains("export const ok = 42;"));

        // 3) Path traversal rejected
        let r3 = send_req(&format!(
            "GET /{token}/../etc/passwd HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ));
        assert!(r3.starts_with("HTTP/1.1 403 Forbidden"));

        // 4) DNS-rebinding Host header rejected
        let r4 = send_req(&format!(
            "GET {path_html} HTTP/1.1\r\nHost: evil.example.com\r\nConnection: close\r\n\r\n"
        ));
        assert!(r4.starts_with("HTTP/1.1 403 Forbidden"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
