//! Zero-server Mobile Remote Control engine for Breso.
//!
//! Architecture:
//! - Embedded Mobile-first PWA served directly from the Breso binary (`remote_pwa.html`).
//! - Pure-Rust async HTTP + RFC 6455 WebSocket server on Tokio (zero extra crate dependencies).
//! - One-time 256-bit QR / 8-char pairing code -> HttpOnly device bearer cookie (only SHA-256 hash stored).
//! - Pluggable `RemoteTransportKind`: Cloudflare Quick Tunnel (4G/5G zero-app), Tailscale, LAN Direct, Custom URL.
//! - Direct non-blocking PTY broadcast streaming from `SessionManager` (NEVER resizes desktop PTY).

use crate::models::{
    PairedMobileDevice, RemoteAccessMode, RemoteControlConfig, RemoteTransportKind, UiLanguage,
};
use crate::platform;
use crate::session_manager::SessionManager;
use base64::Engine as _;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::net::{SocketAddr, UdpSocket};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

const PWA_HTML: &str = include_str!("remote_pwa.html");

const MANIFEST_JSON: &str = r##"{
  "name": "Breso Remote",
  "short_name": "Breso",
  "start_url": "/",
  "display": "standalone",
  "background_color": "#0b0e13",
  "theme_color": "#0d1015",
  "icons": [
    { "src": "/icon.svg", "sizes": "any", "type": "image/svg+xml", "purpose": "any maskable" }
  ]
}"##;

const ICON_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128">
  <rect width="128" height="128" rx="28" fill="#0d1117"/>
  <rect x="6" y="6" width="116" height="116" rx="24" fill="none" stroke="#22c55e" stroke-opacity="0.35" stroke-width="3"/>
  <path d="M36 42 L62 64 L36 86" fill="none" stroke="#f8fafc" stroke-width="11" stroke-linecap="round" stroke-linejoin="round"/>
  <rect x="68" y="79" width="28" height="10" rx="4" fill="#22c55e"/>
</svg>"##;

const PAIRING_TTL_SECS: u64 = 300; // 5 minutes
const MAX_PAIR_FAILURES: u32 = 5;
const PAIR_LOCKOUT_SECS: u64 = 60;

#[derive(Clone, Debug, Default)]
pub struct RemoteToolAvailability {
    pub cloudflared_path: Option<String>,
    pub tailscale_path: Option<String>,
    pub tailscale_dns_name: Option<String>,
    pub tailscale_ip: Option<String>,
    pub lan_ip: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteServerPhase {
    Stopped,
    Starting,
    Running,
    Error(String),
}

#[derive(Clone, Debug)]
pub struct PairingTicket {
    pub qr_code: String,
    pub short_code: String,
    pub expires_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteStatusHint {
    DownloadingTunnel,
    ConnectingTunnel,
    LivePublic,
    LiveLanFallback,
    LiveLanOnly,
}

#[derive(Clone, Debug)]
pub struct RemoteServerSnapshot {
    pub phase: RemoteServerPhase,
    pub status_hint: RemoteStatusHint,
    pub public_url: Option<String>,
    pub pairing_url: Option<String>,
    pub short_code: Option<String>,
    pub connected_device_ids: HashSet<String>,
    pub paired_devices: Vec<PairedMobileDevice>,
    pub devices_dirty_gen: u64,
}

#[derive(Debug)]
pub enum RemoteAction {
    GetState {
        device_name: String,
        access_mode: RemoteAccessMode,
    },
    GetSessionArtifacts {
        session_id: String,
    },
    GetSessionDiff {
        session_id: String,
        rel_path: String,
        abs_path: String,
        kind_code: String,
    },
    GetSessionFile {
        session_id: String,
        path: String,
    },
    ResumeSession {
        session_id: String,
    },
    FocusSession {
        session_id: String,
    },
    NewTask {
        project_id: String,
        agent_id: String,
        use_worktree: bool,
        prompt: Option<String>,
    },
}

pub struct RemoteActionEnvelope {
    pub action: RemoteAction,
    pub reply: tokio::sync::oneshot::Sender<serde_json::Value>,
}

struct AuthState {
    devices: Vec<PairedMobileDevice>,
    ticket: Option<PairingTicket>,
    failed_attempts: u32,
    locked_until: u64,
    connected_counts: HashMap<String, usize>,
    language: UiLanguage,
    default_access_mode: RemoteAccessMode,
    devices_dirty_gen: u64,
    auth_epoch: u64,
}

impl AuthState {
    fn new(config: &RemoteControlConfig, language: UiLanguage) -> Self {
        let mut s = Self {
            devices: config.paired_devices.clone(),
            ticket: None,
            failed_attempts: 0,
            locked_until: 0,
            connected_counts: HashMap::new(),
            language,
            default_access_mode: config.default_access_mode,
            devices_dirty_gen: 0,
            auth_epoch: 1,
        };
        s.mint_new_ticket();
        s
    }

    fn mint_new_ticket(&mut self) -> PairingTicket {
        let qr_code = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        // 8-char unambiguous uppercase alphanumeric code formatted XXXX-XXXX
        const ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
        let raw_bytes = uuid::Uuid::new_v4();
        let bytes = raw_bytes.as_bytes();
        let mut short = String::with_capacity(9);
        for (idx, &b) in bytes.iter().take(8).enumerate() {
            if idx == 4 {
                short.push('-');
            }
            short.push(ALPHABET[(b as usize) % ALPHABET.len()] as char);
        }
        let ticket = PairingTicket {
            qr_code,
            short_code: short,
            expires_at: now_secs() + PAIRING_TTL_SECS,
        };
        self.ticket = Some(ticket.clone());
        ticket
    }

    fn verify_cookie_token(&mut self, token: &str, client_ip: &str) -> Option<PairedMobileDevice> {
        let candidate_hash = sha256_hex(token.as_bytes());
        let now = now_secs();
        for dev in &mut self.devices {
            if constant_time_eq(dev.token_hash.as_bytes(), candidate_hash.as_bytes()) {
                if now.saturating_sub(dev.last_seen_at) >= 15 || dev.last_ip != client_ip {
                    dev.last_seen_at = now;
                    if !client_ip.is_empty() {
                        dev.last_ip = client_ip.to_string();
                    }
                    self.devices_dirty_gen += 1;
                }
                return Some(dev.clone());
            }
        }
        None
    }

    fn verify_device_still_valid(&self, device_id: &str) -> Option<PairedMobileDevice> {
        self.devices.iter().find(|d| d.id == device_id).cloned()
    }

