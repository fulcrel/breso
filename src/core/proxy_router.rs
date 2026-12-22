use crate::models::{AppConfig, ProxyMode, ProxyProbeResult, SystemProxyInfo};
use base64::Engine;
use percent_encoding::percent_decode_str;
use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, RwLock, Semaphore};
use tokio::task::JoinHandle;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpstreamTarget {
    Direct,
    Http {
        host: String,
        port: u16,
        auth_header: Option<String>,
    },
    Socks5 {
        host: String,
        port: u16,
        username: Option<String>,
        password: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct RoutePolicy {
    pub upstream: UpstreamTarget,
    pub no_proxy_rules: Vec<String>,
}

pub struct SessionProxyHandle {
    pub port: u16,
    policy: Arc<RwLock<RoutePolicy>>,
    shutdown_tx: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl SessionProxyHandle {
    pub async fn update_policy(&self, policy: RoutePolicy) {
        let mut guard = self.policy.write().await;
        *guard = policy;
    }

    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        self.task.abort();
    }
}

pub struct ProxyRouterManager {
    handles: RwLock<HashMap<String, Arc<SessionProxyHandle>>>,
}

impl ProxyRouterManager {
    pub fn new() -> Self {
        Self {
            handles: RwLock::new(HashMap::new()),
        }
    }

    pub async fn ensure_session_router(
        &self,
        session_id: &str,
        initial_policy: RoutePolicy,
    ) -> Result<u16, String> {
        {
            let map = self.handles.read().await;
            if let Some(existing) = map.get(session_id) {
                existing.update_policy(initial_policy).await;
                return Ok(existing.port);
            }
        }

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("Failed to bind local proxy listener: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("Failed to inspect local proxy address: {e}"))?
            .port();

        let policy = Arc::new(RwLock::new(initial_policy));
        let policy_for_task = Arc::clone(&policy);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let conn_limiter = Arc::new(Semaphore::new(256));

        let task = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let Ok(permit) = Arc::clone(&conn_limiter).try_acquire_owned() else {
                            continue;
                        };
                        let p = Arc::clone(&policy_for_task);
                        let mut cancel_rx = shutdown_rx.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            tokio::select! {
                                _ = handle_client(stream, p) => {}
                                _ = cancel_rx.wait_for(|v| *v) => {}
                            }
                        });
                    }
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
        });

        let handle = Arc::new(SessionProxyHandle {
            port,
            policy,
            shutdown_tx,
            task,
        });
        let mut map = self.handles.write().await;
        if let Some(existing) = map.get(session_id) {
            // Another concurrent caller won the race; abort our redundant listener
            // and apply our requested policy to the winning router handle.
            let latest = policy_from_handle(&handle).await;
            handle.shutdown();
            let winner_port = existing.port;
            let winner = Arc::clone(existing);
            drop(map);
            winner.update_policy(latest).await;
            return Ok(winner_port);
        }
        map.insert(session_id.to_string(), handle);
        Ok(port)
    }

    pub async fn update_session_policy(
        &self,
        session_id: &str,
        policy: RoutePolicy,
    ) -> Result<(), String> {
        let handle = {
            let map = self.handles.read().await;
            map.get(session_id).cloned()
        };
        if let Some(handle) = handle {
            handle.update_policy(policy).await;
        }
        Ok(())
    }

    pub async fn update_many_policies(&self, updates: Vec<(String, RoutePolicy)>) {
        if updates.is_empty() {
            return;
        }
        let targets: Vec<(Arc<SessionProxyHandle>, RoutePolicy)> = {
            let map = self.handles.read().await;
            updates
                .into_iter()
                .filter_map(|(sid, policy)| map.get(&sid).cloned().map(|h| (h, policy)))
                .collect()
        };
        for (handle, policy) in targets {
            handle.update_policy(policy).await;
        }
    }

    pub async fn remove_session(&self, session_id: &str) {
        let mut map = self.handles.write().await;
        if let Some(handle) = map.remove(session_id) {
            handle.shutdown();
        }
    }

    pub async fn shutdown_all(&self) {
        let mut map = self.handles.write().await;
        for (_, handle) in map.drain() {
            handle.shutdown();
        }
    }
}

