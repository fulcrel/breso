use crate::models::{AgentPreset, ExternalTerminalKind, SystemProxyInfo};
use portable_pty::MasterPty;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as imp;
#[cfg(windows)]
use windows as imp;

pub const IS_MACOS: bool = cfg!(target_os = "macos");
pub const IS_WINDOWS: bool = cfg!(target_os = "windows");

/// Short platform-appropriate modifier label for UI hints (`⌘` on macOS, `Ctrl+Shift+` on Win/Linux).
pub const fn primary_shortcut_prefix() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl+Shift+"
    }
}

/// Platform-appropriate modifier label for simple single-modifier actions (`⌘` on macOS, `Ctrl+` on Win/Linux).
pub const fn secondary_shortcut_prefix() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl+"
    }
}

/// Platform-appropriate file manager display name ("Finder" on macOS, "Explorer" on Windows).
pub const fn file_manager_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "Finder"
    } else if cfg!(target_os = "windows") {
        "Explorer"
    } else {
        "Files"
    }
}

/// Platform-appropriate GPU backend label for About / Settings copy.
pub const fn gpu_backend_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "GPUI Metal"
    } else if cfg!(target_os = "windows") {
        "GPUI DirectX 11"
    } else {
        "GPUI Vulkan"
    }
}

/// Default interactive shell label when running a bare Shell task.
pub const fn default_shell_short_label() -> &'static str {
    if cfg!(target_os = "windows") {
        "pwsh"
    } else {
        "zsh"
    }
}

/// Human-friendly OS credential vault name shown in SSH auth UI.
pub const fn keychain_display_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS Keychain"
    } else if cfg!(target_os = "windows") {
        "Windows Credential Manager"
    } else {
        "System Keyring"
    }
}

/// Spawn a hidden background command (suppressing Windows `conhost.exe` console flashes).
pub fn background_command(program: &str) -> Command {
    imp::background_command(program)
}

/// Return the default interactive shell executable on this platform.
pub fn default_shell() -> String {
    imp::default_shell()
}

/// Enumerate available shells for the shell selector (including WSL2 distros on Windows).
pub fn detect_available_shells() -> Vec<(String, String)> {
    imp::detect_available_shells()
}

/// Return the user-private configuration directory (`BRESO_CONFIG_DIR` overrides everything).
/// Keeps `~/.config/breso` on macOS for seamless compatibility with existing installations.
pub fn config_root_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("BRESO_CONFIG_DIR") {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    imp::config_root_dir()
}

/// Return a user-private runtime scratch directory for per-session hook/bootstrap scripts.
/// Never places secret tokens inside world-accessible `/tmp`.
pub fn runtime_dir() -> PathBuf {
    imp::runtime_dir()
}

/// Atomically create or restrict a private directory (`0700` on Unix).
pub fn ensure_private_dir(path: &Path) -> Result<(), String> {
    imp::ensure_private_dir(path)
}

/// Write a file with owner-only permissions (`0600` on Unix) without a chmod TOCTOU race.
pub fn write_private_file(path: &Path, content: &[u8]) -> Result<(), String> {
    imp::write_private_file(path, content)
}

/// Atomic rename with short retry backoff for Windows Defender / concurrent reader locks.
pub fn atomic_rename_with_retry(tmp: &Path, target: &Path) -> Result<(), String> {
    imp::atomic_rename_with_retry(tmp, target)
}

/// Probe OS-level system proxy settings (macOS `scutil --proxy`, Windows WinHTTP/WinINet, Linux env).
pub fn probe_system_proxy() -> SystemProxyInfo {
    imp::probe_system_proxy()
}

/// Detect installed external terminal emulators on this platform.
pub fn detect_installed_terminals() -> Vec<ExternalTerminalKind> {
    imp::detect_installed_terminals()
}

/// Resolve an executable name in a PATH string (respecting `;` + `PATHEXT` on Windows, `:` on Unix).
pub fn resolve_binary_in_path(name: &str, path_env: &str) -> Option<String> {
    imp::resolve_binary_in_path(name, path_env)
}