    fn attempt_pair(
        &mut self,
        submitted_code: &str,
        device_name: &str,
        client_ip: &str,
    ) -> Result<(String, PairedMobileDevice), String> {
        let now = now_secs();
        if self.locked_until > now {
            let rem = self.locked_until - now;
            return Err(format!("Too many failed attempts. Try again in {rem}s."));
        }
        let Some(ref ticket) = self.ticket else {
            return Err("Pairing code expired or already used. Refresh QR on desktop.".to_string());
        };
        if now > ticket.expires_at {
            self.ticket = None;
            return Err("Pairing code expired. Refresh QR on desktop.".to_string());
        }

        let norm_sub = submitted_code
            .trim()
            .replace(['-', ' '], "")
            .to_ascii_lowercase();
        let norm_qr = ticket.qr_code.to_ascii_lowercase();
        let norm_short = ticket.short_code.replace('-', "").to_ascii_lowercase();

        let matched = constant_time_eq(norm_sub.as_bytes(), norm_qr.as_bytes())
            || constant_time_eq(norm_sub.as_bytes(), norm_short.as_bytes());

        if !matched {
            self.failed_attempts += 1;
            if self.failed_attempts >= MAX_PAIR_FAILURES {
                self.failed_attempts = 0;
                self.locked_until = now + PAIR_LOCKOUT_SECS;
                return Err("Too many failed attempts. Pairing locked for 60s.".to_string());
            }
            return Err("Invalid pairing code.".to_string());
        }

        // Consume one-time ticket immediately and mint a new 256-bit device bearer token
        self.ticket = None;
        self.failed_attempts = 0;
        let raw_token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let clean_name = sanitize_device_name(device_name);
        let device = PairedMobileDevice {
            id: uuid::Uuid::new_v4().to_string(),
            name: clean_name,
            token_hash: sha256_hex(raw_token.as_bytes()),
            access_mode: self.default_access_mode,
            created_at: now,
            last_seen_at: now,
            last_ip: client_ip.to_string(),
        };
        self.devices.insert(0, device.clone());
        // Cap stored paired devices to 16
        if self.devices.len() > 16 {
            self.devices.truncate(16);
        }
        self.devices_dirty_gen += 1;
        Ok((raw_token, device))
    }
}

struct ServerShared {
    auth: Mutex<AuthState>,
    phase: Mutex<RemoteServerPhase>,
    status_hint: Mutex<RemoteStatusHint>,
    public_url: Mutex<Option<String>>,
    sessions: Arc<SessionManager>,
    action_tx: mpsc::Sender<RemoteActionEnvelope>,
    stop: AtomicBool,
    stop_notify: Notify,
    auth_notify: Notify,
    ui_version: Arc<AtomicU64>,
}

struct TunnelGuard {
    child: Option<Child>,
    used_tailscale_serve: bool,
    tailscale_bin: Option<String>,
    sleep_child: Option<Child>,
}

impl TunnelGuard {
    fn shutdown(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(mut sc) = self.sleep_child.take() {
            let _ = sc.kill();
            let _ = sc.wait();
        }
        if self.used_tailscale_serve {
            self.used_tailscale_serve = false;
            if let Some(ref ts) = self.tailscale_bin {
                let _ = platform::background_command(ts)
                    .args(["serve", "reset"])
                    .output();
            }
        }
    }
}

impl Drop for TunnelGuard {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Active mobile remote control server instance owned by `BresoWorkspace`.
/// Dropping it cleanly stops the HTTP/WS listener, terminates any tunnel process, and releases sleep guards.
pub struct RemoteControlHandle {
    shared: Arc<ServerShared>,
    tunnel: Arc<Mutex<TunnelGuard>>,
}

impl RemoteControlHandle {
    pub fn start(
        runtime: &Arc<tokio::runtime::Runtime>,
        config: &RemoteControlConfig,
        language: UiLanguage,
        sessions: Arc<SessionManager>,
        ui_version: Arc<AtomicU64>,
    ) -> Result<(Self, mpsc::Receiver<RemoteActionEnvelope>), String> {
        let transport = config.preferred_transport;
        // Bind `0.0.0.0:0` for CloudflareTunnel & LanDirect so seamless Wi-Fi LAN fallback works
        // without restarting the server (every endpoint is gated by one-time QR / 256-bit token).
        let bind_addr = match transport {
            RemoteTransportKind::LanDirect | RemoteTransportKind::CloudflareTunnel => "0.0.0.0:0",
            RemoteTransportKind::Tailscale | RemoteTransportKind::CustomUrl => "127.0.0.1:0",
        };

        let std_listener = std::net::TcpListener::bind(bind_addr)
            .map_err(|e| format!("Failed binding remote control listener: {e}"))?;
        std_listener
            .set_nonblocking(true)
            .map_err(|e| format!("Failed configuring listener: {e}"))?;
        let local_port = std_listener
            .local_addr()
            .map_err(|e| format!("Failed reading listener port: {e}"))?
            .port();

        let (action_tx, action_rx) = mpsc::channel::<RemoteActionEnvelope>();

        let shared = Arc::new(ServerShared {
            auth: Mutex::new(AuthState::new(config, language)),
            phase: Mutex::new(RemoteServerPhase::Starting),
            status_hint: Mutex::new(RemoteStatusHint::ConnectingTunnel),
            public_url: Mutex::new(None),
            sessions,
            action_tx,
            stop: AtomicBool::new(false),
            stop_notify: Notify::new(),
            auth_notify: Notify::new(),
            ui_version: Arc::clone(&ui_version),
        });

        let sleep_child = if config.prevent_sleep_while_active {
            spawn_sleep_inhibitor()
        } else {
            None
        };
        let tunnel = Arc::new(Mutex::new(TunnelGuard {
            child: None,
            used_tailscale_serve: false,
            tailscale_bin: None,
            sleep_child,
        }));

        // Spawn async HTTP + WebSocket accept loop on Tokio runtime
        let shared_srv = Arc::clone(&shared);
        runtime.spawn(async move {
            let Ok(listener) = TcpListener::from_std(std_listener) else {
                *shared_srv.phase.lock().unwrap_or_else(|e| e.into_inner()) =
                    RemoteServerPhase::Error("Failed initializing async listener".to_string());
                shared_srv.ui_version.fetch_add(1, Ordering::Release);
                return;
            };
            loop {
                tokio::select! {
                    _ = shared_srv.stop_notify.notified() => break,
                    accept_res = listener.accept() => {
                        match accept_res {
                            Ok((stream, addr)) => {
                                let s = Arc::clone(&shared_srv);
                                tokio::spawn(async move {
                                    handle_http_connection(stream, addr, s).await;
                                });
                            }
                            Err(_) => {
                                tokio::time::sleep(Duration::from_millis(50)).await;
                            }
                        }
                    }
                }
            }
        });

        // Establish transport / tunnel off the UI thread
        let shared_tun = Arc::clone(&shared);
        let tunnel_bg = Arc::clone(&tunnel);
        let custom_url = config.custom_public_url.clone();
        std::thread::Builder::new()
            .name("breso-remote-tunnel".to_string())
            .spawn(move || {
                establish_transport(transport, local_port, custom_url, shared_tun, tunnel_bg);
            })
            .map_err(|e| format!("Failed spawning tunnel supervisor: {e}"))?;

        Ok((Self { shared, tunnel }, action_rx))
    }