/// Parses an upstream URL (`direct`, `http://[user:pass@]host:port`, `https://...`, `socks5://...`)
pub fn parse_upstream_url(raw: &str) -> Result<UpstreamTarget, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("direct") {
        return Ok(UpstreamTarget::Direct);
    }

    let normalized = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };

    let url = Url::parse(&normalized).map_err(|e| format!("Invalid proxy URL '{raw}': {e}"))?;
    let host = url
        .host_str()
        .ok_or_else(|| format!("Proxy URL missing host: '{raw}'"))?
        .trim_matches(['[', ']'])
        .to_string();

    let decoded_user = if url.username().is_empty() {
        None
    } else {
        Some(
            percent_decode_str(url.username())
                .decode_utf8_lossy()
                .into_owned(),
        )
    };
    let decoded_pass = url
        .password()
        .map(|p| percent_decode_str(p).decode_utf8_lossy().into_owned());

    let scheme = url.scheme().to_ascii_lowercase();
    match scheme.as_str() {
        "http" => {
            let port = url.port_or_known_default().unwrap_or(8080);
            let auth_header = if decoded_user.is_some() || decoded_pass.is_some() {
                let creds = format!(
                    "{}:{}",
                    decoded_user.as_deref().unwrap_or(""),
                    decoded_pass.as_deref().unwrap_or("")
                );
                let encoded = base64::engine::general_purpose::STANDARD.encode(creds);
                Some(format!("Basic {encoded}"))
            } else {
                None
            };
            Ok(UpstreamTarget::Http {
                host,
                port,
                auth_header,
            })
        }
        "https" => Err(format!(
            "HTTPS proxy upstream ('{raw}') requires TLS-to-proxy which is not supported; use http:// or socks5:// (HTTPS target traffic is still end-to-end TLS tunneled via CONNECT)."
        )),
        "socks5" | "socks5h" | "socks" => {
            let port = url.port().unwrap_or(1080);
            Ok(UpstreamTarget::Socks5 {
                host,
                port,
                username: decoded_user,
                password: decoded_pass,
            })
        }
        other => Err(format!("Unsupported proxy scheme '{other}' in '{raw}'")),
    }
}

async fn policy_from_handle(handle: &SessionProxyHandle) -> RoutePolicy {
    handle.policy.read().await.clone()
}

/// Resolves a `ProxyMode` + `AppConfig` + `SystemProxyInfo` into a concrete `RoutePolicy`.
pub fn resolve_route_policy(
    mode: &ProxyMode,
    config: &AppConfig,
    system_proxy: &SystemProxyInfo,
) -> Result<(RoutePolicy, Option<String>), String> {
    let mut no_proxy = config.no_proxy_rules.clone();
    for exc in &system_proxy.exceptions {
        if !no_proxy.iter().any(|r| r.eq_ignore_ascii_case(exc)) {
            no_proxy.push(exc.clone());
        }
    }

    match mode {
        ProxyMode::Direct | ProxyMode::InheritShell => Ok((
            RoutePolicy {
                upstream: UpstreamTarget::Direct,
                no_proxy_rules: no_proxy,
            },
            None,
        )),
        ProxyMode::SyncSystem => {
            let upstream = match system_proxy.primary_upstream() {
                Some(url) => parse_upstream_url(&url)?,
                None => UpstreamTarget::Direct,
            };
            Ok((
                RoutePolicy {
                    upstream,
                    no_proxy_rules: no_proxy,
                },
                None,
            ))
        }
        ProxyMode::Custom { profile_id } => {
            let profile = config
                .proxy_profiles
                .iter()
                .find(|p| p.id == *profile_id)
                .ok_or_else(|| format!("Proxy profile not found: {profile_id}"))?;
            let upstream = parse_upstream_url(&profile.upstream_url)?;
            for extra in &profile.no_proxy_extra {
                if !no_proxy.iter().any(|r| r.eq_ignore_ascii_case(extra)) {
                    no_proxy.push(extra.clone());
                }
            }
            Ok((
                RoutePolicy {
                    upstream,
                    no_proxy_rules: no_proxy,
                },
                profile.ca_cert_path.clone(),
            ))
        }
    }
}

