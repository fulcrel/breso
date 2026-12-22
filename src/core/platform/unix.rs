#[cfg(target_os = "macos")]
use crate::env_probe::parse_scutil_proxy;
use crate::models::{AgentPreset, ExternalTerminalKind, SystemProxyInfo};
use crate::pty_shell::match_foreground_agent;
use portable_pty::MasterPty;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn background_command(program: &str) -> Command {
    Command::new(program)
}

pub fn default_shell() -> String {
    std::env::var("SHELL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            for candidate in ["/bin/zsh", "/bin/bash", "/bin/sh"] {
                if Path::new(candidate).exists() {
                    return candidate.to_string();
                }
            }
            "/bin/sh".to_string()
        })
}

pub fn detect_available_shells() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (label, path) in [
        ("zsh", "/bin/zsh"),
        ("bash", "/bin/bash"),
        ("fish", "/opt/homebrew/bin/fish"),
        ("fish", "/usr/local/bin/fish"),
        ("fish", "/usr/bin/fish"),
    ] {
        if Path::new(path).exists() && !out.iter().any(|(_, p): &(String, String)| p == path) {
            out.push((label.to_string(), path.to_string()));
        }
    }
    if out.is_empty() {
        out.push(("sh".to_string(), "/bin/sh".to_string()));
    }
    out
}

pub fn config_root_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
            .join("breso")
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            if !xdg.trim().is_empty() {
                return PathBuf::from(xdg).join("breso");
            }
        }
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
            .join("breso")
    }
}

pub fn runtime_dir() -> PathBuf {
    #[cfg(not(target_os = "macos"))]
    if let Ok(xdg_rt) = std::env::var("XDG_RUNTIME_DIR") {
        if !xdg_rt.trim().is_empty() {
            return PathBuf::from(xdg_rt).join("breso");
        }
    }
    config_root_dir().join("run")
}

pub fn ensure_private_dir(path: &Path) -> Result<(), String> {
    if !path.exists() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .map_err(|e| format!("Failed creating private dir {}: {e}", path.display()))?;
    }
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    Ok(())
}

pub fn write_private_file(path: &Path, content: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    let _ = fs::remove_file(path);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("Failed creating private file {}: {e}", path.display()))?;
    file.write_all(content)
        .map_err(|e| format!("Failed writing private file {}: {e}", path.display()))?;
    Ok(())
}

pub fn atomic_rename_with_retry(tmp: &Path, target: &Path) -> Result<(), String> {
    fs::rename(tmp, target).map_err(|e| format!("Failed finalizing {}: {e}", target.display()))
}

pub fn probe_system_proxy() -> SystemProxyInfo {
    #[cfg(target_os = "macos")]
    {
        let output = Command::new("/usr/sbin/scutil").arg("--proxy").output();
        let Ok(out) = output else {
            return SystemProxyInfo::default();
        };
        if !out.status.success() {
            return SystemProxyInfo::default();
        }
        let text = String::from_utf8_lossy(&out.stdout);
        parse_scutil_proxy(&text)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let http_url = std::env::var("HTTP_PROXY")
            .or_else(|_| std::env::var("http_proxy"))
            .ok()
            .filter(|v| !v.trim().is_empty());
        let https_url = std::env::var("HTTPS_PROXY")
            .or_else(|_| std::env::var("https_proxy"))
            .ok()
            .filter(|v| !v.trim().is_empty());
        let socks_url = std::env::var("ALL_PROXY")
            .or_else(|_| std::env::var("all_proxy"))
            .ok()
            .filter(|v| !v.trim().is_empty());
        let exceptions = std::env::var("NO_PROXY")
            .or_else(|_| std::env::var("no_proxy"))
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        SystemProxyInfo {
            http_enabled: http_url.is_some(),
            http_url,
            https_enabled: https_url.is_some(),
            https_url,
            socks_enabled: socks_url.is_some(),
            socks_url,
            pac_enabled: false,
            pac_url: None,
            exceptions,
        }
    }
}

pub fn detect_installed_terminals() -> Vec<ExternalTerminalKind> {
    let mut list = Vec::new();
    #[cfg(target_os = "macos")]
    {
        let home = dirs::home_dir().unwrap_or_default();
        if Path::new("/Applications/iTerm.app").exists()
            || home.join("Applications/iTerm.app").exists()
        {
            list.push(ExternalTerminalKind::Iterm2);
        }
        if Path::new("/Applications/Ghostty.app").exists()
            || home.join("Applications/Ghostty.app").exists()
        {
            list.push(ExternalTerminalKind::Ghostty);
        }
        if Path::new("/System/Applications/Utilities/Terminal.app").exists()
            || Path::new("/Applications/Utilities/Terminal.app").exists()
        {
            list.push(ExternalTerminalKind::TerminalApp);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let path_env = std::env::var("PATH").unwrap_or_default();
        if resolve_binary_in_path("ghostty", &path_env).is_some() {
            list.push(ExternalTerminalKind::Ghostty);
        }
    }
    list.push(ExternalTerminalKind::Custom);
    list
}

pub fn resolve_binary_in_path(name: &str, path_env: &str) -> Option<String> {
    if name.contains('/') {
        let p = Path::new(name);
        if is_executable_file(p) {
            return Some(name.to_string());
        }
        return None;
    }
    for dir in std::env::split_paths(path_env) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate.to_string_lossy().to_string());
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    if let Ok(meta) = fs::metadata(path) {
        meta.is_file() && (meta.permissions().mode() & 0o111 != 0)
    } else {
        false
    }
}