    pub fn snapshot(&self) -> RemoteServerSnapshot {
        let phase = self
            .shared
            .phase
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let public_url = self
            .shared
            .public_url
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let auth = self.shared.auth.lock().unwrap_or_else(|e| e.into_inner());
        let now = now_secs();
        let valid_ticket = auth.ticket.as_ref().filter(|t| t.expires_at > now).cloned();
        let pairing_url = match (&public_url, &valid_ticket) {
            (Some(base), Some(t)) => {
                let clean = base.trim_end_matches('/');
                Some(format!("{clean}/?pair={}", t.qr_code))
            }
            _ => None,
        };
        let connected_device_ids: HashSet<String> = auth
            .connected_counts
            .iter()
            .filter(|(_, &cnt)| cnt > 0)
            .map(|(id, _)| id.clone())
            .collect();
        let status_hint = *self
            .shared
            .status_hint
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        RemoteServerSnapshot {
            phase,
            status_hint,
            public_url,
            pairing_url,
            short_code: valid_ticket.as_ref().map(|t| t.short_code.clone()),
            connected_device_ids,
            paired_devices: auth.devices.clone(),
            devices_dirty_gen: auth.devices_dirty_gen,
        }
    }

    pub fn refresh_pairing_code(&self) {
        let mut auth = self.shared.auth.lock().unwrap_or_else(|e| e.into_inner());
        auth.mint_new_ticket();
        auth.failed_attempts = 0;
        auth.locked_until = 0;
        self.shared.ui_version.fetch_add(1, Ordering::Release);
    }

    pub fn set_language(&self, lang: UiLanguage) {
        let mut auth = self.shared.auth.lock().unwrap_or_else(|e| e.into_inner());
        auth.language = lang;
    }

    pub fn set_default_access_mode(&self, mode: RemoteAccessMode) {
        let mut auth = self.shared.auth.lock().unwrap_or_else(|e| e.into_inner());
        auth.default_access_mode = mode;
    }

    pub fn set_device_access_mode(&self, device_id: &str, mode: RemoteAccessMode) {
        let mut auth = self.shared.auth.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(dev) = auth.devices.iter_mut().find(|d| d.id == device_id) {
            dev.access_mode = mode;
            auth.devices_dirty_gen += 1;
            auth.auth_epoch += 1;
        }
        drop(auth);
        self.shared.auth_notify.notify_waiters();
        self.shared.ui_version.fetch_add(1, Ordering::Release);
    }

    pub fn revoke_device(&self, device_id: &str) {
        let mut auth = self.shared.auth.lock().unwrap_or_else(|e| e.into_inner());
        auth.devices.retain(|d| d.id != device_id);
        auth.devices_dirty_gen += 1;
        auth.auth_epoch += 1;
        drop(auth);
        self.shared.auth_notify.notify_waiters();
        self.shared.ui_version.fetch_add(1, Ordering::Release);
    }

    pub fn revoke_all_devices(&self) {
        let mut auth = self.shared.auth.lock().unwrap_or_else(|e| e.into_inner());
        auth.devices.clear();
        auth.ticket = None;
        auth.devices_dirty_gen += 1;
        auth.auth_epoch += 1;
        drop(auth);
        self.shared.auth_notify.notify_waiters();
        self.shared.ui_version.fetch_add(1, Ordering::Release);
    }