/// Mandatory loopback & NO_PROXY host check at the router forwarding layer.
/// Even if a CLI ignores NO_PROXY, loopback & bypass hosts are ALWAYS forced direct.
pub fn should_bypass(host: &str, rules: &[String]) -> bool {
    let h = host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
    if h.is_empty()
        || h == "localhost"
        || h == "127.0.0.1"
        || h == "::1"
        || h == "0.0.0.0"
        || h.starts_with("127.")
        || h.ends_with(".localhost")
    {
        return true;
    }

    for raw_rule in rules {
        // Support comma or semicolon delimited rules (Windows ProxyOverride uses ';')
        for part in raw_rule.split([',', ';']) {
            let r = part.trim().to_ascii_lowercase();
            if r.is_empty() {
                continue;
            }
            if r == "*" {
                return true;
            }
            // Windows WinINet "<local>" bypasses unqualified single-label intranet hostnames
            if r == "<local>" {
                if !h.contains('.') && !h.contains(':') {
                    return true;
                }
                continue;
            }
            // Support macOS scutil ExceptionsList IPv4 prefix rules such as "169.254/16" or "10.0.0.0/8"
            if let Some((net, bits_str)) = r.split_once('/') {
                if let Ok(bits) = bits_str.parse::<u32>() {
                    if ipv4_matches_prefix(&h, net, bits) {
                        return true;
                    }
                }
                continue;
            }
            // Support Windows prefix wildcard rules such as "10.*" or "192.168.*" without
            // letting "10.*" match hostnames like "10.evil.com".
            if let Some(prefix) = r.strip_suffix('*') {
                if !prefix.is_empty() && !prefix.contains('*') && h.starts_with(prefix) {
                    let is_ipv4_prefix = prefix.bytes().all(|b| b.is_ascii_digit() || b == b'.');
                    if !is_ipv4_prefix || h.parse::<std::net::Ipv4Addr>().is_ok() {
                        return true;
                    }
                }
            }
            let cleaned = r.trim_start_matches('*');
            if let Some(bare) = cleaned.strip_prefix('.') {
                if h == bare || h.ends_with(cleaned) {
                    return true;
                }
            } else if h == cleaned || h.ends_with(&format!(".{cleaned}")) {
                return true;
            }
        }
    }
    false
}

fn ipv4_matches_prefix(host: &str, net: &str, bits: u32) -> bool {
    if bits > 32 {
        return false;
    }
    let Ok(host_ip) = host.parse::<std::net::Ipv4Addr>() else {
        return false;
    };
    let mut octets = Vec::with_capacity(4);
    for part in net.split('.') {
        let Ok(val) = part.parse::<u8>() else {
            return false;
        };
        octets.push(val);
    }
    if octets.is_empty() || octets.len() > 4 {
        return false;
    }
    let mut padded = [0u8; 4];
    for (i, &val) in octets.iter().enumerate() {
        padded[i] = val;
    }
    let net_ip = std::net::Ipv4Addr::from(padded);
    if bits == 0 {
        return true;
    }
    let mask = !0u32 << (32 - bits);
    (u32::from(host_ip) & mask) == (u32::from(net_ip) & mask)
}

/// User-triggered connectivity diagnostic probe using the exact same router upstream logic.
pub async fn probe_target(
    upstream: &UpstreamTarget,
    no_proxy_rules: &[String],
    host: &str,
    port: u16,
) -> ProxyProbeResult {
    let target = format!("{host}:{port}");
    let start = Instant::now();
    let effective = if should_bypass(host, no_proxy_rules) {
        &UpstreamTarget::Direct
    } else {
        upstream
    };

    let fut = connect_via_upstream(effective, host, port);
    match tokio::time::timeout(Duration::from_secs(5), fut).await {
        Ok(Ok((mut stream, _))) => {
            let _ = stream.shutdown().await;
            ProxyProbeResult {
                target,
                reachable: true,
                latency_ms: Some(start.elapsed().as_millis() as u64),
                error: None,
            }
        }
        Ok(Err(err)) => ProxyProbeResult {
            target,
            reachable: false,
            latency_ms: None,
            error: Some(err),
        },
        Err(_) => ProxyProbeResult {
            target,
            reachable: false,
            latency_ms: None,
            error: Some("Timed out after 5s".to_string()),
        },
    }
}

const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(15);
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