/// Check whether an OS PID is currently alive.
pub fn is_process_alive(pid: u32) -> bool {
    imp::is_process_alive(pid)
}

/// Detect the foreground agent CLI currently running inside a Shell tab.
pub fn detect_foreground_agent(
    master: &dyn MasterPty,
    shell_pid: Option<u32>,
    known_agents: &[AgentPreset],
) -> Option<(String, String)> {
    imp::detect_foreground_agent(master, shell_pid, known_agents)
}

/// Percent-encodes spaces and non-ASCII characters (e.g. CJK wiki/doc URLs) so macOS `/usr/bin/open`,
/// Linux `xdg-open`, and Windows `ShellExecuteW` never reject valid internationalized URLs.
pub fn encode_url_for_os_open(url: &str) -> String {
    let trimmed = url.trim();
    let mut out = String::with_capacity(trimmed.len() + 16);
    for ch in trimmed.chars() {
        if ch.is_ascii() && !ch.is_ascii_control() && ch != ' ' {
            out.push(ch);
        } else {
            let mut buf = [0u8; 4];
            for b in ch.encode_utf8(&mut buf).as_bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

/// Open an `http://` or `https://` URL safely in the user's default browser (never via `cmd /C start`).
pub fn open_url_in_browser(url: &str) {
    imp::open_url_in_browser(url);
}

/// Open a local file or directory with the OS default application (never via `cmd /C start`).
pub fn open_path_in_system(path: &str) {
    imp::open_path_in_system(path);
}

/// Reveal and select a local file in Finder (macOS) / Explorer (Windows) / file manager (Linux).
pub fn reveal_in_file_manager(path: &str) {
    imp::reveal_in_file_manager(path);
}

/// Store a sensitive secret strictly inside the OS native vault (macOS Keychain, Windows
/// Credential Manager, or Linux libsecret) — never in plaintext JSON configuration files.
pub fn store_secret(account: &str, secret: &str) -> Result<(), String> {
    imp::store_secret(account, secret)
}

/// Retrieve a secret previously saved with `store_secret`.
pub fn load_secret(account: &str) -> Result<Option<String>, String> {
    imp::load_secret(account)
}

/// Delete a secret from the OS native vault (succeeds quietly if already absent).
pub fn delete_secret(account: &str) -> Result<(), String> {
    imp::delete_secret(account)
}

/// OS process-tree guard ensuring descendant processes (e.g. `node.exe`, `claude`, MCP servers)
/// are cleanly terminated when a Breso tab closes or restarts.
pub struct ProcessGuard {
    inner: imp::ProcessGuardInner,
}

impl ProcessGuard {
    pub fn attach(child_pid: Option<u32>) -> Self {
        Self {
            inner: imp::ProcessGuardInner::attach(child_pid),
        }
    }

    pub fn terminate(&mut self) {
        self.inner.terminate();
    }
}

/// Strip Windows `\\?\` verbatim prefixes (`\\?\C:\foo` -> `C:\foo`, `\\?\UNC\srv\share` -> `\\srv\share`).
pub fn strip_verbatim_prefix(raw: &str) -> String {
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        return rest.to_string();
    }
    raw.to_string()
}

/// Canonicalize a path cleanly without leaking Windows `\\?\` verbatim prefixes.
pub fn canonicalize_clean(path: &Path) -> std::io::Result<PathBuf> {
    #[cfg(windows)]
    {
        dunce::canonicalize(path)
    }
    #[cfg(not(windows))]
    {
        std::fs::canonicalize(path)
    }
}

/// Normalize a `file://` URI (including Windows `file:///C:/Users/...` and WSL/Unix `file://host/path`)
/// into a clean local filesystem path string.
pub fn normalize_file_uri_path(raw_uri: &str, windows_style: bool) -> Option<String> {
    let trimmed = raw_uri.trim();
    let rest = trimmed
        .strip_prefix("file://")
        .or_else(|| trimmed.strip_prefix("FILE://"))?;
    let path_part = if let Some(after_slash) = rest.strip_prefix('/') {
        format!("/{after_slash}")
    } else {
        let slash_idx = rest.find('/')?;
        rest[slash_idx..].to_string()
    };
    let decoded = percent_encoding::percent_decode_str(&path_part)
        .decode_utf8_lossy()
        .into_owned();
    let cleaned = normalize_decoded_file_path(&decoded, windows_style);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn normalize_decoded_file_path(decoded: &str, windows_style: bool) -> String {
    // Handle Windows drive URI `/C:/Users/name` -> `C:/Users/name` (or `C:\Users\name` on Windows)
    let bytes = decoded.as_bytes();
    if bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes.len() == 3 || bytes[3] == b'/' || bytes[3] == b'\\')
    {
        let drive_path = &decoded[1..];
        let trimmed = if drive_path.len() > 3 {
            drive_path.trim_end_matches(['/', '\\'])
        } else {
            drive_path
        };
        return if windows_style {
            trimmed.replace('/', "\\")
        } else {
            trimmed.to_string()
        };
    }

    if decoded.len() > 1 {
        decoded.trim_end_matches('/').to_string()
    } else {
        decoded.to_string()
    }
}

/// Cross-platform exact directory path comparison (handles `\\?\`, `/` vs `\`, and case-insensitivity on Windows).
pub fn normalize_path_key(raw: &str, case_insensitive: bool) -> String {
    let stripped = strip_verbatim_prefix(raw.trim());
    let unified = stripped.replace('\\', "/");
    let trimmed = if (unified.len() > 3 && unified.as_bytes().get(1) == Some(&b':'))
        || (unified.len() > 1 && unified != "/")
    {
        unified.trim_end_matches('/').to_string()
    } else {
        unified
    };
    if case_insensitive {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed
    }
}

/// Convert a Windows path like `C:\Users\alice\repo` to a WSL path `/mnt/c/Users/alice/repo`.
pub fn windows_path_to_wsl(path: &str) -> String {
    let clean = strip_verbatim_prefix(path.trim()).replace('\\', "/");
    let bytes = clean.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = clean[2..].trim_start_matches('/');
        if rest.is_empty() {
            format!("/mnt/{drive}")
        } else {
            format!("/mnt/{drive}/{rest}")
        }
    } else {
        clean
    }
}

/// Parse Windows WinHTTP/WinINet `lpszProxy` string into `(http_url, https_url, socks_url)`.
/// Supports both single proxy (`127.0.0.1:7897` / `http://127.0.0.1:7897`) and per-protocol
/// semicolon maps (`http=127.0.0.1:7897;https=127.0.0.1:7897;socks=127.0.0.1:1080`).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse_winhttp_proxy_string(raw: &str) -> (Option<String>, Option<String>, Option<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (None, None, None);
    }

    let mut http_url = None;
    let mut https_url = None;
    let mut socks_url = None;

    if trimmed.contains('=') {
        for part in trimmed.split([';', ' ']) {
            let entry = part.trim();
            if entry.is_empty() {
                continue;
            }
            if let Some((proto, addr)) = entry.split_once('=') {
                let addr = addr.trim();
                if addr.is_empty() {
                    continue;
                }
                match proto.trim().to_ascii_lowercase().as_str() {
                    "http" => http_url = Some(ensure_scheme(addr, "http")),
                    "https" => https_url = Some(ensure_scheme(addr, "http")),
                    "socks" | "socks5" => socks_url = Some(ensure_scheme(addr, "socks5")),
                    _ => {}
                }
            }
        }
    } else if let Some(rest) = trimmed
        .strip_prefix("socks5://")
        .or_else(|| trimmed.strip_prefix("socks://"))
    {
        socks_url = Some(format!("socks5://{rest}"));
    } else {
        let url = ensure_scheme(trimmed, "http");
        http_url = Some(url.clone());
        https_url = Some(url);
    }

    (http_url, https_url, socks_url)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn ensure_scheme(addr: &str, default_scheme: &str) -> String {
    if addr.contains("://") {
        addr.to_string()
    } else {
        format!("{default_scheme}://{addr}")
    }
}