    pub fn shutdown(&self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.stop_notify.notify_waiters();
        self.shared.auth_notify.notify_waiters();
        if let Ok(mut guard) = self.tunnel.lock() {
            guard.shutdown();
        }
        *self.shared.phase.lock().unwrap_or_else(|e| e.into_inner()) = RemoteServerPhase::Stopped;
        self.shared.ui_version.fetch_add(1, Ordering::Release);
    }
}

impl Drop for RemoteControlHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn breso_managed_cloudflared_path() -> std::path::PathBuf {
    let bin_name = if cfg!(windows) {
        "cloudflared.exe"
    } else {
        "cloudflared"
    };
    platform::config_root_dir().join("bin").join(bin_name)
}

/// Probes locally installed tunnel tools (`cloudflared`, `tailscale`) and LAN IP without making network calls.
pub fn detect_remote_tools() -> RemoteToolAvailability {
    let path_env = std::env::var("PATH").unwrap_or_default();
    let managed_cf = breso_managed_cloudflared_path();
    let cloudflared_path = if managed_cf.is_file() {
        Some(managed_cf.to_string_lossy().to_string())
    } else {
        find_tool_binary(
            "cloudflared",
            &path_env,
            &[
                "/opt/homebrew/bin/cloudflared",
                "/usr/local/bin/cloudflared",
                "/usr/bin/cloudflared",
            ],
        )
    };
    let tailscale_path = find_tool_binary(
        "tailscale",
        &path_env,
        &[
            "/opt/homebrew/bin/tailscale",
            "/usr/local/bin/tailscale",
            "/usr/bin/tailscale",
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        ],
    );

    let (tailscale_dns_name, tailscale_ip) = tailscale_path
        .as_deref()
        .and_then(probe_tailscale_identity)
        .unwrap_or((None, None));

    let lan_ip = detect_lan_ipv4();

    RemoteToolAvailability {
        cloudflared_path,
        tailscale_path,
        tailscale_dns_name,
        tailscale_ip,
        lan_ip,
    }
}

fn find_tool_binary(name: &str, path_env: &str, extra_unix_paths: &[&str]) -> Option<String> {
    if let Some(p) = platform::resolve_binary_in_path(name, path_env) {
        return Some(p);
    }
    #[cfg(unix)]
    {
        for p in extra_unix_paths {
            if std::path::Path::new(p).is_file() {
                return Some((*p).to_string());
            }
        }
    }
    #[cfg(not(unix))]
    let _ = extra_unix_paths;
    None
}

fn probe_tailscale_identity(bin: &str) -> Option<(Option<String>, Option<String>)> {
    let out = platform::background_command(bin)
        .args(["status", "--json"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let self_obj = val.get("Self")?;
    let dns = self_obj
        .get("DNSName")
        .and_then(|v| v.as_str())
        .map(|s| s.trim_end_matches('.').to_string())
        .filter(|s| !s.is_empty());
    let ip = self_obj
        .get("TailscaleIPs")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.iter().find_map(|x| x.as_str()))
        .map(|s| s.to_string());
    Some((dns, ip))
}

fn detect_lan_ipv4() -> Option<String> {
    // Non-transmitting UDP connect reveals the primary outbound interface IPv4 on macOS/Linux/Windows.
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    if ip.is_loopback() {
        None
    } else {
        Some(ip.to_string())
    }
}

fn spawn_sleep_inhibitor() -> Option<Child> {
    #[cfg(target_os = "macos")]
    {
        let pid = std::process::id().to_string();
        std::process::Command::new("/usr/bin/caffeinate")
            .args(["-i", "-w", &pid])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

fn establish_transport(
    transport: RemoteTransportKind,
    local_port: u16,
    custom_url: Option<String>,
    shared: Arc<ServerShared>,
    tunnel: Arc<Mutex<TunnelGuard>>,
) {
    let tools = detect_remote_tools();
    match transport {
        RemoteTransportKind::LanDirect => {
            let ip = tools.lan_ip.unwrap_or_else(|| "127.0.0.1".to_string());
            set_status_hint(&shared, RemoteStatusHint::LiveLanOnly);
            set_running_url(&shared, format!("http://{ip}:{local_port}"));
        }
        RemoteTransportKind::CustomUrl => {
            let url = custom_url
                .as_deref()
                .map(str::trim)
                .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
                .map(|s| s.trim_end_matches('/').to_string());
            match url {
                Some(u) => {
                    set_status_hint(&shared, RemoteStatusHint::LivePublic);
                    set_running_url(&shared, u);
                }
                None => set_error(
                    &shared,
                    format!("Set a Custom URL pointing to http://127.0.0.1:{local_port} first."),
                ),
            }
        }
        RemoteTransportKind::Tailscale => {
            let Some(ts_bin) = tools.tailscale_path else {
                fallback_to_lan(&shared, tools.lan_ip.as_deref(), local_port);
                return;
            };
            if let Some(dns) = tools.tailscale_dns_name {
                let serve_ok = platform::background_command(&ts_bin)
                    .args(["serve", "--bg", &format!("http://127.0.0.1:{local_port}")])
                    .output()
                    .is_ok_and(|o| o.status.success());
                if serve_ok {
                    if let Ok(mut g) = tunnel.lock() {
                        g.used_tailscale_serve = true;
                        g.tailscale_bin = Some(ts_bin);
                    }
                    set_status_hint(&shared, RemoteStatusHint::LivePublic);
                    set_running_url(&shared, format!("https://{dns}"));
                    return;
                }
            }
            if let Some(ip) = tools.tailscale_ip {
                set_status_hint(&shared, RemoteStatusHint::LivePublic);
                set_running_url(&shared, format!("http://{ip}:{local_port}"));
            } else {
                fallback_to_lan(&shared, tools.lan_ip.as_deref(), local_port);
            }
        }
        RemoteTransportKind::CloudflareTunnel => {
            // 1) Zero-config auto-bootstrap: reuse existing `cloudflared` or download official binary
            //    into Breso's private `~/.config/breso/bin/` automatically on first use.
            let cf_bin = match tools.cloudflared_path {
                Some(p) => Some(p),
                None => {
                    set_status_hint(&shared, RemoteStatusHint::DownloadingTunnel);
                    auto_install_cloudflared(&shared)
                }
            };
            if shared.stop.load(Ordering::Acquire) {
                return;
            }
            let Some(cf_bin) = cf_bin else {
                fallback_to_lan(&shared, tools.lan_ip.as_deref(), local_port);
                return;
            };

            set_status_hint(&shared, RemoteStatusHint::ConnectingTunnel);
            let spawn_res = platform::background_command(&cf_bin)
                .args([
                    "tunnel",
                    "--no-autoupdate",
                    "--url",
                    &format!("http://127.0.0.1:{local_port}"),
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn();

            let mut child = match spawn_res {
                Ok(c) => c,
                Err(_) => {
                    fallback_to_lan(&shared, tools.lan_ip.as_deref(), local_port);
                    return;
                }
            };
            let stderr = child.stderr.take();
            if let Ok(mut g) = tunnel.lock() {
                g.child = Some(child);
            }

            if let Some(err_pipe) = stderr {
                let reader = BufReader::new(err_pipe);
                for line in reader.lines().map_while(Result::ok) {
                    if shared.stop.load(Ordering::Acquire) {
                        return;
                    }
                    if let Some(url) = extract_trycloudflare_url(&line) {
                        set_status_hint(&shared, RemoteStatusHint::LivePublic);
                        set_running_url(&shared, url);
                        return;
                    }
                }
            }

            if !shared.stop.load(Ordering::Acquire) {
                // Network/firewall blocked Cloudflare tunnel -> seamless Wi-Fi LAN QR fallback
                fallback_to_lan(&shared, tools.lan_ip.as_deref(), local_port);
            }
        }
    }
}

fn fallback_to_lan(shared: &Arc<ServerShared>, lan_ip: Option<&str>, local_port: u16) {
    let ip = lan_ip.unwrap_or("127.0.0.1");
    set_status_hint(shared, RemoteStatusHint::LiveLanFallback);
    set_running_url(shared, format!("http://{ip}:{local_port}"));
}

fn set_status_hint(shared: &Arc<ServerShared>, hint: RemoteStatusHint) {
    *shared.status_hint.lock().unwrap_or_else(|e| e.into_inner()) = hint;
    shared.ui_version.fetch_add(1, Ordering::Release);
}

/// Downloads the official single-file `cloudflared` binary into Breso's private `bin/` directory
/// so users get 1-click 4G/5G QR remote control with zero manual terminal setup.
fn auto_install_cloudflared(shared: &Arc<ServerShared>) -> Option<String> {
    if shared.stop.load(Ordering::Acquire) {
        return None;
    }
    let target_bin = breso_managed_cloudflared_path();
    let bin_dir = target_bin.parent()?;
    if std::fs::create_dir_all(bin_dir).is_err() {
        return None;
    }

    let (download_url, is_tgz) = if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            (
                "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-darwin-arm64.tgz",
                true,
            )
        } else {
            (
                "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-darwin-amd64.tgz",
                true,
            )
        }
    } else if cfg!(target_os = "windows") {
        (
            "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-amd64.exe",
            false,
        )
    } else if cfg!(target_arch = "aarch64") {
        (
            "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-arm64",
            false,
        )
    } else {
        (
            "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-amd64",
            false,
        )
    };

    let tmp_path = bin_dir.join(format!(
        "cloudflared-dl-{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    let curl_bin = if cfg!(windows) { "curl.exe" } else { "curl" };
    let dl_ok = platform::background_command(curl_bin)
        .args([
            "-fsSL",
            "--connect-timeout",
            "10",
            "--max-time",
            "45",
            "-o",
            &tmp_path.to_string_lossy(),
            download_url,
        ])
        .output()
        .is_ok_and(|o| o.status.success() && tmp_path.is_file());
    if !dl_ok {
        let _ = std::fs::remove_file(&tmp_path);
        return None;
    }

    if is_tgz {
        let untar_ok = platform::background_command("tar")
            .args([
                "-xzf",
                &tmp_path.to_string_lossy(),
                "-C",
                &bin_dir.to_string_lossy(),
                "cloudflared",
            ])
            .output()
            .is_ok_and(|o| o.status.success());
        let _ = std::fs::remove_file(&tmp_path);
        if !untar_ok || !target_bin.is_file() {
            return None;
        }
    } else if platform::atomic_rename_with_retry(&tmp_path, &target_bin).is_err() {
        let _ = std::fs::remove_file(&tmp_path);
        return None;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755));
    }
    #[cfg(target_os = "macos")]
    {
        let _ = platform::background_command("xattr")
            .args(["-d", "com.apple.quarantine", &target_bin.to_string_lossy()])
            .output();
    }

    target_bin
        .is_file()
        .then(|| target_bin.to_string_lossy().to_string())
}

fn set_running_url(shared: &Arc<ServerShared>, url: String) {
    *shared.public_url.lock().unwrap_or_else(|e| e.into_inner()) = Some(url);
    *shared.phase.lock().unwrap_or_else(|e| e.into_inner()) = RemoteServerPhase::Running;
    shared.ui_version.fetch_add(1, Ordering::Release);
}

fn set_error(shared: &Arc<ServerShared>, msg: String) {
    *shared.phase.lock().unwrap_or_else(|e| e.into_inner()) = RemoteServerPhase::Error(msg);
    shared.ui_version.fetch_add(1, Ordering::Release);
}

pub fn extract_trycloudflare_url(line: &str) -> Option<String> {
    let idx = line.find("https://")?;
    let rest = &line[idx..];
    let end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '|' | '"' | '\'' | ')' | ']'))
        .unwrap_or(rest.len());
    let candidate = rest[..end].trim_end_matches('/');
    if candidate.ends_with(".trycloudflare.com") && candidate.len() > 28 {
        Some(candidate.to_string())
    } else {
        None
    }
}

// ============================================================================
// Async HTTP + RFC 6455 WebSocket Connection Handler
// ============================================================================

struct HttpRequest {
    method: String,
    path: String,
    query: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

async fn read_http_request(stream: &mut TcpStream) -> Option<HttpRequest> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 2048];
    let mut header_end: Option<usize> = None;
    let mut content_length: usize = 0;

    while buf.len() < 512 * 1024 {
        let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk))
            .await
            .ok()?
            .ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if header_end.is_none() {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                header_end = Some(pos + 4);
                let head_str = String::from_utf8_lossy(&buf[..pos]);
                for line in head_str.lines().skip(1) {
                    if let Some((k, v)) = line.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            content_length = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
            }
        }
        if let Some(hend) = header_end {
            if buf.len() >= hend + content_length {
                break;
            }
        }
    }