async fn handle_client(
    mut client: TcpStream,
    policy_lock: Arc<RwLock<RoutePolicy>>,
) -> Result<(), String> {
    let mut header_buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 1024];

    let header_end = tokio::time::timeout(HEADER_READ_TIMEOUT, async {
        loop {
            let n = client
                .read(&mut tmp)
                .await
                .map_err(|e| format!("Client read error: {e}"))?;
            if n == 0 {
                return Ok(None);
            }
            header_buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = find_header_end(&header_buf) {
                return Ok(Some(pos));
            }
            if header_buf.len() > 65_536 {
                return Err("HTTP header too large".to_string());
            }
        }
    })
    .await
    .map_err(|_| "Timed out reading HTTP request header".to_string())??;

    let Some(header_end) = header_end else {
        return Ok(());
    };

    let header_bytes = &header_buf[..header_end];
    let leftover = &header_buf[header_end..];
    let header_text = String::from_utf8_lossy(header_bytes);
    let mut lines = header_text.lines();
    let request_line = lines
        .next()
        .ok_or_else(|| "Empty HTTP request".to_string())?;
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| "Missing HTTP method".to_string())?;
    let target = parts
        .next()
        .ok_or_else(|| "Missing HTTP target".to_string())?;
    let version = parts.next().unwrap_or("HTTP/1.1");

    let policy = policy_lock.read().await.clone();

    if method.eq_ignore_ascii_case("CONNECT") {
        let (target_host, target_port) = split_host_port(target, 443)?;
        let effective = if should_bypass(&target_host, &policy.no_proxy_rules) {
            UpstreamTarget::Direct
        } else {
            policy.upstream.clone()
        };

        let (mut remote, upstream_leftover) =
            match connect_via_upstream(&effective, &target_host, target_port).await {
                Ok(pair) => pair,
                Err(err) => {
                    let resp = format!("{version} 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
                    let _ = client.write_all(resp.as_bytes()).await;
                    return Err(err);
                }
            };

        let ok_resp = format!("{version} 200 Connection Established\r\n\r\n");
        client
            .write_all(ok_resp.as_bytes())
            .await
            .map_err(|e| format!("Failed to reply 200 to CONNECT: {e}"))?;

        if !upstream_leftover.is_empty() {
            client
                .write_all(&upstream_leftover)
                .await
                .map_err(|e| format!("Failed forwarding upstream CONNECT leftover: {e}"))?;
        }

        if !leftover.is_empty() {
            remote
                .write_all(leftover)
                .await
                .map_err(|e| format!("Failed writing leftover bytes: {e}"))?;
        }

        let _ = tokio::io::copy_bidirectional(&mut client, &mut remote).await;
        return Ok(());
    }

    // Plain HTTP request forwarding
    let (target_host, target_port, path_and_query) = parse_plain_http_target(target, &header_text)?;
    let effective = if should_bypass(&target_host, &policy.no_proxy_rules) {
        UpstreamTarget::Direct
    } else {
        policy.upstream.clone()
    };

    match effective {
        UpstreamTarget::Http {
            host: proxy_host,
            port: proxy_port,
            auth_header,
        } => {
            let mut remote = match tokio::time::timeout(
                UPSTREAM_CONNECT_TIMEOUT,
                TcpStream::connect((proxy_host.as_str(), proxy_port)),
            )
            .await
            {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    let resp = format!("{version} 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
                    let _ = client.write_all(resp.as_bytes()).await;
                    return Err(format!("Failed to connect to HTTP upstream: {e}"));
                }
                Err(_) => {
                    let resp =
                        format!("{version} 504 Gateway Timeout\r\nContent-Length: 0\r\n\r\n");
                    let _ = client.write_all(resp.as_bytes()).await;
                    return Err(format!(
                        "Timed out connecting to HTTP upstream {proxy_host}:{proxy_port}"
                    ));
                }
            };
            let rewritten = rewrite_proxy_http_request(&header_text, auth_header.as_deref());
            remote
                .write_all(rewritten.as_bytes())
                .await
                .map_err(|e| format!("Failed forwarding request: {e}"))?;
            if !leftover.is_empty() {
                remote
                    .write_all(leftover)
                    .await
                    .map_err(|e| format!("Failed forwarding body: {e}"))?;
            }
            let _ = tokio::io::copy_bidirectional(&mut client, &mut remote).await;
        }
        UpstreamTarget::Direct | UpstreamTarget::Socks5 { .. } => {
            let (mut remote, upstream_leftover) =
                match connect_via_upstream(&effective, &target_host, target_port).await {
                    Ok(pair) => pair,
                    Err(err) => {
                        let resp =
                            format!("{version} 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
                        let _ = client.write_all(resp.as_bytes()).await;
                        return Err(err);
                    }
                };
            let rewritten =
                rewrite_origin_form_request(method, &path_and_query, version, &header_text);
            remote
                .write_all(rewritten.as_bytes())
                .await
                .map_err(|e| format!("Failed sending origin request: {e}"))?;
            if !leftover.is_empty() {
                remote
                    .write_all(leftover)
                    .await
                    .map_err(|e| format!("Failed sending origin body: {e}"))?;
            }
            if !upstream_leftover.is_empty() {
                client
                    .write_all(&upstream_leftover)
                    .await
                    .map_err(|e| format!("Failed forwarding upstream residual bytes: {e}"))?;
            }
            let _ = tokio::io::copy_bidirectional(&mut client, &mut remote).await;
        }
    }

    Ok(())
}

async fn connect_via_upstream(
    upstream: &UpstreamTarget,
    target_host: &str,
    target_port: u16,
) -> Result<(TcpStream, Vec<u8>), String> {
    tokio::time::timeout(
        UPSTREAM_CONNECT_TIMEOUT,
        connect_via_upstream_inner(upstream, target_host, target_port),
    )
    .await
    .map_err(|_| format!("Timed out connecting to {target_host}:{target_port}"))?
}

async fn connect_via_upstream_inner(
    upstream: &UpstreamTarget,
    target_host: &str,
    target_port: u16,
) -> Result<(TcpStream, Vec<u8>), String> {
    match upstream {
        UpstreamTarget::Direct => TcpStream::connect((target_host, target_port))
            .await
            .map(|s| (s, Vec::new()))
            .map_err(|e| format!("Direct connect to {target_host}:{target_port} failed: {e}")),
        UpstreamTarget::Http {
            host,
            port,
            auth_header,
        } => {
            let mut stream = TcpStream::connect((host.as_str(), *port))
                .await
                .map_err(|e| format!("HTTP proxy connect to {host}:{port} failed: {e}"))?;

            let authority = if target_host.contains(':') && !target_host.starts_with('[') {
                format!("[{target_host}]:{target_port}")
            } else {
                format!("{target_host}:{target_port}")
            };
            let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
            if let Some(auth) = auth_header {
                req.push_str(&format!("Proxy-Authorization: {auth}\r\n"));
            }
            req.push_str("\r\n");

            stream
                .write_all(req.as_bytes())
                .await
                .map_err(|e| format!("Failed sending upstream CONNECT: {e}"))?;

            let mut resp_buf = Vec::with_capacity(512);
            let mut byte = [0u8; 256];
            let header_end = loop {
                let n = stream
                    .read(&mut byte)
                    .await
                    .map_err(|e| format!("Failed reading upstream CONNECT response: {e}"))?;
                if n == 0 {
                    return Err("Upstream HTTP proxy closed during CONNECT".to_string());
                }
                resp_buf.extend_from_slice(&byte[..n]);
                if let Some(pos) = find_header_end(&resp_buf) {
                    break pos;
                }
                if resp_buf.len() > 16_384 {
                    return Err("Upstream HTTP proxy response too large".to_string());
                }
            };

            let resp_text = String::from_utf8_lossy(&resp_buf[..header_end]);
            let status_line = resp_text.lines().next().unwrap_or("");
            let status_code = status_line.split_whitespace().nth(1).unwrap_or("");
            if status_code != "200" {
                return Err(format!(
                    "Upstream HTTP proxy rejected CONNECT: {status_line}"
                ));
            }
            let residual = resp_buf[header_end..].to_vec();
            Ok((stream, residual))
        }
        UpstreamTarget::Socks5 {
            host,
            port,
            username,
            password,
        } => socks5_connect(
            host,
            *port,
            username.as_deref(),
            password.as_deref(),
            target_host,
            target_port,
        )
        .await
        .map(|s| (s, Vec::new())),
    }
}

/// Pure async RFC 1928 SOCKS5 tunnel client (supports No-Auth and Username/Password).
async fn socks5_connect(
    proxy_host: &str,
    proxy_port: u16,
    username: Option<&str>,
    password: Option<&str>,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, String> {
    let mut stream = TcpStream::connect((proxy_host, proxy_port))
        .await
        .map_err(|e| format!("SOCKS5 connect to {proxy_host}:{proxy_port} failed: {e}"))?;

    let has_auth = username.is_some() || password.is_some();
    let greeting: Vec<u8> = if has_auth {
        vec![0x05, 0x01, 0x02]
    } else {
        vec![0x05, 0x01, 0x00]
    };
    stream
        .write_all(&greeting)
        .await
        .map_err(|e| format!("SOCKS5 greeting write failed: {e}"))?;

    let mut choice = [0u8; 2];
    stream
        .read_exact(&mut choice)
        .await
        .map_err(|e| format!("SOCKS5 greeting read failed: {e}"))?;

    if choice[0] != 0x05 {
        return Err(format!("Invalid SOCKS5 version: {}", choice[0]));
    }
    match choice[1] {
        0x00 => {}
        0x02 => {
            let user = username.unwrap_or("").as_bytes();
            let pass = password.unwrap_or("").as_bytes();
            if user.len() > 255 || pass.len() > 255 {
                return Err("SOCKS5 credentials exceed 255 bytes".to_string());
            }
            let mut auth_req = Vec::with_capacity(3 + user.len() + pass.len());
            auth_req.push(0x01);
            auth_req.push(user.len() as u8);
            auth_req.extend_from_slice(user);
            auth_req.push(pass.len() as u8);
            auth_req.extend_from_slice(pass);
            stream
                .write_all(&auth_req)
                .await
                .map_err(|e| format!("SOCKS5 auth write failed: {e}"))?;
            let mut auth_resp = [0u8; 2];
            stream
                .read_exact(&mut auth_resp)
                .await
                .map_err(|e| format!("SOCKS5 auth read failed: {e}"))?;
            if auth_resp[1] != 0x00 {
                return Err("SOCKS5 authentication rejected".to_string());
            }
        }
        method => return Err(format!("Unsupported SOCKS5 auth method: {method}")),
    }

    let clean_host = target_host.trim_matches(['[', ']']);
    let mut req = Vec::with_capacity(24);
    if let Ok(v4) = clean_host.parse::<Ipv4Addr>() {
        req.extend_from_slice(&[0x05, 0x01, 0x00, 0x01]);
        req.extend_from_slice(&v4.octets());
    } else if let Ok(v6) = clean_host.parse::<Ipv6Addr>() {
        req.extend_from_slice(&[0x05, 0x01, 0x00, 0x04]);
        req.extend_from_slice(&v6.octets());
    } else {
        let host_bytes = clean_host.as_bytes();
        if host_bytes.len() > 255 {
            return Err("Target hostname too long for SOCKS5".to_string());
        }
        req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, host_bytes.len() as u8]);
        req.extend_from_slice(host_bytes);
    }
    req.extend_from_slice(&target_port.to_be_bytes());
    stream
        .write_all(&req)
        .await
        .map_err(|e| format!("SOCKS5 CONNECT write failed: {e}"))?;

    let mut head = [0u8; 4];
    stream
        .read_exact(&mut head)
        .await
        .map_err(|e| format!("SOCKS5 CONNECT read failed: {e}"))?;
    if head[0] != 0x05 || head[1] != 0x00 {
        return Err(format!("SOCKS5 CONNECT rejected with code {}", head[1]));
    }

    match head[3] {
        0x01 => {
            let mut skip = [0u8; 6];
            stream
                .read_exact(&mut skip)
                .await
                .map_err(|e| format!("SOCKS5 IPv4 reply read failed: {e}"))?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream
                .read_exact(&mut len)
                .await
                .map_err(|e| format!("SOCKS5 domain len read failed: {e}"))?;
            let mut skip = vec![0u8; len[0] as usize + 2];
            stream
                .read_exact(&mut skip)
                .await
                .map_err(|e| format!("SOCKS5 domain reply read failed: {e}"))?;
        }
        0x04 => {
            let mut skip = [0u8; 18];
            stream
                .read_exact(&mut skip)
                .await
                .map_err(|e| format!("SOCKS5 IPv6 reply read failed: {e}"))?;
        }
        atyp => return Err(format!("Unknown SOCKS5 ATYP: {atyp}")),
    }

    Ok(stream)
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

fn split_host_port(target: &str, default_port: u16) -> Result<(String, u16), String> {
    if let Some(rest) = target.strip_prefix('[') {
        let (ipv6, port_part) = rest
            .split_once(']')
            .ok_or_else(|| format!("Invalid IPv6 target: {target}"))?;
        let port = port_part
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(default_port);
        return Ok((ipv6.to_string(), port));
    }
    if let Some((host, port_str)) = target.rsplit_once(':') {
        if let Ok(port) = port_str.parse::<u16>() {
            return Ok((host.to_string(), port));
        }
    }
    Ok((target.to_string(), default_port))
}

fn parse_plain_http_target(
    target: &str,
    header_text: &str,
) -> Result<(String, u16, String), String> {
    if target.starts_with("http://") || target.starts_with("https://") {
        let url = Url::parse(target).map_err(|e| format!("Invalid HTTP target URL: {e}"))?;
        let host = url
            .host_str()
            .ok_or_else(|| "Missing host in HTTP target".to_string())?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        let port = url.port_or_known_default().unwrap_or(80);
        let mut path = url.path().to_string();
        if let Some(q) = url.query() {
            path.push('?');
            path.push_str(q);
        }
        return Ok((host, port, path));
    }

    let host_header = header_text
        .lines()
        .skip(1)
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            if k.trim().eq_ignore_ascii_case("host") {
                Some(v.trim().to_string())
            } else {
                None
            }
        })
        .ok_or_else(|| "Missing Host header in plain HTTP request".to_string())?;

    let (host, port) = split_host_port(&host_header, 80)?;
    Ok((host, port, target.to_string()))
}