/// Parse Windows `lpszProxyBypass` (`*.corp.local;10.*;<local>`) into normalized bypass rules.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse_windows_bypass_list(raw: &str) -> Vec<String> {
    raw.split([';', ','])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Return the last 2 path components cleanly across both `/` and `\` separators.
pub fn short_path_tail(path: &str) -> String {
    let clean = strip_verbatim_prefix(path.trim());
    let parts: Vec<&str> = clean.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    if parts.len() >= 2 {
        format!("{}/{}", parts[parts.len() - 2], parts[parts.len() - 1])
    } else if let Some(last) = parts.last() {
        (*last).to_string()
    } else {
        clean
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_windows_and_unix_file_uris_cleanly() {
        assert_eq!(
            normalize_file_uri_path("file:///C:/Users/Alice/my%20repo/", true).as_deref(),
            Some(r"C:\Users\Alice\my repo")
        );
        assert_eq!(
            normalize_file_uri_path("file:///C:/", true).as_deref(),
            Some(r"C:\")
        );
        assert_eq!(
            normalize_file_uri_path("file://macbook.local/Users/alice/Code/breso/", false)
                .as_deref(),
            Some("/Users/alice/Code/breso")
        );
        assert_eq!(
            strip_verbatim_prefix(r"\\?\C:\Users\Alice\breso"),
            r"C:\Users\Alice\breso"
        );
        assert_eq!(
            strip_verbatim_prefix(r"\\?\UNC\server\share\repo"),
            r"\\server\share\repo"
        );
    }

    #[test]
    fn parses_winhttp_single_and_per_protocol_proxy_strings() {
        let (h, hs, s) = parse_winhttp_proxy_string("127.0.0.1:7897");
        assert_eq!(h.as_deref(), Some("http://127.0.0.1:7897"));
        assert_eq!(hs.as_deref(), Some("http://127.0.0.1:7897"));
        assert_eq!(s, None);

        let (h2, hs2, s2) = parse_winhttp_proxy_string(
            "http=127.0.0.1:7897;https=127.0.0.1:7897;socks=127.0.0.1:1080",
        );
        assert_eq!(h2.as_deref(), Some("http://127.0.0.1:7897"));
        assert_eq!(hs2.as_deref(), Some("http://127.0.0.1:7897"));
        assert_eq!(s2.as_deref(), Some("socks5://127.0.0.1:1080"));

        assert_eq!(
            parse_windows_bypass_list("*.corp.local;10.*;<local>"),
            vec!["*.corp.local", "10.*", "<local>"]
        );
    }

    #[test]
    fn converts_windows_paths_to_wsl_and_short_tails() {
        assert_eq!(
            windows_path_to_wsl(r"C:\Users\Alice\Code\breso"),
            "/mnt/c/Users/Alice/Code/breso"
        );
        assert_eq!(windows_path_to_wsl(r"\\?\D:\work\repo"), "/mnt/d/work/repo");
        assert_eq!(short_path_tail(r"C:\Users\Alice\Code\breso"), "Code/breso");
        assert_eq!(short_path_tail("/Users/alice/Code/breso"), "Code/breso");
    }

    #[test]
    fn encodes_spaces_and_cjk_urls_for_os_open() {
        assert_eq!(
            encode_url_for_os_open("https://example.com/docs/设计 方案?q=中文#节"),
            "https://example.com/docs/%E8%AE%BE%E8%AE%A1%20%E6%96%B9%E6%A1%88?q=%E4%B8%AD%E6%96%87#%E8%8A%82"
        );
        assert_eq!(
            encode_url_for_os_open("https://github.com/fulcrel/breso?a=1&b=2#readme"),
            "https://github.com/fulcrel/breso?a=1&b=2#readme"
        );
    }
}