    let hend = header_end?;
    let head_str = String::from_utf8_lossy(&buf[..hend - 4]);
    let mut lines = head_str.lines();
    let req_line = lines.next()?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?;
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target.to_string(), String::new()),
    };

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let body_end = (hend + content_length).min(buf.len());
    let body = buf[hend..body_end].to_vec();

    Some(HttpRequest {
        method,
        path,
        query,
        headers,
        body,
    })
}

async fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    extra_headers: &[(&str, String)],
    body: &[u8],
) {
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body).await;
    let _ = stream.flush().await;
}

async fn write_json(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    extra_headers: &[(&str, String)],
    val: &serde_json::Value,
) {
    let body = serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec());
    write_http_response(
        stream,
        status,
        reason,
        "application/json; charset=utf-8",
        extra_headers,
        &body,
    )
    .await;
}

fn extract_client_ip(headers: &HashMap<String, String>, addr: SocketAddr) -> String {
    if let Some(cf) = headers.get("cf-connecting-ip") {
        let t = cf.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    if let Some(xff) = headers.get("x-forwarded-for") {
        if let Some(first) = xff.split(',').next().map(str::trim) {
            if !first.is_empty() {
                return first.to_string();
            }
        }
    }
    addr.ip().to_string()
}

fn extract_device_cookie(headers: &HashMap<String, String>) -> Option<String> {
    let cookie_hdr = headers.get("cookie")?;
    for part in cookie_hdr.split(';') {
        if let Some((k, v)) = part.trim().split_once('=') {
            if k.trim() == "breso_device" && !v.trim().is_empty() {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

fn is_https_request(headers: &HashMap<String, String>, shared: &ServerShared) -> bool {
    headers
        .get("x-forwarded-proto")
        .is_some_and(|v| v.eq_ignore_ascii_case("https"))
        || shared
            .public_url
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_deref()
            .is_some_and(|u| u.starts_with("https://"))
}

fn parse_query_params(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            let dk = percent_encoding::percent_decode_str(k)
                .decode_utf8_lossy()
                .into_owned();
            let dv = percent_encoding::percent_decode_str(v)
                .decode_utf8_lossy()
                .into_owned();
            map.insert(dk, dv);
        }
    }
    map
}

async fn dispatch_workspace_action(
    shared: &ServerShared,
    action: RemoteAction,
) -> serde_json::Value {
    let (tx, rx) = tokio::sync::oneshot::channel();
    if shared
        .action_tx
        .send(RemoteActionEnvelope { action, reply: tx })
        .is_err()
    {
        return serde_json::json!({ "ok": false, "error": "Desktop workspace unavailable" });
    }
    match tokio::time::timeout(Duration::from_secs(6), rx).await {
        Ok(Ok(val)) => val,
        _ => serde_json::json!({ "ok": false, "error": "Desktop action timed out" }),
    }
}

async fn handle_http_connection(
    mut stream: TcpStream,
    addr: SocketAddr,
    shared: Arc<ServerShared>,
) {
    let Some(req) = read_http_request(&mut stream).await else {
        return;
    };
    let client_ip = extract_client_ip(&req.headers, addr);

    // WebSocket upgrade route (`/ws`)
    if req.method == "GET" && req.path == "/ws" {
        handle_websocket_upgrade(stream, req, client_ip, shared).await;
        return;
    }

    // Static PWA assets (public shell; contains zero workspace data)
    if req.method == "GET" {
        match req.path.as_str() {
            "/" | "/index.html" => {
                write_http_response(
                    &mut stream,
                    200,
                    "OK",
                    "text/html; charset=utf-8",
                    &[],
                    PWA_HTML.as_bytes(),
                )
                .await;
                return;
            }
            "/manifest.webmanifest" => {
                write_http_response(
                    &mut stream,
                    200,
                    "OK",
                    "application/manifest+json; charset=utf-8",
                    &[],
                    MANIFEST_JSON.as_bytes(),
                )
                .await;
                return;
            }
            "/icon.svg" => {
                write_http_response(
                    &mut stream,
                    200,
                    "OK",
                    "image/svg+xml",
                    &[],
                    ICON_SVG.as_bytes(),
                )
                .await;
                return;
            }
            "/api/health" => {
                let tok = extract_device_cookie(&req.headers);
                let (paired_dev, lang) = {
                    let mut auth = shared.auth.lock().unwrap_or_else(|e| e.into_inner());
                    let dev = tok
                        .as_deref()
                        .and_then(|t| auth.verify_cookie_token(t, &client_ip));
                    (dev, auth.language)
                };
                let lang_str = if lang.is_zh() { "zh-CN" } else { "en" };
                let payload = match paired_dev {
                    Some(d) => serde_json::json!({
                        "ok": true,
                        "app": "Breso",
                        "paired": true,
                        "device_name": d.name,
                        "access_mode": d.access_mode,
                        "language": lang_str
                    }),
                    None => serde_json::json!({
                        "ok": true,
                        "app": "Breso",
                        "paired": false,
                        "language": lang_str
                    }),
                };
                write_json(&mut stream, 200, "OK", &[], &payload).await;
                return;
            }
            _ => {}
        }
    }

    // One-time pairing endpoint (`POST /api/pair`)
    if req.method == "POST" && req.path == "/api/pair" {
        #[derive(Deserialize)]
        struct PairBody {
            code: String,
            #[serde(default)]
            device_name: String,
        }
        let Ok(body) = serde_json::from_slice::<PairBody>(&req.body) else {
            write_json(
                &mut stream,
                400,
                "Bad Request",
                &[],
                &serde_json::json!({ "ok": false, "error": "Invalid JSON body" }),
            )
            .await;
            return;
        };
        let res = {
            let mut auth = shared.auth.lock().unwrap_or_else(|e| e.into_inner());
            auth.attempt_pair(&body.code, &body.device_name, &client_ip)
        };
        match res {
            Ok((token, dev)) => {
                shared.ui_version.fetch_add(1, Ordering::Release);
                let secure_flag = if is_https_request(&req.headers, &shared) {
                    "; Secure"
                } else {
                    ""
                };
                let cookie = format!(
                    "breso_device={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age=2592000{secure_flag}"
                );
                write_json(
                    &mut stream,
                    200,
                    "OK",
                    &[("Set-Cookie", cookie)],
                    &serde_json::json!({
                        "ok": true,
                        "device": {
                            "id": dev.id,
                            "name": dev.name,
                            "access_mode": dev.access_mode
                        }
                    }),
                )
                .await;
            }
            Err(e) => {
                write_json(
                    &mut stream,
                    403,
                    "Forbidden",
                    &[],
                    &serde_json::json!({ "ok": false, "error": e }),
                )
                .await;
            }
        }
        return;
    }

    // All remaining `/api/*` endpoints require a verified paired device cookie
    let device = {
        let Some(tok) = extract_device_cookie(&req.headers) else {
            write_json(
                &mut stream,
                401,
                "Unauthorized",
                &[],
                &serde_json::json!({ "ok": false, "error": "Authentication required" }),
            )
            .await;
            return;
        };
        let verified = {
            let mut auth = shared.auth.lock().unwrap_or_else(|e| e.into_inner());
            auth.verify_cookie_token(&tok, &client_ip)
        };
        match verified {
            Some(d) => d,
            None => {
                write_json(
                    &mut stream,
                    401,
                    "Unauthorized",
                    &[],
                    &serde_json::json!({ "ok": false, "error": "Device token revoked or invalid" }),
                )
                .await;
                return;
            }
        }
    };

    // Route authenticated API requests
    if req.method == "GET" && req.path == "/api/state" {
        let val = dispatch_workspace_action(
            &shared,
            RemoteAction::GetState {
                device_name: device.name,
                access_mode: device.access_mode,
            },
        )
        .await;
        write_json(&mut stream, 200, "OK", &[], &val).await;
        return;
    }

    if req.method == "POST" && req.path == "/api/tasks/new" {
        if device.access_mode != RemoteAccessMode::FullControl {
            write_json(
                &mut stream,
                403,
                "Forbidden",
                &[],
                &serde_json::json!({ "ok": false, "error": "Device is in Read-Only mode" }),
            )
            .await;
            return;
        }
        #[derive(Deserialize)]
        struct NewTaskBody {
            project_id: String,
            agent_id: String,
            #[serde(default)]
            use_worktree: bool,
            #[serde(default)]
            prompt: Option<String>,
        }
        let Ok(body) = serde_json::from_slice::<NewTaskBody>(&req.body) else {
            write_json(
                &mut stream,
                400,
                "Bad Request",
                &[],
                &serde_json::json!({ "ok": false, "error": "Invalid JSON" }),
            )
            .await;
            return;
        };
        let val = dispatch_workspace_action(
            &shared,
            RemoteAction::NewTask {
                project_id: body.project_id,
                agent_id: body.agent_id,
                use_worktree: body.use_worktree,
                prompt: body.prompt,
            },
        )
        .await;
        write_json(&mut stream, 200, "OK", &[], &val).await;
        return;
    }

    // Session-scoped routes: `/api/session/<id>/<action>`
    if let Some(rest) = req.path.strip_prefix("/api/session/") {
        if let Some((raw_sid, sub)) = rest.split_once('/') {
            let sid = percent_encoding::percent_decode_str(raw_sid)
                .decode_utf8_lossy()
                .into_owned();
            match (req.method.as_str(), sub) {
                ("GET", "artifacts") => {
                    let val = dispatch_workspace_action(
                        &shared,
                        RemoteAction::GetSessionArtifacts { session_id: sid },
                    )
                    .await;
                    write_json(&mut stream, 200, "OK", &[], &val).await;
                    return;
                }
                ("GET", "diff") => {
                    let q = parse_query_params(&req.query);
                    let val = dispatch_workspace_action(
                        &shared,
                        RemoteAction::GetSessionDiff {
                            session_id: sid,
                            rel_path: q.get("rel").cloned().unwrap_or_default(),
                            abs_path: q.get("abs").cloned().unwrap_or_default(),
                            kind_code: q.get("kind").cloned().unwrap_or_else(|| "M".to_string()),
                        },
                    )
                    .await;
                    write_json(&mut stream, 200, "OK", &[], &val).await;
                    return;
                }
                ("GET", "file") => {
                    let q = parse_query_params(&req.query);
                    let val = dispatch_workspace_action(
                        &shared,
                        RemoteAction::GetSessionFile {
                            session_id: sid,
                            path: q.get("path").cloned().unwrap_or_default(),
                        },
                    )
                    .await;
                    write_json(&mut stream, 200, "OK", &[], &val).await;
                    return;
                }
                ("POST", "input") => {
                    if device.access_mode != RemoteAccessMode::FullControl {
                        write_json(
                            &mut stream,
                            403,
                            "Forbidden",
                            &[],
                            &serde_json::json!({ "ok": false, "error": "Read-Only mode" }),
                        )
                        .await;
                        return;
                    }
                    #[derive(Deserialize)]
                    struct InputBody {
                        text: String,
                        #[serde(default = "default_true_bool")]
                        enter: bool,
                    }
                    let Ok(body) = serde_json::from_slice::<InputBody>(&req.body) else {
                        write_json(
                            &mut stream,
                            400,
                            "Bad Request",
                            &[],
                            &serde_json::json!({ "ok": false, "error": "Invalid JSON" }),
                        )
                        .await;
                        return;
                    };
                    let val = write_input_to_session(&shared, &sid, &body.text, body.enter).await;
                    write_json(&mut stream, 200, "OK", &[], &val).await;
                    return;
                }
                ("POST", "key") => {
                    if device.access_mode != RemoteAccessMode::FullControl {
                        write_json(
                            &mut stream,
                            403,
                            "Forbidden",
                            &[],
                            &serde_json::json!({ "ok": false, "error": "Read-Only mode" }),
                        )
                        .await;
                        return;
                    }
                    #[derive(Deserialize)]
                    struct KeyBody {
                        key: String,
                    }
                    let Ok(body) = serde_json::from_slice::<KeyBody>(&req.body) else {
                        write_json(
                            &mut stream,
                            400,
                            "Bad Request",
                            &[],
                            &serde_json::json!({ "ok": false, "error": "Invalid JSON" }),
                        )
                        .await;
                        return;
                    };
                    let val = write_key_to_session(&shared, &sid, &body.key);
                    write_json(&mut stream, 200, "OK", &[], &val).await;
                    return;
                }
                ("POST", "resume") => {
                    if device.access_mode != RemoteAccessMode::FullControl {
                        write_json(
                            &mut stream,
                            403,
                            "Forbidden",
                            &[],
                            &serde_json::json!({ "ok": false, "error": "Read-Only mode" }),
                        )
                        .await;
                        return;
                    }
                    let val = dispatch_workspace_action(
                        &shared,
                        RemoteAction::ResumeSession { session_id: sid },
                    )
                    .await;
                    write_json(&mut stream, 200, "OK", &[], &val).await;
                    return;
                }
                ("POST", "focus") => {
                    let val = dispatch_workspace_action(
                        &shared,
                        RemoteAction::FocusSession { session_id: sid },
                    )
                    .await;
                    write_json(&mut stream, 200, "OK", &[], &val).await;
                    return;
                }
                _ => {}
            }
        }
    }

    write_json(
        &mut stream,
        404,
        "Not Found",
        &[],
        &serde_json::json!({ "ok": false, "error": "Not found" }),
    )
    .await;
}

fn default_true_bool() -> bool {
    true
}

async fn write_input_to_session(
    shared: &ServerShared,
    sid: &str,
    text: &str,
    enter: bool,
) -> serde_json::Value {
    let Some(sess) = shared.sessions.get(sid) else {
        return serde_json::json!({ "ok": false, "error": "Session not found" });
    };
    if !sess.is_live() {
        // Auto-wake dormant session cleanly before writing
        let _ = dispatch_workspace_action(
            shared,
            RemoteAction::ResumeSession {
                session_id: sid.to_string(),
            },
        )
        .await;
        tokio::time::sleep(Duration::from_millis(350)).await;
    }
    let Some(sess) = shared.sessions.get(sid) else {
        return serde_json::json!({ "ok": false, "error": "Session not found" });
    };
    if !sess.is_live() {
        return serde_json::json!({ "ok": false, "error": "Session is not running yet" });
    }
    if !text.is_empty() {
        sess.write_bytes(text.as_bytes());
    }
    if enter {
        if !text.is_empty() {
            // Brief gap so Claude Code / Codex / agy TUI finishes ingesting pasted text before Enter
            tokio::time::sleep(Duration::from_millis(45)).await;
        }
        sess.write_bytes(b"\r");
    }
    serde_json::json!({ "ok": true })
}

pub fn encode_mobile_quick_key(key: &str) -> Option<&'static [u8]> {
    match key {
        "enter" => Some(b"\r"),
        "esc" => Some(b"\x1b"),
        "ctrl_c" => Some(b"\x03"),
        "up" => Some(b"\x1b[A"),
        "down" => Some(b"\x1b[B"),
        "tab" => Some(b"\t"),
        "space" => Some(b" "),
        "yes" => Some(b"y\r"),
        "no" => Some(b"n\r"),
        _ => None,
    }
}

fn write_key_to_session(shared: &ServerShared, sid: &str, key: &str) -> serde_json::Value {
    let Some(seq) = encode_mobile_quick_key(key) else {
        return serde_json::json!({ "ok": false, "error": "Unsupported key" });
    };
    let Some(sess) = shared.sessions.get(sid) else {
        return serde_json::json!({ "ok": false, "error": "Session not found" });
    };
    if !sess.is_live() {
        return serde_json::json!({ "ok": false, "error": "Session is stopped" });
    }
    sess.write_bytes(seq);
    serde_json::json!({ "ok": true })
}

// ============================================================================
// RFC 6455 WebSocket Server (live PTY output streaming + instant revocation)
// ============================================================================

async fn handle_websocket_upgrade(
    mut stream: TcpStream,
    req: HttpRequest,
    client_ip: String,
    shared: Arc<ServerShared>,
) {
    // 1. Verify paired device cookie
    let device = {
        let Some(tok) = extract_device_cookie(&req.headers) else {
            write_http_response(
                &mut stream,
                401,
                "Unauthorized",
                "text/plain",
                &[],
                b"Unauthorized",
            )
            .await;
            return;
        };
        let verified = {
            let mut auth = shared.auth.lock().unwrap_or_else(|e| e.into_inner());
            auth.verify_cookie_token(&tok, &client_ip)
        };
        match verified {
            Some(d) => d,
            None => {
                write_http_response(
                    &mut stream,
                    401,
                    "Unauthorized",
                    "text/plain",
                    &[],
                    b"Revoked",
                )
                .await;
                return;
            }
        }
    };

    // 2. CSWSH protection: if Origin header is present, its host must match Host header
    if let (Some(origin), Some(host)) = (req.headers.get("origin"), req.headers.get("host")) {
        if let Ok(parsed) = url::Url::parse(origin) {
            let origin_host = match (parsed.host_str(), parsed.port()) {
                (Some(h), Some(p)) => format!("{h}:{p}"),
                (Some(h), None) => h.to_string(),
                _ => String::new(),
            };
            let host_only = host.split(':').next().unwrap_or(host);
            let origin_only = parsed.host_str().unwrap_or("");
            if !origin_host.eq_ignore_ascii_case(host)
                && !origin_only.eq_ignore_ascii_case(host_only)
            {
                write_http_response(
                    &mut stream,
                    403,
                    "Forbidden",
                    "text/plain",
                    &[],
                    b"Origin mismatch",
                )
                .await;
                return;
            }
        }
    }

    // 3. Complete RFC 6455 WebSocket handshake
    let Some(ws_key) = req.headers.get("sec-websocket-key") else {
        write_http_response(
            &mut stream,
            400,
            "Bad Request",
            "text/plain",
            &[],
            b"Missing Sec-WebSocket-Key",
        )
        .await;
        return;
    };
    let accept = compute_websocket_accept(ws_key);
    let handshake = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    if stream.write_all(handshake.as_bytes()).await.is_err() {
        return;
    }

    // 4. Register live online connection for desktop status pill
    let dev_id = device.id.clone();
    {
        let mut auth = shared.auth.lock().unwrap_or_else(|e| e.into_inner());
        *auth.connected_counts.entry(dev_id.clone()).or_insert(0) += 1;
    }
    shared.ui_version.fetch_add(1, Ordering::Release);

    run_ws_session(stream, dev_id.clone(), Arc::clone(&shared)).await;

    // 5. Cleanly decrement live count on disconnect
    {
        let mut auth = shared.auth.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cnt) = auth.connected_counts.get_mut(&dev_id) {
            *cnt = cnt.saturating_sub(1);
            if *cnt == 0 {
                auth.connected_counts.remove(&dev_id);
            }
        }
    }
    shared.ui_version.fetch_add(1, Ordering::Release);
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WsClientMsg {
    Subscribe {
        session_id: String,
        #[serde(default)]
        since_seq: Option<u64>,
    },
    Ping,
}

async fn run_ws_session(mut stream: TcpStream, device_id: String, shared: Arc<ServerShared>) {
    let mut active_sid: Option<String> = None;
    let mut output_rx: Option<tokio::sync::broadcast::Receiver<(u64, String)>> = None;

    loop {
        // Check if desktop stopped server or revoked this device
        if shared.stop.load(Ordering::Acquire) {
            let _ = ws_write_frame(&mut stream, 0x8, &[]).await;
            break;
        }
        let still_valid = shared
            .auth
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .verify_device_still_valid(&device_id)
            .is_some();
        if !still_valid {
            let msg = serde_json::json!({ "type": "revoked" }).to_string();
            let _ = ws_write_frame(&mut stream, 0x1, msg.as_bytes()).await;
            let _ = ws_write_frame(&mut stream, 0x8, &[]).await;
            break;
        }

        tokio::select! {
            _ = shared.stop_notify.notified() => {
                let _ = ws_write_frame(&mut stream, 0x8, &[]).await;
                break;
            }
            _ = shared.auth_notify.notified() => {
                continue;
            }
            out_evt = async {
                match output_rx.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                match out_evt {
                    Ok((seq, chunk)) => {
                        if let Some(ref sid) = active_sid {
                            let payload = serde_json::json!({
                                "type": "output",
                                "session_id": sid,
                                "seq": seq,
                                "chunk": chunk,
                            }).to_string();
                            if ws_write_frame(&mut stream, 0x1, payload.as_bytes()).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        // Client fell behind: send fresh full ANSI snapshot
                        if let Some(ref sid) = active_sid {
                            if let Some(sess) = shared.sessions.get(sid) {
                                let (seq, snap, _, new_rx) = sess.subscribe_remote_output(None);
                                output_rx = Some(new_rx);
                                let payload = serde_json::json!({
                                    "type": "snapshot",
                                    "session_id": sid,
                                    "seq": seq,
                                    "ansi": snap.unwrap_or_default(),
                                }).to_string();
                                if ws_write_frame(&mut stream, 0x1, payload.as_bytes()).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        output_rx = None;
                    }
                }
            }
            frame_res = ws_read_frame(&mut stream) => {
                let Some((opcode, payload)) = frame_res else {
                    break;
                };
                match opcode {
                    0x8 => {
                        // Close
                        let _ = ws_write_frame(&mut stream, 0x8, &[]).await;
                        break;
                    }
                    0x9 => {
                        // Ping -> Pong
                        if ws_write_frame(&mut stream, 0xA, &payload).await.is_err() {
                            break;
                        }
                    }
                    0x1 => {
                        let Ok(cmd) = serde_json::from_slice::<WsClientMsg>(&payload) else {
                            continue;
                        };
                        match cmd {
                            WsClientMsg::Ping => {
                                let pong = serde_json::json!({ "type": "pong" }).to_string();
                                if ws_write_frame(&mut stream, 0x1, pong.as_bytes()).await.is_err() {
                                    break;
                                }
                            }
                            WsClientMsg::Subscribe { session_id, since_seq } => {
                                active_sid = Some(session_id.clone());
                                if let Some(sess) = shared.sessions.get(&session_id) {
                                    let (seq, snap_opt, deltas, rx) = sess.subscribe_remote_output(since_seq);
                                    output_rx = Some(rx);
                                    if let Some(ansi) = snap_opt {
                                        let msg = serde_json::json!({
                                            "type": "snapshot",
                                            "session_id": session_id,
                                            "seq": seq,
                                            "ansi": ansi,
                                        }).to_string();
                                        if ws_write_frame(&mut stream, 0x1, msg.as_bytes()).await.is_err() {
                                            break;
                                        }
                                    } else {
                                        for (dseq, chunk) in deltas {
                                            let msg = serde_json::json!({
                                                "type": "output",
                                                "session_id": session_id,
                                                "seq": dseq,
                                                "chunk": chunk,
                                            }).to_string();
                                            if ws_write_frame(&mut stream, 0x1, msg.as_bytes()).await.is_err() {
                                                return;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

async fn ws_read_frame(stream: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
    let mut hdr = [0u8; 2];
    stream.read_exact(&mut hdr).await.ok()?;
    let opcode = hdr[0] & 0x0F;
    let masked = (hdr[1] & 0x80) != 0;
    let len_byte = (hdr[1] & 0x7F) as u64;
    let payload_len = if len_byte <= 125 {
        len_byte as usize
    } else if len_byte == 126 {
        let mut ext = [0u8; 2];
        stream.read_exact(&mut ext).await.ok()?;
        u16::from_be_bytes(ext) as usize
    } else {
        let mut ext = [0u8; 8];
        stream.read_exact(&mut ext).await.ok()?;
        u64::from_be_bytes(ext) as usize
    };
    if payload_len > 256 * 1024 {
        return None;
    }
    let mask_key = if masked {
        let mut m = [0u8; 4];
        stream.read_exact(&mut m).await.ok()?;
        Some(m)
    } else {
        None
    };
    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 {
        stream.read_exact(&mut payload).await.ok()?;
    }
    if let Some(m) = mask_key {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i % 4];
        }
    }
    Some((opcode, payload))
}

async fn ws_write_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut hdr = Vec::with_capacity(10);
    hdr.push(0x80 | (opcode & 0x0F));
    let len = payload.len();
    if len <= 125 {
        hdr.push(len as u8);
    } else if len <= u16::MAX as usize {
        hdr.push(126);
        hdr.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        hdr.push(127);
        hdr.extend_from_slice(&(len as u64).to_be_bytes());
    }
    stream.write_all(&hdr).await?;
    if !payload.is_empty() {
        stream.write_all(payload).await?;
    }
    stream.flush().await
}

// ============================================================================
// Pure-Rust FIPS 180-4 SHA-1 (RFC 6455) & SHA-256 (Device Token Hashing)
// ============================================================================

pub fn compute_websocket_accept(key: &str) -> String {
    let mut input = key.trim().as_bytes().to_vec();
    input.extend_from_slice(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let digest = sha1(&input);
    base64::engine::general_purpose::STANDARD.encode(digest)
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xEFCDAB89;
    let mut h2: u32 = 0x98BADCFE;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xC3D2E1F0;

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    for (idx, word) in [h0, h1, h2, h3, h4].iter().enumerate() {
        out[idx * 4..idx * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut hex = String::with_capacity(64);
    for word in h {
        hex.push_str(&format!("{word:08x}"));
    }
    hex
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn sanitize_device_name(raw: &str) -> String {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).take(36).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Mobile Device".to_string()
    } else {
        trimmed.to_string()
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6455_websocket_accept_and_sha256_match_standard_vectors() {
        // RFC 6455 Section 1.3 official test vector
        assert_eq!(
            compute_websocket_accept("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
        // NIST FIPS 180-4 official SHA-256 vector for "abc"
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn extracts_cloudflare_quick_tunnel_url_from_stderr_banner() {
        let line =
            "2026-12-16T03:00:01Z INF |  https://fast-emerald-terminal-lab.trycloudflare.com  |";
        assert_eq!(
            extract_trycloudflare_url(line).as_deref(),
            Some("https://fast-emerald-terminal-lab.trycloudflare.com")
        );
        assert!(extract_trycloudflare_url("random log line").is_none());
    }

    #[test]
    fn one_time_pairing_consumes_ticket_hashes_token_and_enforces_lockout() {
        let cfg = RemoteControlConfig::default();
        let mut auth = AuthState::new(&cfg, UiLanguage::En);
        let short = auth.ticket.as_ref().unwrap().short_code.clone();

        // Wrong attempts lock out on the 5th failure
        for _ in 0..4 {
            assert!(auth.attempt_pair("WRONG", "iPhone", "1.2.3.4").is_err());
        }
        let err = auth.attempt_pair("WRONG", "iPhone", "1.2.3.4").unwrap_err();
        assert!(err.contains("locked"));

        // Reset lockout and pair cleanly with one-time short code
        auth.locked_until = 0;
        let (tok, dev) = auth
            .attempt_pair(&short, "iPhone 16 Pro", "1.2.3.4")
            .expect("pairs once");
        assert_ne!(dev.token_hash, tok);
        assert_eq!(dev.token_hash, sha256_hex(tok.as_bytes()));
        assert!(auth.verify_cookie_token(&tok, "1.2.3.4").is_some());

        // Second attempt with the same pairing code MUST fail (one-time consumption)
        assert!(auth.attempt_pair(&short, "Attacker", "9.9.9.9").is_err());
    }
}