pub fn is_process_alive(pid: u32) -> bool {
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    unsafe {
        if libc::kill(pid as libc::pid_t, 0) == 0 {
            true
        } else {
            std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        }
    }
}

pub fn detect_foreground_agent(
    master: &dyn MasterPty,
    shell_pid: Option<u32>,
    known_agents: &[AgentPreset],
) -> Option<(String, String)> {
    // True OS tcgetpgrp(master_fd) via portable-pty's process_group_leader()
    let fg_pgrp = master.process_group_leader()?;
    if fg_pgrp <= 0 {
        return None;
    }
    // Fast path: when foreground process group IS the shell itself, skip spawning `/bin/ps`
    if let Some(spid) = shell_pid {
        if fg_pgrp as u32 == spid {
            return None;
        }
    }

    let out = Command::new("/bin/ps")
        .args(["-o", "comm=,args=", "-p", &fg_pgrp.to_string()])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout);
    match_foreground_agent(&line, known_agents)
}

pub fn open_url_in_browser(url: &str) {
    let encoded = super::encode_url_for_os_open(url);
    if encoded.is_empty() {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("/usr/bin/open").arg(&encoded).spawn();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = Command::new("xdg-open").arg(&encoded).spawn();
    }
}

pub fn open_path_in_system(path: &str) {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("/usr/bin/open").arg(trimmed).spawn();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = Command::new("xdg-open").arg(trimmed).spawn();
    }
}

pub fn reveal_in_file_manager(path: &str) {
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("/usr/bin/open").args(["-R", path]).spawn();
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Some(parent) = Path::new(path).parent() {
            open_path_in_system(&parent.to_string_lossy());
        }
    }
}

const KEYCHAIN_SERVICE: &str = "dev.breso.desktop.ssh";

pub fn store_secret(account: &str, secret: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use base64::Engine as _;
        use std::process::Stdio;
        let encoded = format!(
            "b64:{}",
            base64::engine::general_purpose::STANDARD.encode(secret.as_bytes())
        );
        let safe_account = account.replace(['"', '\\', '\n', '\r'], "_");
        // Pipe command via stdin (`security -i`) so the secret NEVER appears in `ps` / argv.
        let mut child = Command::new("/usr/bin/security")
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed invoking macOS Keychain security tool: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let line = format!(
                "add-generic-password -U -s {KEYCHAIN_SERVICE} -a \"{safe_account}\" -l \"Breso Credential\" -w \"{encoded}\"\n"
            );
            stdin
                .write_all(line.as_bytes())
                .map_err(|e| format!("Failed writing to macOS Keychain: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("Failed waiting for macOS Keychain: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!("Failed storing password in macOS Keychain: {err}"));
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        use std::process::Stdio;
        let mut child = Command::new("secret-tool")
            .args([
                "store",
                "--label",
                "Breso SSH",
                "service",
                KEYCHAIN_SERVICE,
                "account",
                account,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                format!("System keyring (`secret-tool`) unavailable ({e}); install libsecret-tools or use SSH keys")
            })?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(secret.as_bytes())
                .map_err(|e| format!("Failed writing secret to keyring: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("Failed waiting for secret-tool: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!("Failed storing password in system keyring: {err}"));
        }
        Ok(())
    }
}

pub fn load_secret(account: &str) -> Result<Option<String>, String> {
    #[cfg(target_os = "macos")]
    {
        use base64::Engine as _;
        let out = Command::new("/usr/bin/security")
            .args([
                "find-generic-password",
                "-s",
                KEYCHAIN_SERVICE,
                "-a",
                account,
                "-w",
            ])
            .output()
            .map_err(|e| format!("Failed reading macOS Keychain: {e}"))?;
        if !out.status.success() {
            return Ok(None);
        }
        let raw = String::from_utf8_lossy(&out.stdout)
            .trim_end_matches(['\r', '\n'])
            .to_string();
        if let Some(b64) = raw.strip_prefix("b64:") {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|e| format!("Corrupted keychain secret encoding: {e}"))?;
            let decoded = String::from_utf8(bytes)
                .map_err(|e| format!("Invalid UTF-8 in keychain secret: {e}"))?;
            Ok(Some(decoded))
        } else {
            Ok(Some(raw))
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let out = Command::new("secret-tool")
            .args(["lookup", "service", KEYCHAIN_SERVICE, "account", account])
            .output()
            .map_err(|e| format!("Failed reading system keyring: {e}"))?;
        if !out.status.success() {
            return Ok(None);
        }
        let raw = String::from_utf8_lossy(&out.stdout)
            .trim_end_matches(['\r', '\n'])
            .to_string();
        Ok(if raw.is_empty() { None } else { Some(raw) })
    }
}

pub fn delete_secret(account: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("/usr/bin/security")
            .args([
                "delete-generic-password",
                "-s",
                KEYCHAIN_SERVICE,
                "-a",
                account,
            ])
            .output();
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = Command::new("secret-tool")
            .args(["clear", "service", KEYCHAIN_SERVICE, "account", account])
            .output();
        Ok(())
    }
}

pub struct ProcessGuardInner {
    pid: Option<u32>,
}

impl ProcessGuardInner {
    pub fn attach(child_pid: Option<u32>) -> Self {
        Self { pid: child_pid }
    }

    pub fn terminate(&mut self) {
        if let Some(pid) = self.pid.take() {
            if pid > 0 && pid <= i32::MAX as u32 {
                unsafe {
                    let _ = libc::kill(-(pid as i32), libc::SIGHUP);
                    let _ = libc::kill(-(pid as i32), libc::SIGTERM);
                }
            }
        }
    }
}

impl Drop for ProcessGuardInner {
    fn drop(&mut self) {
        self.terminate();
    }
}