/// Rewrites a plain HTTP proxy request so every request forces `Connection: close`
/// (preventing keep-alive reuse from bypassing per-request NO_PROXY/auth/policy checks).
fn rewrite_proxy_http_request(header_text: &str, auth: Option<&str>) -> String {
    let mut lines = header_text.lines();
    let Some(first) = lines.next() else {
        return header_text.to_string();
    };
    let mut out = String::with_capacity(header_text.len() + 64);
    out.push_str(first);
    out.push_str("\r\n");
    let mut has_auth = false;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("connection:") || lower.starts_with("proxy-connection:") {
            continue;
        }
        if lower.starts_with("proxy-authorization:") {
            has_auth = true;
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    if let (Some(auth_val), false) = (auth, has_auth) {
        out.push_str(&format!("Proxy-Authorization: {auth_val}\r\n"));
    }
    out.push_str("Connection: close\r\nProxy-Connection: close\r\n\r\n");
    out
}

fn rewrite_origin_form_request(
    method: &str,
    path: &str,
    version: &str,
    header_text: &str,
) -> String {
    let mut out = format!("{method} {path} {version}\r\n");
    for line in header_text.lines().skip(1) {
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("connection:")
            || lower.starts_with("proxy-connection:")
            || lower.starts_with("proxy-authorization:")
        {
            continue;
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    out.push_str("Connection: close\r\n\r\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bypasses_loopback_and_domain_rules() {
        let rules = vec![
            ".internal.corp".to_string(),
            "git.company.local".to_string(),
        ];
        assert!(should_bypass("127.0.0.1", &rules));
        assert!(should_bypass("localhost", &rules));
        assert!(should_bypass("::1", &rules));
        assert!(should_bypass("api.internal.corp", &rules));
        assert!(should_bypass("internal.corp", &rules));
        assert!(should_bypass("git.company.local", &rules));
        assert!(!should_bypass("api.anthropic.com", &rules));
        assert!(!should_bypass("api.openai.com", &rules));

        // IPv4 prefix wildcards must not match hostnames starting with digits.
        let ip_rules = vec!["10.*".to_string()];
        assert!(should_bypass("10.0.1.5", &ip_rules));
        assert!(!should_bypass("10.evil.com", &ip_rules));

        // Plain HTTP IPv6 target strips brackets cleanly for TcpStream::connect.
        let (host, port, path) = parse_plain_http_target("http://[::1]:8080/health", "").unwrap();
        assert_eq!(host, "::1");
        assert_eq!(port, 8080);
        assert_eq!(path, "/health");
    }

    #[test]
    fn parses_http_socks5_and_direct_upstreams() {
        assert_eq!(
            parse_upstream_url("direct").unwrap(),
            UpstreamTarget::Direct
        );
        assert_eq!(parse_upstream_url("").unwrap(), UpstreamTarget::Direct);

        match parse_upstream_url("http://user:secret@127.0.0.1:7897").unwrap() {
            UpstreamTarget::Http {
                host,
                port,
                auth_header,
            } => {
                assert_eq!(host, "127.0.0.1");
                assert_eq!(port, 7897);
                assert!(auth_header.unwrap().starts_with("Basic "));
            }
            other => panic!("Expected Http, got {other:?}"),
        }

        match parse_upstream_url("socks5://127.0.0.1:1080").unwrap() {
            UpstreamTarget::Socks5 {
                host,
                port,
                username,
                password,
            } => {
                assert_eq!(host, "127.0.0.1");
                assert_eq!(port, 1080);
                assert!(username.is_none());
                assert!(password.is_none());
            }
            other => panic!("Expected Socks5, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn local_router_tunnels_connect_to_loopback_echo_server() {
        let echo_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let echo_port = echo_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut s, _)) = echo_listener.accept().await {
                let mut buf = [0u8; 64];
                if let Ok(n) = s.read(&mut buf).await {
                    let _ = s.write_all(&buf[..n]).await;
                }
            }
        });

        let manager = ProxyRouterManager::new();
        // Configure an unreachable fake HTTP proxy to prove loopback is STILL bypassed directly
        let port = manager
            .ensure_session_router(
                "test-sess",
                RoutePolicy {
                    upstream: UpstreamTarget::Http {
                        host: "192.0.2.1".to_string(),
                        port: 9999,
                        auth_header: None,
                    },
                    no_proxy_rules: vec!["localhost".to_string()],
                },
            )
            .await
            .unwrap();

        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let req = format!(
            "CONNECT 127.0.0.1:{echo_port} HTTP/1.1\r\nHost: 127.0.0.1:{echo_port}\r\n\r\n"
        );
        client.write_all(req.as_bytes()).await.unwrap();

        let mut resp = [0u8; 128];
        let n = client.read(&mut resp).await.unwrap();
        let resp_str = String::from_utf8_lossy(&resp[..n]);
        assert!(resp_str.contains("200 Connection Established"));

        client.write_all(b"ping-breso").await.unwrap();
        let mut echo = [0u8; 32];
        let en = client.read(&mut echo).await.unwrap();
        assert_eq!(&echo[..en], b"ping-breso");

        manager.shutdown_all().await;
    }

    #[test]
    fn bypasses_macos_scutil_ipv4_cidr_rules() {
        let rules = vec![
            "169.254/16".to_string(),
            "10.0.0.0/8".to_string(),
            "10.foo.0.0/8".to_string(),
        ];
        assert!(should_bypass("169.254.10.2", &rules));
        assert!(should_bypass("10.24.0.5", &rules));
        assert!(!should_bypass("172.16.0.1", &rules));
        assert!(!should_bypass("api.openai.com", &rules));
        assert!(!ipv4_matches_prefix("10.0.0.1", "10.foo.0.0", 8));
    }

    #[test]
    fn decodes_percent_encoded_proxy_auth_and_ipv6_hosts() {
        match parse_upstream_url("http://alice%40corp:p%40ss%3A1@[::1]:7897").unwrap() {
            UpstreamTarget::Http {
                host,
                port,
                auth_header,
            } => {
                assert_eq!(host, "::1");
                assert_eq!(port, 7897);
                let expected = format!(
                    "Basic {}",
                    base64::engine::general_purpose::STANDARD.encode("alice@corp:p@ss:1")
                );
                assert_eq!(auth_header.as_deref(), Some(expected.as_str()));
            }
            other => panic!("Expected Http, got {other:?}"),
        }

        let rewritten = rewrite_proxy_http_request(
            "GET http://example.com/a HTTP/1.1\r\nHost: example.com\r\nConnection: keep-alive\r\n\r\n",
            Some("Basic dGVzdA=="),
        );
        assert!(rewritten.contains("Connection: close\r\n"));
        assert!(rewritten.contains("Proxy-Authorization: Basic dGVzdA==\r\n"));
        assert!(!rewritten.contains("keep-alive"));
    }

    #[test]
    fn bypasses_windows_proxy_override_and_rejects_https_upstream() {
        let rules = vec!["*.corp.local;10.*;<local>".to_string()];
        assert!(should_bypass("intranet", &rules));
        assert!(should_bypass("10.1.2.3", &rules));
        assert!(should_bypass("git.corp.local", &rules));
        assert!(!should_bypass("api.anthropic.com", &rules));
        assert!(parse_upstream_url("https://proxy.corp:8443").is_err());
    }

    #[tokio::test]
    async fn preserves_coalesced_bytes_after_upstream_connect_200() {
        // Simulated upstream HTTP proxy that sends 200 + first payload bytes in one TCP write
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut s, _)) = upstream_listener.accept().await {
                let mut req = [0u8; 512];
                let _ = s.read(&mut req).await;
                let _ = s
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\nHELLO_TLS_FIRST_BYTES")
                    .await;
            }
        });

        let (mut stream, residual) = connect_via_upstream(
            &UpstreamTarget::Http {
                host: "127.0.0.1".to_string(),
                port: upstream_port,
                auth_header: None,
            },
            "example.com",
            443,
        )
        .await
        .unwrap();

        let mut full = residual;
        let mut tail = [0u8; 64];
        if let Ok(n) = stream.read(&mut tail).await {
            full.extend_from_slice(&tail[..n]);
        }
        assert_eq!(full, b"HELLO_TLS_FIRST_BYTES");
    }
}
