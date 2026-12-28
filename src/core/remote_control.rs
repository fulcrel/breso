//! Zero-server Mobile Remote Control engine for Breso.
//!
//! Architecture:
//! - Embedded Mobile-first PWA served directly from the Breso binary (`remote_pwa.html`).
//! - Pure-Rust async HTTP + RFC 6455 WebSocket server on Tokio (zero extra crate dependencies).
//! - One-time 256-bit QR / 8-char pairing code -> HttpOnly device bearer cookie (only SHA-256 hash stored).
//! - Pluggable `RemoteTransportKind`: Auto Zero-Config (`localhost.run` + `cloudflared` fallback),
//!   Tailscale (`tailscale serve`), Cloudflare Named Tunnel (`TUNNEL_TOKEN`), and Custom Fixed Port + URL.
//! - Direct non-blocking PTY broadcast streaming from `SessionManager` (NEVER resizes desktop PTY).

use crate::models::{
    PairedMobileDevice, RemoteAccessMode, RemoteControlConfig, RemoteTransportKind, UiLanguage,
};
use crate::platform;
use crate::session_manager::{RemoteScreenFrame, SessionManager};
use base64::Engine as _;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteErrorKind {
    /// Upstream free tunnel rejected due to rate limit (e.g. Cloudflare HTTP 429)
    RateLimited,
    /// Public tunnel unreachable / blocked by firewall or proxy / health probe failed
    NetworkBlocked,
    /// Previously live tunnel disconnected unexpectedly during runtime
    Disconnected,
    /// Selected stable channel needs user setup (Tailscale login, Token, or Public URL)
    ConfigRequired,
    /// Local listener bind or tunnel binary setup failed
    SetupFailed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteServerPhase {
    Stopped,
    Starting,
    Running,
    Error {
        kind: RemoteErrorKind,
        detail: String,
    },
}

#[derive(Clone, Debug)]
pub struct TailscaleProbeResult {
    pub binary: Option<String>,
    pub logged_in: bool,
    pub dns_name: Option<String>,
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
    VerifyingReachability,
    LivePublic,
}

#[derive(Clone, Debug)]
pub struct RemoteServerSnapshot {
    pub phase: RemoteServerPhase,
    pub status_hint: RemoteStatusHint,
    pub transport: RemoteTransportKind,
    pub local_port: u16,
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
    PreviewSession {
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
    transport: RemoteTransportKind,
    local_port: u16,
    public_url: Mutex<Option<String>>,
    sessions: Arc<SessionManager>,
    action_tx: mpsc::Sender<RemoteActionEnvelope>,
    stop: Arc<AtomicBool>,
    stop_notify: Notify,
    auth_notify: Notify,
    ui_version: Arc<AtomicU64>,
}

struct TunnelGuard {
    child: Option<Child>,
    sleep_child: Option<Child>,
    tailscale_serve_bin: Option<String>,
}

impl TunnelGuard {
    fn shutdown(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(ts_bin) = self.tailscale_serve_bin.take() {
            let _ = platform::background_command(&ts_bin)
                .args(["serve", "--https=443", "off"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        if let Some(mut sc) = self.sleep_child.take() {
            let _ = sc.kill();
            let _ = sc.wait();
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

#[derive(Clone)]
pub struct RemoteStopToken(Arc<AtomicBool>);

impl RemoteStopToken {
    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

impl RemoteControlHandle {
    pub fn start(
        runtime: &Arc<tokio::runtime::Runtime>,
        config: &RemoteControlConfig,
        language: UiLanguage,
        sessions: Arc<SessionManager>,
        ui_version: Arc<AtomicU64>,
    ) -> Result<(Self, mpsc::Receiver<RemoteActionEnvelope>), String> {
        let transport = match config.preferred_transport {
            RemoteTransportKind::LanDirect => RemoteTransportKind::CloudflareTunnel,
            other => other,
        };
        let bind_port: u16 = match transport {
            RemoteTransportKind::CustomUrl | RemoteTransportKind::CloudflareNamed => {
                config.effective_fixed_local_port()
            }
            RemoteTransportKind::CloudflareTunnel
            | RemoteTransportKind::Tailscale
            | RemoteTransportKind::LanDirect => 0,
        };
        let bind_addr = format!("127.0.0.1:{bind_port}");
        let std_listener = std::net::TcpListener::bind(&bind_addr).map_err(|e| {
            if bind_port != 0 {
                format!("Failed binding fixed local port {bind_port}: {e}")
            } else {
                format!("Failed binding remote control listener: {e}")
            }
        })?;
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
            transport,
            local_port,
            public_url: Mutex::new(None),
            sessions,
            action_tx,
            stop: Arc::new(AtomicBool::new(false)),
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
            sleep_child,
            tailscale_serve_bin: None,
        }));

        // Spawn async HTTP + WebSocket accept loop on Tokio runtime
        let shared_srv = Arc::clone(&shared);
        runtime.spawn(async move {
            let Ok(listener) = TcpListener::from_std(std_listener) else {
                set_error(
                    &shared_srv,
                    RemoteErrorKind::SetupFailed,
                    "Failed initializing async listener".to_string(),
                );
                return;
            };
            loop {
                // Register the stop waiter BEFORE checking `stop` so a concurrent `notify_waiters()`
                // can never be lost between the check and the select poll.
                let stop_fut = shared_srv.stop_notify.notified();
                tokio::pin!(stop_fut);
                if shared_srv.stop.load(Ordering::Acquire) {
                    break;
                }
                tokio::select! {
                    _ = &mut stop_fut => break,
                    accept_res = listener.accept() => {
                        match accept_res {
                            Ok((stream, addr)) => {
                                let s = Arc::clone(&shared_srv);
                                tokio::spawn(async move {
                                    let conn_stop = s.stop_notify.notified();
                                    tokio::pin!(conn_stop);
                                    if s.stop.load(Ordering::Acquire) {
                                        return;
                                    }
                                    let s_conn = Arc::clone(&s);
                                    tokio::select! {
                                        _ = &mut conn_stop => {}
                                        _ = handle_http_connection(stream, addr, s_conn) => {}
                                    }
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

        // Establish selected remote tunnel off the UI thread
        let shared_tun = Arc::clone(&shared);
        let tunnel_bg = Arc::clone(&tunnel);
        let custom_public_url = config.custom_public_url.clone();
        let cloudflare_token = config.cloudflare_tunnel_token.clone();
        let custom_ssh = CustomSshTunnelSpec::from_config(config);
        std::thread::Builder::new()
            .name("breso-remote-tunnel".to_string())
            .spawn(move || {
                establish_selected_tunnel(
                    transport,
                    local_port,
                    custom_public_url,
                    cloudflare_token,
                    custom_ssh,
                    shared_tun,
                    tunnel_bg,
                );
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
            transport: self.shared.transport,
            local_port: self.shared.local_port,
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

    pub fn stop_token(&self) -> RemoteStopToken {
        RemoteStopToken(Arc::clone(&self.shared.stop))
    }

    pub fn shutdown(&self) {
        {
            let mut phase = self.shared.phase.lock().unwrap_or_else(|e| e.into_inner());
            self.shared.stop.store(true, Ordering::Release);
            *phase = RemoteServerPhase::Stopped;
        }
        self.shared.stop_notify.notify_waiters();
        self.shared.auth_notify.notify_waiters();
        if let Ok(mut guard) = self.tunnel.lock() {
            guard.shutdown();
        }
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

/// Finds a locally available `cloudflared` binary (Breso's managed `bin/` first, then system PATH).
fn find_cloudflared_binary() -> Option<String> {
    let managed_cf = breso_managed_cloudflared_path();
    if managed_cf.is_file() {
        return Some(managed_cf.to_string_lossy().to_string());
    }
    let path_env = std::env::var("PATH").unwrap_or_default();
    if let Some(p) = platform::resolve_binary_in_path("cloudflared", &path_env) {
        return Some(p);
    }
    #[cfg(unix)]
    {
        for p in [
            "/opt/homebrew/bin/cloudflared",
            "/usr/local/bin/cloudflared",
            "/usr/bin/cloudflared",
        ] {
            if std::path::Path::new(p).is_file() {
                return Some(p.to_string());
            }
        }
    }
    None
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

fn find_tailscale_binary() -> Option<String> {
    let path_env = std::env::var("PATH").unwrap_or_default();
    if let Some(p) = platform::resolve_binary_in_path("tailscale", &path_env) {
        return Some(p);
    }
    #[cfg(target_os = "macos")]
    {
        for p in [
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
            "/opt/homebrew/bin/tailscale",
            "/usr/local/bin/tailscale",
        ] {
            if std::path::Path::new(p).is_file() {
                return Some(p.to_string());
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for p in ["/usr/bin/tailscale", "/usr/local/bin/tailscale"] {
            if std::path::Path::new(p).is_file() {
                return Some(p.to_string());
            }
        }
    }
    #[cfg(windows)]
    {
        for p in [
            r"C:\Program Files\Tailscale\tailscale.exe",
            r"C:\Program Files (x86)\Tailscale\tailscale.exe",
        ] {
            if std::path::Path::new(p).is_file() {
                return Some(p.to_string());
            }
        }
    }
    None
}

/// Probes whether local Tailscale CLI is installed, signed in, and exposes a MagicDNS hostname.
pub fn probe_tailscale_status() -> TailscaleProbeResult {
    let Some(bin) = find_tailscale_binary() else {
        return TailscaleProbeResult {
            binary: None,
            logged_in: false,
            dns_name: None,
        };
    };
    let Ok(out) = platform::background_command(&bin)
        .args(["status", "--json"])
        .output()
    else {
        return TailscaleProbeResult {
            binary: Some(bin),
            logged_in: false,
            dns_name: None,
        };
    };
    if !out.status.success() {
        return TailscaleProbeResult {
            binary: Some(bin),
            logged_in: false,
            dns_name: None,
        };
    }
    let parsed: serde_json::Value = match serde_json::from_slice(&out.stdout) {
        Ok(v) => v,
        Err(_) => {
            return TailscaleProbeResult {
                binary: Some(bin),
                logged_in: false,
                dns_name: None,
            };
        }
    };
    let backend_running = parsed
        .get("BackendState")
        .and_then(|v| v.as_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("Running"));
    let dns_name = parsed
        .get("Self")
        .and_then(|s| s.get("DNSName"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().trim_end_matches('.').to_string())
        .filter(|s| !s.is_empty());
    TailscaleProbeResult {
        binary: Some(bin),
        logged_in: backend_running,
        dns_name,
    }
}

enum TunnelAttemptOutcome {
    /// Connected and ran until stop or runtime disconnect (error already reported if disconnected).
    RanToEnd,
    /// Never became publicly reachable; carries classified error kind & concise diagnostic detail.
    Failed {
        kind: RemoteErrorKind,
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomSshTunnelSpec {
    pub host: String,
    pub identity: Option<String>,
    pub remote_port: u16,
    pub use_keychain: bool,
}

impl CustomSshTunnelSpec {
    pub fn from_config(config: &RemoteControlConfig) -> Option<Self> {
        let host = config
            .custom_ssh_host
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())?
            .to_string();
        let identity = config
            .custom_ssh_identity
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Some(Self {
            host,
            identity,
            remote_port: config.effective_custom_ssh_remote_port(),
            use_keychain: config.custom_ssh_use_keychain,
        })
    }
}

/// Builds validated OpenSSH reverse-tunnel arguments (`ssh -T -N -R 127.0.0.1:<r>:127.0.0.1:<l>`).
pub fn build_custom_ssh_args(
    spec: &CustomSshTunnelSpec,
    local_port: u16,
) -> Result<(Vec<String>, String), String> {
    let parsed = crate::remote_ssh::parse_ssh_target_input(&spec.host, "")?;
    let account = format!("ssh:{}:{}", parsed.host, parsed.port.unwrap_or(22));
    let mut args = vec![
        "-T".to_string(),
        "-N".to_string(),
        "-o".to_string(),
        "ConnectTimeout=12".to_string(),
        "-o".to_string(),
        "StrictHostKeyChecking=accept-new".to_string(),
        "-o".to_string(),
        "ExitOnForwardFailure=yes".to_string(),
        "-o".to_string(),
        "ServerAliveInterval=30".to_string(),
        "-o".to_string(),
        "ServerAliveCountMax=3".to_string(),
    ];
    if spec.use_keychain {
        args.push("-o".to_string());
        args.push("BatchMode=no".to_string());
        args.push("-o".to_string());
        args.push("NumberOfPasswordPrompts=1".to_string());
    } else {
        args.push("-o".to_string());
        args.push("BatchMode=yes".to_string());
    }
    if let Some(port) = parsed.port {
        args.push("-p".to_string());
        args.push(port.to_string());
    }
    if let Some(ref id_raw) = spec.identity {
        let trimmed = id_raw.trim();
        if trimmed.starts_with('-') || trimmed.contains('\n') || trimmed.contains('\r') {
            return Err("Invalid SSH identity file path".to_string());
        }
        let expanded = if let Some(rest) = trimmed
            .strip_prefix("~/")
            .or_else(|| trimmed.strip_prefix("~\\"))
        {
            dirs::home_dir()
                .map(|h| h.join(rest).to_string_lossy().into_owned())
                .unwrap_or_else(|| trimmed.to_string())
        } else {
            trimmed.to_string()
        };
        args.push("-i".to_string());
        args.push(expanded);
    }
    args.push("-R".to_string());
    args.push(format!(
        "127.0.0.1:{}:127.0.0.1:{local_port}",
        spec.remote_port
    ));
    args.push("--".to_string());
    args.push(parsed.host);
    Ok((args, account))
}

fn establish_selected_tunnel(
    transport: RemoteTransportKind,
    local_port: u16,
    custom_public_url: Option<String>,
    cloudflare_token: Option<String>,
    custom_ssh: Option<CustomSshTunnelSpec>,
    shared: Arc<ServerShared>,
    tunnel: Arc<Mutex<TunnelGuard>>,
) {
    match transport {
        RemoteTransportKind::CloudflareTunnel | RemoteTransportKind::LanDirect => {
            establish_auto_public_tunnel(local_port, &shared, &tunnel);
        }
        RemoteTransportKind::Tailscale => {
            establish_tailscale_tunnel(local_port, &shared, &tunnel);
        }
        RemoteTransportKind::CloudflareNamed => {
            establish_cloudflare_named_tunnel(
                local_port,
                custom_public_url,
                cloudflare_token,
                &shared,
                &tunnel,
            );
        }
        RemoteTransportKind::CustomUrl => {
            establish_custom_url_tunnel(
                local_port,
                custom_public_url,
                custom_ssh,
                &shared,
                &tunnel,
            );
        }
    }
}

fn establish_auto_public_tunnel(
    local_port: u16,
    shared: &Arc<ServerShared>,
    tunnel: &Arc<Mutex<TunnelGuard>>,
) {
    // 1) Primary zero-config, zero-download public HTTPS tunnel via built-in OS `ssh` (`localhost.run`).
    set_status_hint(shared, RemoteStatusHint::ConnectingTunnel);
    let lhr_err = match try_start_localhost_run_tunnel(local_port, shared, tunnel) {
        TunnelAttemptOutcome::RanToEnd => return,
        TunnelAttemptOutcome::Failed { detail, .. } => detail,
    };
    if shared.stop.load(Ordering::Acquire) {
        return;
    }

    // 2) Automatic fallback over TCP/443: Cloudflare Quick Tunnel (`--protocol http2`).
    let cf_bin = match find_cloudflared_binary() {
        Some(p) => Some(p),
        None => {
            set_status_hint(shared, RemoteStatusHint::DownloadingTunnel);
            auto_install_cloudflared(shared)
        }
    };
    if shared.stop.load(Ordering::Acquire) {
        return;
    }
    let Some(cf_bin) = cf_bin else {
        set_error(
            shared,
            RemoteErrorKind::SetupFailed,
            format!("{lhr_err} · cf: cloudflared download failed"),
        );
        return;
    };

    set_status_hint(shared, RemoteStatusHint::ConnectingTunnel);
    match try_start_cloudflared_tunnel(&cf_bin, local_port, shared, tunnel) {
        TunnelAttemptOutcome::RanToEnd => {}
        TunnelAttemptOutcome::Failed { kind, detail } => {
            if !shared.stop.load(Ordering::Acquire) {
                set_error(shared, kind, format!("{lhr_err} · {detail}"));
            }
        }
    }
}

fn establish_tailscale_tunnel(
    local_port: u16,
    shared: &Arc<ServerShared>,
    tunnel: &Arc<Mutex<TunnelGuard>>,
) {
    set_status_hint(shared, RemoteStatusHint::ConnectingTunnel);
    let probe = probe_tailscale_status();
    let Some(ts_bin) = probe.binary else {
        set_error(
            shared,
            RemoteErrorKind::ConfigRequired,
            "tailscale: CLI not found on this machine".to_string(),
        );
        return;
    };
    if !probe.logged_in {
        set_error(
            shared,
            RemoteErrorKind::ConfigRequired,
            "tailscale: installed but not signed in / running".to_string(),
        );
        return;
    }
    let Some(dns_name) = probe.dns_name else {
        set_error(
            shared,
            RemoteErrorKind::ConfigRequired,
            "tailscale: MagicDNS hostname unavailable (enable MagicDNS & HTTPS in Tailscale Admin)"
                .to_string(),
        );
        return;
    };

    let target = format!("http://127.0.0.1:{local_port}");
    let out = platform::background_command(&ts_bin)
        .args(["serve", "--bg", &target])
        .stdin(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => {
            if shared.stop.load(Ordering::Acquire) {
                let _ = platform::background_command(&ts_bin)
                    .args(["serve", "--https=443", "off"])
                    .status();
                return;
            }
            if let Ok(mut g) = tunnel.lock() {
                g.tailscale_serve_bin = Some(ts_bin);
            }
            set_status_hint(shared, RemoteStatusHint::LivePublic);
            set_running_url(shared, format!("https://{dns_name}"));
        }
        Ok(o) => {
            let err_txt = String::from_utf8_lossy(&o.stderr);
            let first = err_txt
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("tailscale serve failed (enable HTTPS certificates in Tailscale Admin)");
            set_error(
                shared,
                RemoteErrorKind::ConfigRequired,
                format!("tailscale: {}", truncate_diag(first, 110)),
            );
        }
        Err(e) => {
            set_error(
                shared,
                RemoteErrorKind::SetupFailed,
                format!("tailscale: failed launching CLI ({e})"),
            );
        }
    }
}

fn establish_cloudflare_named_tunnel(
    local_port: u16,
    custom_public_url: Option<String>,
    cloudflare_token: Option<String>,
    shared: &Arc<ServerShared>,
    tunnel: &Arc<Mutex<TunnelGuard>>,
) {
    let token = cloudflare_token
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let public_url = custom_public_url
        .as_deref()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .unwrap_or_default();

    if token.is_empty() {
        set_error(
            shared,
            RemoteErrorKind::ConfigRequired,
            "cf-named: Cloudflare Tunnel Token is empty".to_string(),
        );
        return;
    }
    if !public_url.starts_with("https://") {
        set_error(
            shared,
            RemoteErrorKind::ConfigRequired,
            "cf-named: bound HTTPS domain is required (https://...)".to_string(),
        );
        return;
    }

    let cf_bin = match find_cloudflared_binary() {
        Some(p) => Some(p),
        None => {
            set_status_hint(shared, RemoteStatusHint::DownloadingTunnel);
            auto_install_cloudflared(shared)
        }
    };
    if shared.stop.load(Ordering::Acquire) {
        return;
    }
    let Some(cf_bin) = cf_bin else {
        set_error(
            shared,
            RemoteErrorKind::SetupFailed,
            "cf-named: failed to download cloudflared binary".to_string(),
        );
        return;
    };

    set_status_hint(shared, RemoteStatusHint::ConnectingTunnel);
    let mut consecutive_reconnects: u32 = 0;
    loop {
        if shared.stop.load(Ordering::Acquire) {
            return;
        }

        // Security: pass tunnel token strictly via TUNNEL_TOKEN env var (NEVER in argv).
        let spawn_res = platform::background_command(&cf_bin)
            .args(["tunnel", "--no-autoupdate", "--protocol", "http2", "run"])
            .env("TUNNEL_TOKEN", &token)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn();

        let mut child = match spawn_res {
            Ok(c) => c,
            Err(e) => {
                if consecutive_reconnects == 0 {
                    set_error(
                        shared,
                        RemoteErrorKind::SetupFailed,
                        format!("cf-named: failed to start cloudflared ({e})"),
                    );
                    return;
                }
                let Some(wait_secs) = cf_named_reconnect_delay_secs(consecutive_reconnects) else {
                    set_error(
                        shared,
                        RemoteErrorKind::Disconnected,
                        format!("cf-named: failed to restart cloudflared ({e})"),
                    );
                    return;
                };
                consecutive_reconnects += 1;
                let mut phase = shared.phase.lock().unwrap_or_else(|e| e.into_inner());
                if !shared.stop.load(Ordering::Acquire) {
                    *phase = RemoteServerPhase::Starting;
                    drop(phase);
                    set_status_hint(shared, RemoteStatusHint::ConnectingTunnel);
                }
                if !sleep_with_stop(shared, Duration::from_secs(wait_secs)) {
                    return;
                }
                continue;
            }
        };
        let Some(stderr) = child.stderr.take() else {
            let _ = child.kill();
            let _ = child.wait();
            set_error(
                shared,
                RemoteErrorKind::SetupFailed,
                "cf-named: failed attaching stderr pipe".to_string(),
            );
            return;
        };
        {
            let mut g = tunnel.lock().unwrap_or_else(|e| e.into_inner());
            if shared.stop.load(Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            g.child = Some(child);
        }

        let reader = BufReader::new(stderr);
        let mut connected = false;
        let mut connected_at: Option<Instant> = None;
        let mut err_lines: Vec<String> = Vec::new();
        for line in reader.lines().map_while(Result::ok) {
            if shared.stop.load(Ordering::Acquire) {
                kill_tunnel_child(tunnel);
                return;
            }
            if !connected {
                let lower = line.to_ascii_lowercase();
                if lower.contains("registered tunnel connection") {
                    set_status_hint(shared, RemoteStatusHint::VerifyingReachability);
                    match verify_public_url_reachable(&public_url) {
                        Ok(()) => {
                            connected = true;
                            connected_at = Some(Instant::now());
                            set_status_hint(shared, RemoteStatusHint::LivePublic);
                            set_running_url(shared, public_url.clone());
                        }
                        Err(probe_err) => {
                            kill_tunnel_child(tunnel);
                            if shared.stop.load(Ordering::Acquire) {
                                return;
                            }
                            if consecutive_reconnects == 0 {
                                set_error(
                                    shared,
                                    RemoteErrorKind::NetworkBlocked,
                                    format!(
                                        "cf-named: tunnel connected, but {public_url}/api/health failed ({probe_err}); ensure service points to http://127.0.0.1:{local_port}"
                                    ),
                                );
                                return;
                            }
                            // Treat transient health-probe failure during reconnect as a failed attempt.
                            err_lines.push(format!("health probe failed: {probe_err}"));
                            break;
                        }
                    }
                } else if err_lines.len() < 12 {
                    err_lines.push(line);
                }
            }
        }

        kill_tunnel_child(tunnel);
        if shared.stop.load(Ordering::Acquire) {
            return;
        }

        if !connected && consecutive_reconnects == 0 {
            let (kind, diag) = classify_cloudflared_stderr_error(&err_lines, true);
            set_error(shared, kind, diag);
            return;
        }

        // Reset backoff after a stable run (>= 60s) so transient later blips recover promptly.
        if connected_at.is_some_and(|t| t.elapsed() >= Duration::from_secs(60)) {
            consecutive_reconnects = 0;
        }
        let Some(wait_secs) = cf_named_reconnect_delay_secs(consecutive_reconnects) else {
            set_error(
                shared,
                RemoteErrorKind::Disconnected,
                "cf-named: tunnel process disconnected after 5 reconnect attempts".to_string(),
            );
            return;
        };
        consecutive_reconnects += 1;
        let mut phase = shared.phase.lock().unwrap_or_else(|e| e.into_inner());
        if !shared.stop.load(Ordering::Acquire) {
            *phase = RemoteServerPhase::Starting;
            drop(phase);
            set_status_hint(shared, RemoteStatusHint::ConnectingTunnel);
        }
        if !sleep_with_stop(shared, Duration::from_secs(wait_secs)) {
            return;
        }
    }
}

/// Bounded exponential backoff (in seconds) for fixed-domain Cloudflare Named Tunnels.
fn cf_named_reconnect_delay_secs(attempt: u32) -> Option<u64> {
    const DELAYS: [u64; 5] = [2, 4, 8, 15, 30];
    DELAYS.get(attempt as usize).copied()
}

/// Sleeps up to `duration`, returning `false` early if `shared.stop` is triggered.
fn sleep_with_stop(shared: &Arc<ServerShared>, duration: Duration) -> bool {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if shared.stop.load(Ordering::Acquire) {
            return false;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        std::thread::sleep(remaining.min(Duration::from_millis(200)));
    }
    !shared.stop.load(Ordering::Acquire)
}

fn establish_custom_url_tunnel(
    local_port: u16,
    custom_public_url: Option<String>,
    custom_ssh: Option<CustomSshTunnelSpec>,
    shared: &Arc<ServerShared>,
    tunnel: &Arc<Mutex<TunnelGuard>>,
) {
    let url = custom_public_url
        .as_deref()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .unwrap_or_default();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        set_error(
            shared,
            RemoteErrorKind::ConfigRequired,
            "custom: public URL is required (https://your-domain.com)".to_string(),
        );
        return;
    }

    let Some(spec) = custom_ssh else {
        set_status_hint(shared, RemoteStatusHint::LivePublic);
        set_running_url(shared, url);
        return;
    };

    let (args, keychain_account) = match build_custom_ssh_args(&spec, local_port) {
        Ok(v) => v,
        Err(e) => {
            set_error(shared, RemoteErrorKind::ConfigRequired, format!("ssh: {e}"));
            return;
        }
    };

    let mut backoff_secs = 2u64;
    let mut ever_connected = false;
    while !shared.stop.load(Ordering::Acquire) {
        set_status_hint(shared, RemoteStatusHint::ConnectingTunnel);
        let mut cmd = platform::background_command("ssh");
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if spec.use_keychain {
            crate::remote_ssh::apply_ssh_askpass_account_cmd(&mut cmd, &keychain_account);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                set_error(
                    shared,
                    RemoteErrorKind::SetupFailed,
                    format!("ssh: failed launching OpenSSH ({e})"),
                );
                return;
            }
        };
        let stderr_buf: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let stderr_handle = child.stderr.take().map(|stderr| {
            let buf = Arc::clone(&stderr_buf);
            std::thread::spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines().map_while(Result::ok) {
                    let t = line.trim().to_string();
                    if !t.is_empty() {
                        if let Ok(mut g) = buf.lock() {
                            if g.len() < 20 {
                                g.push(t);
                            }
                        }
                    }
                }
            })
        });
        if let Ok(mut g) = tunnel.lock() {
            g.child = Some(child);
        }

        // Wait up to ~12s for SSH tunnel + public HTTPS `/api/health` to come online.
        let mut reached = false;
        let mut exited_early = false;
        let mut last_health_err = String::new();
        for attempt in 0..8 {
            if shared.stop.load(Ordering::Acquire) {
                kill_tunnel_child(tunnel);
                return;
            }
            std::thread::sleep(Duration::from_millis(if attempt == 0 { 900 } else { 1100 }));
            let done = tunnel
                .lock()
                .ok()
                .and_then(|mut g| g.child.as_mut().and_then(|c| c.try_wait().ok().flatten()))
                .is_some();
            if done {
                exited_early = true;
                break;
            }
            match verify_public_url_reachable(&url) {
                Ok(()) => {
                    reached = true;
                    break;
                }
                Err(e) => last_health_err = e,
            }
        }

        if reached {
            ever_connected = true;
            backoff_secs = 2;
            set_status_hint(shared, RemoteStatusHint::LivePublic);
            set_running_url(shared, url.clone());
            // Keep monitoring child until stop or drop.
            while !shared.stop.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(800));
                let done = tunnel
                    .lock()
                    .ok()
                    .and_then(|mut g| g.child.as_mut().and_then(|c| c.try_wait().ok().flatten()))
                    .is_some();
                if done {
                    break;
                }
            }
            kill_tunnel_child(tunnel);
            if let Some(h) = stderr_handle {
                let _ = h.join();
            }
            if shared.stop.load(Ordering::Acquire) {
                return;
            }
            log::warn!("Managed VPS SSH tunnel dropped; reconnecting...");
            set_status_hint(shared, RemoteStatusHint::ConnectingTunnel);
            if let Ok(mut p) = shared.phase.lock() {
                *p = RemoteServerPhase::Starting;
            }
        } else {
            kill_tunnel_child(tunnel);
            if let Some(h) = stderr_handle {
                let _ = h.join();
            }
            if !ever_connected {
                let diag = if exited_early {
                    stderr_buf
                        .lock()
                        .ok()
                        .and_then(|g| g.last().cloned())
                        .unwrap_or_else(|| "SSH exited before tunnel was ready".to_string())
                } else if !last_health_err.is_empty() {
                    format!("VPS reachable check failed ({last_health_err})")
                } else {
                    "VPS tunnel timed out".to_string()
                };
                set_error(
                    shared,
                    RemoteErrorKind::SetupFailed,
                    format!("ssh: {}", truncate_diag(&diag, 120)),
                );
                return;
            }
        }

        for _ in 0..(backoff_secs * 5) {
            if shared.stop.load(Ordering::Acquire) {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        backoff_secs = (backoff_secs * 2).min(10);
    }
}

fn kill_tunnel_child(tunnel: &Arc<Mutex<TunnelGuard>>) {
    if let Ok(mut g) = tunnel.lock() {
        if let Some(mut c) = g.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// Starts a zero-download public HTTPS tunnel via the OS's built-in `ssh` client (`nokey@localhost.run`),
/// verifies `/api/health` over the assigned public URL before going Live, and keeps draining stdout until exit.
fn try_start_localhost_run_tunnel(
    local_port: u16,
    shared: &Arc<ServerShared>,
    tunnel: &Arc<Mutex<TunnelGuard>>,
) -> TunnelAttemptOutcome {
    let null_hosts = if cfg!(windows) {
        "UserKnownHostsFile=NUL"
    } else {
        "UserKnownHostsFile=/dev/null"
    };
    let spawn_res = platform::background_command("ssh")
        .args([
            "-T",
            "-o",
            "BatchMode=yes",
            "-o",
            "PubkeyAuthentication=no",
            "-o",
            "StrictHostKeyChecking=no",
            "-o",
            null_hosts,
            "-o",
            "ConnectTimeout=8",
            "-o",
            "ServerAliveInterval=30",
            "-o",
            "ServerAliveCountMax=3",
            "-o",
            "ExitOnForwardFailure=yes",
            "-R",
            &format!("80:127.0.0.1:{local_port}"),
            "nokey@localhost.run",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();

    let mut child = match spawn_res {
        Ok(c) => c,
        Err(e) => {
            return TunnelAttemptOutcome::Failed {
                kind: RemoteErrorKind::NetworkBlocked,
                detail: format!("lhr: ssh unavailable ({e})"),
            };
        }
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return TunnelAttemptOutcome::Failed {
            kind: RemoteErrorKind::SetupFailed,
            detail: "lhr: stdout pipe failed".to_string(),
        };
    };
    let stderr_buf: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    if let Some(stderr) = child.stderr.take() {
        let buf_clone = Arc::clone(&stderr_buf);
        let _ = std::thread::Builder::new()
            .name("breso-lhr-stderr".to_string())
            .spawn(move || {
                let r = BufReader::new(stderr);
                for line in r.lines().map_while(Result::ok) {
                    if let Ok(mut b) = buf_clone.lock() {
                        if b.len() < 8 {
                            b.push(line);
                        }
                    }
                }
            });
    }
    if let Ok(mut g) = tunnel.lock() {
        g.child = Some(child);
    }

    let reader = BufReader::new(stdout);
    let mut connected = false;
    for line in reader.lines().map_while(Result::ok) {
        if shared.stop.load(Ordering::Acquire) {
            return TunnelAttemptOutcome::RanToEnd;
        }
        if !connected {
            if let Some(url) = extract_lhr_life_url(&line) {
                set_status_hint(shared, RemoteStatusHint::VerifyingReachability);
                match verify_public_url_reachable(&url) {
                    Ok(()) => {
                        connected = true;
                        set_status_hint(shared, RemoteStatusHint::LivePublic);
                        set_running_url(shared, url);
                    }
                    Err(probe_err) => {
                        kill_tunnel_child(tunnel);
                        return TunnelAttemptOutcome::Failed {
                            kind: RemoteErrorKind::NetworkBlocked,
                            detail: format!("lhr: {probe_err}"),
                        };
                    }
                }
            }
        }
    }

    if shared.stop.load(Ordering::Acquire) {
        return TunnelAttemptOutcome::RanToEnd;
    }

    if !connected {
        kill_tunnel_child(tunnel);
        let lines = stderr_buf.lock().map(|v| v.clone()).unwrap_or_default();
        return TunnelAttemptOutcome::Failed {
            kind: RemoteErrorKind::NetworkBlocked,
            detail: summarize_ssh_stderr(&lines),
        };
    }

    set_error(
        shared,
        RemoteErrorKind::Disconnected,
        "lhr: tunnel session ended".to_string(),
    );
    TunnelAttemptOutcome::RanToEnd
}

fn try_start_cloudflared_tunnel(
    cf_bin: &str,
    local_port: u16,
    shared: &Arc<ServerShared>,
    tunnel: &Arc<Mutex<TunnelGuard>>,
) -> TunnelAttemptOutcome {
    let spawn_res = platform::background_command(cf_bin)
        .args([
            "tunnel",
            "--no-autoupdate",
            "--protocol",
            "http2",
            "--url",
            &format!("http://127.0.0.1:{local_port}"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();

    let mut child = match spawn_res {
        Ok(c) => c,
        Err(e) => {
            return TunnelAttemptOutcome::Failed {
                kind: RemoteErrorKind::SetupFailed,
                detail: format!("cf: failed to start ({e})"),
            };
        }
    };
    let Some(stderr) = child.stderr.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return TunnelAttemptOutcome::Failed {
            kind: RemoteErrorKind::SetupFailed,
            detail: "cf: stderr pipe failed".to_string(),
        };
    };
    if let Ok(mut g) = tunnel.lock() {
        g.child = Some(child);
    }

    let reader = BufReader::new(stderr);
    let mut connected = false;
    let mut err_lines: Vec<String> = Vec::new();
    for line in reader.lines().map_while(Result::ok) {
        if shared.stop.load(Ordering::Acquire) {
            return TunnelAttemptOutcome::RanToEnd;
        }
        if !connected {
            if let Some(url) = extract_trycloudflare_url(&line) {
                set_status_hint(shared, RemoteStatusHint::VerifyingReachability);
                match verify_public_url_reachable(&url) {
                    Ok(()) => {
                        connected = true;
                        set_status_hint(shared, RemoteStatusHint::LivePublic);
                        set_running_url(shared, url);
                    }
                    Err(probe_err) => {
                        kill_tunnel_child(tunnel);
                        return TunnelAttemptOutcome::Failed {
                            kind: RemoteErrorKind::NetworkBlocked,
                            detail: format!("cf: {probe_err}"),
                        };
                    }
                }
            } else if err_lines.len() < 16 {
                err_lines.push(line);
            }
        }
    }

    if shared.stop.load(Ordering::Acquire) {
        return TunnelAttemptOutcome::RanToEnd;
    }

    if !connected {
        kill_tunnel_child(tunnel);
        let (kind, detail) = classify_cloudflared_stderr_error(&err_lines, false);
        return TunnelAttemptOutcome::Failed { kind, detail };
    }

    set_error(
        shared,
        RemoteErrorKind::Disconnected,
        "cf: tunnel disconnected".to_string(),
    );
    TunnelAttemptOutcome::RanToEnd
}

/// Performs an end-to-end public HTTP check against `<public_url>/api/health` so Breso never
/// presents a dead or rate-limited QR code as "Running".
pub fn verify_public_url_reachable(public_url: &str) -> Result<(), String> {
    let health_url = format!("{}/api/health", public_url.trim_end_matches('/'));
    let curl_bin = if cfg!(windows) { "curl.exe" } else { "curl" };
    let mut last_err = String::new();
    for attempt in 0..2 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(850));
        }
        let out = platform::background_command(curl_bin)
            .args([
                "-fsS",
                "--connect-timeout",
                "3",
                "--max-time",
                "4",
                &health_url,
            ])
            .output();
        match out {
            Ok(o) if o.status.success() => {
                let body = String::from_utf8_lossy(&o.stdout);
                if is_valid_breso_health_payload(&body) {
                    return Ok(());
                }
                last_err = "unexpected health response".to_string();
            }
            Ok(o) => {
                let stderr = String::from_utf8_lossy(&o.stderr);
                last_err = summarize_curl_error(&stderr, o.status.code());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Do not block a working tunnel on minimal Linux hosts without `curl`.
                return Ok(());
            }
            Err(e) => {
                last_err = format!("probe error ({e})");
                break;
            }
        }
    }
    Err(last_err)
}

pub fn is_valid_breso_health_payload(body: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return false;
    };
    v.get("ok").and_then(|x| x.as_bool()) == Some(true)
        && v.get("app").and_then(|x| x.as_str()) == Some("Breso")
}

pub fn summarize_curl_error(stderr: &str, exit_code: Option<i32>) -> String {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("429") {
        return "HTTP 429".to_string();
    }
    if lower.contains("502") {
        return "HTTP 502".to_string();
    }
    if lower.contains("503") {
        return "HTTP 503".to_string();
    }
    if lower.contains("530") {
        return "HTTP 530".to_string();
    }
    if lower.contains("404") {
        return "HTTP 404".to_string();
    }
    match exit_code {
        Some(6) => "DNS resolve failed".to_string(),
        Some(7) => "connection refused".to_string(),
        Some(28) => "timeout".to_string(),
        Some(35) => "TLS handshake failed".to_string(),
        Some(22) => "HTTP error".to_string(),
        Some(code) => format!("probe exit {code}"),
        None => "probe failed".to_string(),
    }
}

pub fn classify_cloudflared_stderr_error(
    lines: &[String],
    named: bool,
) -> (RemoteErrorKind, String) {
    let prefix = if named { "cf-named" } else { "cf" };
    let joined = lines.join("\n");
    let lower = joined.to_ascii_lowercase();
    if lower.contains("429") || lower.contains("too many requests") || lower.contains("rate limit")
    {
        return (
            RemoteErrorKind::RateLimited,
            format!("{prefix}: HTTP 429 rate limited"),
        );
    }
    if named
        && (lower.contains("invalid")
            || lower.contains("unauthorized")
            || lower.contains("not valid")
            || lower.contains("token"))
    {
        return (
            RemoteErrorKind::ConfigRequired,
            format!("{prefix}: invalid or expired tunnel token"),
        );
    }
    if lower.contains("timeout") || lower.contains("i/o timeout") {
        return (
            RemoteErrorKind::NetworkBlocked,
            format!("{prefix}: timeout"),
        );
    }
    if lower.contains("no such host") || lower.contains("dns") {
        return (
            RemoteErrorKind::NetworkBlocked,
            format!("{prefix}: DNS lookup failed"),
        );
    }
    let last_err = lines
        .iter()
        .rev()
        .find(|l| {
            let ll = l.to_ascii_lowercase();
            ll.contains("err") || ll.contains("fail")
        })
        .map(|s| truncate_diag(s.trim(), 72))
        .unwrap_or_else(|| "exited before connecting".to_string());
    (
        RemoteErrorKind::NetworkBlocked,
        format!("{prefix}: {last_err}"),
    )
}

fn summarize_ssh_stderr(lines: &[String]) -> String {
    let joined = lines.join(" ");
    let lower = joined.to_ascii_lowercase();
    if lower.contains("timed out") {
        return "lhr: SSH port 22 timeout".to_string();
    }
    if lower.contains("connection refused") {
        return "lhr: connection refused".to_string();
    }
    if lower.contains("could not resolve") || lower.contains("nodename") {
        return "lhr: DNS lookup failed".to_string();
    }
    if lower.contains("permission denied") {
        return "lhr: SSH auth rejected".to_string();
    }
    if let Some(first) = lines
        .iter()
        .map(|s| s.trim())
        .find(|l| !l.is_empty() && !l.starts_with("Warning: Permanently added"))
    {
        return format!("lhr: {}", truncate_diag(first, 64));
    }
    "lhr: exited before URL".to_string()
}

fn truncate_diag(s: &str, max_chars: usize) -> String {
    let clean: String = s.chars().filter(|c| !c.is_control()).collect();
    if clean.chars().count() <= max_chars {
        clean
    } else {
        let mut out: String = clean.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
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
    let mut phase = shared.phase.lock().unwrap_or_else(|e| e.into_inner());
    if shared.stop.load(Ordering::Acquire) {
        return;
    }
    *shared.public_url.lock().unwrap_or_else(|e| e.into_inner()) = Some(url);
    *phase = RemoteServerPhase::Running;
    shared.ui_version.fetch_add(1, Ordering::Release);
}

fn set_error(shared: &Arc<ServerShared>, kind: RemoteErrorKind, detail: String) {
    let mut phase = shared.phase.lock().unwrap_or_else(|e| e.into_inner());
    if shared.stop.load(Ordering::Acquire) {
        return;
    }
    *phase = RemoteServerPhase::Error { kind, detail };
    shared.ui_version.fetch_add(1, Ordering::Release);
}

pub fn extract_lhr_life_url(line: &str) -> Option<String> {
    let idx = line.find("https://")?;
    let rest = &line[idx..];
    let end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '|' | '"' | '\'' | ')' | ']'))
        .unwrap_or(rest.len());
    let candidate = rest[..end].trim_end_matches('/');
    if candidate.ends_with(".lhr.life") && candidate.len() > 20 {
        Some(candidate.to_string())
    } else {
        None
    }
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
    if shared.stop.load(Ordering::Acquire) {
        return serde_json::json!({ "ok": false, "error": "Remote control stopped" });
    }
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
    if shared.stop.load(Ordering::Acquire) {
        return;
    }
    let Some(req) = read_http_request(&mut stream).await else {
        return;
    };
    if shared.stop.load(Ordering::Acquire) {
        return;
    }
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
                    let action = if device.access_mode == RemoteAccessMode::FullControl {
                        RemoteAction::FocusSession { session_id: sid }
                    } else {
                        RemoteAction::PreviewSession { session_id: sid }
                    };
                    let val = dispatch_workspace_action(&shared, action).await;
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
        if let Err(err) =
            sess.write_input(text.as_bytes(), crate::session_manager::InputOrigin::User)
        {
            let msg = match err {
                crate::session_manager::WriteError::QueueFull => {
                    "Input queue is full — retry shortly"
                }
                crate::session_manager::WriteError::Closed => "Session input is closed",
            };
            return serde_json::json!({ "ok": false, "error": msg });
        }
    }
    if enter {
        if !text.is_empty() {
            // Brief gap so Claude Code / Codex / agy TUI finishes ingesting pasted text before Enter
            tokio::time::sleep(Duration::from_millis(45)).await;
        }
        if let Err(err) = sess.write_input(b"\r", crate::session_manager::InputOrigin::User) {
            let msg = match err {
                crate::session_manager::WriteError::QueueFull => {
                    "Input queue is full — retry shortly"
                }
                crate::session_manager::WriteError::Closed => "Session input is closed",
            };
            return serde_json::json!({ "ok": false, "error": msg });
        }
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
        "1" => Some(b"1"),
        "2" => Some(b"2"),
        "3" => Some(b"3"),
        "4" => Some(b"4"),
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
    if let Err(err) = sess.write_input(seq, crate::session_manager::InputOrigin::User) {
        let msg = match err {
            crate::session_manager::WriteError::QueueFull => "Input queue is full — retry shortly",
            crate::session_manager::WriteError::Closed => "Session input is closed",
        };
        return serde_json::json!({ "ok": false, "error": msg });
    }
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

    // 2. CSWSH protection: if Origin header is present, it must parse and its host must match Host
    if let (Some(origin), Some(host)) = (req.headers.get("origin"), req.headers.get("host")) {
        let Ok(parsed) = url::Url::parse(origin) else {
            write_http_response(
                &mut stream,
                403,
                "Forbidden",
                "text/plain",
                &[],
                b"Invalid Origin",
            )
            .await;
            return;
        };
        let origin_host = match (parsed.host_str(), parsed.port()) {
            (Some(h), Some(p)) => format!("{h}:{p}"),
            (Some(h), None) => h.to_string(),
            _ => String::new(),
        };
        let host_only = host.split(':').next().unwrap_or(host);
        let origin_only = parsed.host_str().unwrap_or("");
        if !origin_host.eq_ignore_ascii_case(host) && !origin_only.eq_ignore_ascii_case(host_only) {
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
    Subscribe { session_id: String },
    Ping,
}

fn build_screen_ws_message(
    session_id: &str,
    prev: Option<&RemoteScreenFrame>,
    next: &RemoteScreenFrame,
) -> Option<String> {
    if let Some(old) = prev {
        if old == next {
            return None;
        }
        // Send compact line-level incremental patch when grid width is unchanged and changes are localized
        if old.cols == next.cols && !next.lines.is_empty() {
            let mut changed: Vec<(usize, &str)> = Vec::new();
            for (idx, line) in next.lines.iter().enumerate() {
                if old.lines.get(idx) != Some(line) {
                    changed.push((idx, line.as_str()));
                }
            }
            let threshold = (next.lines.len() * 3 / 5).max(8);
            if changed.len() <= threshold {
                return Some(
                    serde_json::json!({
                        "type": "screen_patch",
                        "session_id": session_id,
                        "seq": next.seq,
                        "cols": next.cols,
                        "rows": next.rows,
                        "total_lines": next.lines.len(),
                        "changed": changed,
                        "clean_lines": next.clean_lines,
                        "actions": next.actions,
                    })
                    .to_string(),
                );
            }
        }
    }
    Some(
        serde_json::json!({
            "type": "screen",
            "session_id": session_id,
            "seq": next.seq,
            "cols": next.cols,
            "rows": next.rows,
            "lines": next.lines,
            "clean_lines": next.clean_lines,
            "actions": next.actions,
        })
        .to_string(),
    )
}

async fn run_ws_session(mut stream: TcpStream, device_id: String, shared: Arc<ServerShared>) {
    let mut active_sid: Option<String> = None;
    let mut output_rx: Option<tokio::sync::broadcast::Receiver<(u64, String)>> = None;
    let mut last_frame: Option<RemoteScreenFrame> = None;
    let mut frame_dirty = false;
    let mut ws_buf: Vec<u8> = Vec::with_capacity(4096);
    let mut flush_tick = tokio::time::interval(Duration::from_millis(130));
    flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut sync_tick = tokio::time::interval(Duration::from_millis(1200));
    sync_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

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

        // Process any complete frame already buffered before awaiting the socket again.
        let parsed = match try_parse_ws_frame(&mut ws_buf) {
            WsParse::Frame(opcode, payload) => Some((opcode, payload)),
            WsParse::Incomplete => None,
            WsParse::Invalid => break,
        };
        if let Some((opcode, payload)) = parsed {
            if !handle_ws_client_frame(
                opcode,
                payload,
                &mut stream,
                &shared,
                &mut active_sid,
                &mut output_rx,
                &mut last_frame,
                &mut frame_dirty,
            )
            .await
            {
                break;
            }
            continue;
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
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        frame_dirty = true;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        output_rx = None;
                        frame_dirty = true;
                    }
                }
            }
            _ = flush_tick.tick(), if frame_dirty => {
                frame_dirty = false;
                if let Some(ref sid) = active_sid {
                    if let Some(sess) = shared.sessions.get(sid) {
                        let next = sess.serialize_remote_screen(220);
                        if let Some(payload) = build_screen_ws_message(sid, last_frame.as_ref(), &next) {
                            if ws_write_frame(&mut stream, 0x1, payload.as_bytes()).await.is_err() {
                                break;
                            }
                        }
                        last_frame = Some(next);
                    }
                }
            }
            _ = sync_tick.tick() => {
                if let Some(ref sid) = active_sid {
                    if let Some(sess) = shared.sessions.get(sid) {
                        if output_rx.is_none() {
                            output_rx = Some(sess.subscribe_output_notifier());
                        }
                        let cur_seq = sess.current_output_seq();
                        if last_frame.as_ref().is_none_or(|f| f.seq != cur_seq) {
                            let next = sess.serialize_remote_screen(220);
                            if let Some(payload) = build_screen_ws_message(sid, last_frame.as_ref(), &next) {
                                if ws_write_frame(&mut stream, 0x1, payload.as_bytes()).await.is_err() {
                                    break;
                                }
                            }
                            last_frame = Some(next);
                        }
                    }
                }
            }
            read_res = stream.read_buf(&mut ws_buf) => {
                match read_res {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if ws_buf.len() > MAX_WS_BUFFER_BYTES {
                            break;
                        }
                    }
                }
            }
        }
    }
}

const MAX_WS_PAYLOAD_BYTES: usize = 256 * 1024;
const MAX_WS_BUFFER_BYTES: usize = MAX_WS_PAYLOAD_BYTES + 64;

enum WsParse {
    Incomplete,
    Frame(u8, Vec<u8>),
    Invalid,
}

fn try_parse_ws_frame(buf: &mut Vec<u8>) -> WsParse {
    if buf.len() < 2 {
        return WsParse::Incomplete;
    }
    let opcode = buf[0] & 0x0F;
    let masked = (buf[1] & 0x80) != 0;
    let len_byte = (buf[1] & 0x7F) as u64;
    let mut offset = 2usize;
    let payload_len = if len_byte <= 125 {
        len_byte as usize
    } else if len_byte == 126 {
        if buf.len() < offset + 2 {
            return WsParse::Incomplete;
        }
        let len = u16::from_be_bytes([buf[offset], buf[offset + 1]]) as usize;
        offset += 2;
        len
    } else {
        if buf.len() < offset + 8 {
            return WsParse::Incomplete;
        }
        let raw = u64::from_be_bytes([
            buf[offset],
            buf[offset + 1],
            buf[offset + 2],
            buf[offset + 3],
            buf[offset + 4],
            buf[offset + 5],
            buf[offset + 6],
            buf[offset + 7],
        ]);
        offset += 8;
        if raw > MAX_WS_PAYLOAD_BYTES as u64 {
            return WsParse::Invalid;
        }
        raw as usize
    };
    if payload_len > MAX_WS_PAYLOAD_BYTES {
        return WsParse::Invalid;
    }
    // Control frames must have payload <= 125 bytes (RFC 6455 section 5.5).
    if opcode >= 0x8 && payload_len > 125 {
        return WsParse::Invalid;
    }
    let mask_key = if masked {
        if buf.len() < offset + 4 {
            return WsParse::Incomplete;
        }
        let m = [
            buf[offset],
            buf[offset + 1],
            buf[offset + 2],
            buf[offset + 3],
        ];
        offset += 4;
        Some(m)
    } else {
        None
    };
    let total = match offset.checked_add(payload_len) {
        Some(t) => t,
        None => return WsParse::Invalid,
    };
    if buf.len() < total {
        return WsParse::Incomplete;
    }
    let mut payload = buf[offset..total].to_vec();
    buf.drain(..total);
    if let Some(m) = mask_key {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i % 4];
        }
    }
    WsParse::Frame(opcode, payload)
}

#[allow(clippy::too_many_arguments)]
async fn handle_ws_client_frame(
    opcode: u8,
    payload: Vec<u8>,
    stream: &mut TcpStream,
    shared: &Arc<ServerShared>,
    active_sid: &mut Option<String>,
    output_rx: &mut Option<tokio::sync::broadcast::Receiver<(u64, String)>>,
    last_frame: &mut Option<RemoteScreenFrame>,
    frame_dirty: &mut bool,
) -> bool {
    match opcode {
        0x8 => {
            let _ = ws_write_frame(stream, 0x8, &[]).await;
            return false;
        }
        0x9 => {
            if ws_write_frame(stream, 0xA, &payload).await.is_err() {
                return false;
            }
        }
        0x1 => {
            if let Ok(cmd) = serde_json::from_slice::<WsClientMsg>(&payload) {
                match cmd {
                    WsClientMsg::Ping => {
                        let pong = serde_json::json!({ "type": "pong" }).to_string();
                        if ws_write_frame(stream, 0x1, pong.as_bytes()).await.is_err() {
                            return false;
                        }
                    }
                    WsClientMsg::Subscribe { session_id } => {
                        *active_sid = Some(session_id.clone());
                        *last_frame = None;
                        *frame_dirty = false;
                        if let Some(sess) = shared.sessions.get(&session_id) {
                            *output_rx = Some(sess.subscribe_output_notifier());
                            let frame = sess.serialize_remote_screen(220);
                            if let Some(msg) = build_screen_ws_message(&session_id, None, &frame) {
                                if ws_write_frame(stream, 0x1, msg.as_bytes()).await.is_err() {
                                    return false;
                                }
                            }
                            *last_frame = Some(frame);
                        }
                    }
                }
            }
        }
        _ => {}
    }
    true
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

        let lhr_line =
            "65a0d2322fed75.app.lhr.life tunneled with tls termination, https://65a0d2322fed75.app.lhr.life";
        assert_eq!(
            extract_lhr_life_url(lhr_line).as_deref(),
            Some("https://65a0d2322fed75.app.lhr.life")
        );
        assert!(extract_lhr_life_url("Welcome to localhost.run!").is_none());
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

    #[test]
    fn ws_frame_parser_handles_fragmented_reads_masking_and_control_limits() {
        // Masked text frame containing "hi" (mask [1, 2, 3, 4])
        let full = [0x81u8, 0x82, 0x01, 0x02, 0x03, 0x04, b'h' ^ 1, b'i' ^ 2];
        let mut buf = Vec::new();
        for b in &full[..full.len() - 1] {
            buf.push(*b);
            assert!(matches!(try_parse_ws_frame(&mut buf), WsParse::Incomplete));
        }
        buf.push(*full.last().unwrap());
        match try_parse_ws_frame(&mut buf) {
            WsParse::Frame(0x1, payload) => assert_eq!(payload, b"hi"),
            _ => panic!("expected complete text frame"),
        }
        assert!(buf.is_empty());

        // Control frame (Ping) with extended length (>125 bytes) is invalid per RFC 6455.
        let mut bad = vec![0x89u8, 126, 0x00, 0x7E];
        assert!(matches!(try_parse_ws_frame(&mut bad), WsParse::Invalid));
    }

    #[test]
    fn health_payload_and_error_classification_work_accurately() {
        assert!(is_valid_breso_health_payload(
            r#"{"ok":true,"app":"Breso","paired":false}"#
        ));
        assert!(!is_valid_breso_health_payload(
            "<html>502 Bad Gateway</html>"
        ));
        assert!(!is_valid_breso_health_payload(
            r#"{"ok":true,"app":"Other"}"#
        ));

        let (kind_429, diag_429) = classify_cloudflared_stderr_error(
            &["ERR failed to request quick Tunnel: status 429 Too Many Requests".to_string()],
            false,
        );
        assert_eq!(kind_429, RemoteErrorKind::RateLimited);
        assert!(diag_429.contains("429"));

        let (kind_tok, diag_tok) = classify_cloudflared_stderr_error(
            &["ERR Provided Tunnel token is not valid.".to_string()],
            true,
        );
        assert_eq!(kind_tok, RemoteErrorKind::ConfigRequired);
        assert!(diag_tok.contains("token"));

        assert_eq!(
            summarize_curl_error("curl: (28) Operation timed out", Some(28)),
            "timeout"
        );
        assert_eq!(
            summarize_curl_error("curl: (22) The requested URL returned error: 502", Some(22)),
            "HTTP 502"
        );

        let mut cfg = RemoteControlConfig::default();
        assert_eq!(cfg.effective_fixed_local_port(), 41900);
        cfg.custom_local_port = Some(80); // privileged port ignored
        assert_eq!(cfg.effective_fixed_local_port(), 41900);
        cfg.custom_local_port = Some(43210);
        assert_eq!(cfg.effective_fixed_local_port(), 43210);
    }

    #[test]
    fn builds_managed_vps_ssh_reverse_tunnel_args_safely() {
        let spec = CustomSshTunnelSpec {
            host: "root@203.0.113.10:2222".to_string(),
            identity: Some("~/.ssh/id_ed25519".to_string()),
            remote_port: 41900,
            use_keychain: true,
        };
        let (args, account) = build_custom_ssh_args(&spec, 41900).unwrap();
        assert_eq!(account, "ssh:root@203.0.113.10:2222");
        assert!(args.contains(&"BatchMode=no".to_string()));
        assert!(args.contains(&"NumberOfPasswordPrompts=1".to_string()));
        assert!(args.contains(&"-p".to_string()));
        assert!(args.contains(&"2222".to_string()));
        assert!(args.contains(&"-R".to_string()));
        assert!(args.contains(&"127.0.0.1:41900:127.0.0.1:41900".to_string()));
        let dash_pos = args.iter().position(|a| a == "--").unwrap();
        assert_eq!(
            args.get(dash_pos + 1).map(String::as_str),
            Some("root@203.0.113.10")
        );

        // Key-only mode uses BatchMode=yes so it never blocks on password prompts.
        let key_spec = CustomSshTunnelSpec {
            host: "root@203.0.113.10".to_string(),
            identity: None,
            remote_port: 42000,
            use_keychain: false,
        };
        let (key_args, key_acct) = build_custom_ssh_args(&key_spec, 41900).unwrap();
        assert_eq!(key_acct, "ssh:root@203.0.113.10:22");
        assert!(key_args.contains(&"BatchMode=yes".to_string()));
        assert!(key_args.contains(&"127.0.0.1:42000:127.0.0.1:41900".to_string()));

        // Leading dash injection rejected both directly and after `ssh://` scheme stripping.
        let bad = CustomSshTunnelSpec {
            host: "-oProxyCommand=bad".to_string(),
            identity: None,
            remote_port: 41900,
            use_keychain: false,
        };
        assert!(build_custom_ssh_args(&bad, 41900).is_err());
        let bad_scheme = CustomSshTunnelSpec {
            host: "ssh://-oProxyCommand=bad".to_string(),
            identity: None,
            remote_port: 41900,
            use_keychain: false,
        };
        assert!(build_custom_ssh_args(&bad_scheme, 41900).is_err());
    }

    #[test]
    fn cf_named_reconnect_backoff_is_bounded() {
        assert_eq!(cf_named_reconnect_delay_secs(0), Some(2));
        assert_eq!(cf_named_reconnect_delay_secs(1), Some(4));
        assert_eq!(cf_named_reconnect_delay_secs(2), Some(8));
        assert_eq!(cf_named_reconnect_delay_secs(3), Some(15));
        assert_eq!(cf_named_reconnect_delay_secs(4), Some(30));
        assert_eq!(cf_named_reconnect_delay_secs(5), None);
    }
}
