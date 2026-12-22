use super::{parse_windows_bypass_list, parse_winhttp_proxy_string};
use crate::models::{AgentPreset, ExternalTerminalKind, SystemProxyInfo};
use crate::pty_shell::match_foreground_agent;
use portable_pty::MasterPty;
use std::collections::{HashMap, VecDeque};
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use windows_sys::Win32::Foundation::{
    CloseHandle, GlobalFree, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE,
};
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpGetIEProxyConfigForCurrentUser, WINHTTP_CURRENT_USER_IE_PROXY_CONFIG,
};
use windows_sys::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
    CRED_TYPE_GENERIC,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, CREATE_NO_WINDOW, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_QUOTA, PROCESS_TERMINATE,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub fn background_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

pub fn default_shell() -> String {
    let path_env = std::env::var("PATH").unwrap_or_default();
    if let Some(pwsh) = resolve_binary_in_path("pwsh", &path_env) {
        return pwsh;
    }
    if let Some(ps) = resolve_binary_in_path("powershell", &path_env) {
        return ps;
    }
    std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string())
}

pub fn detect_available_shells() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let path_env = std::env::var("PATH").unwrap_or_default();

    if let Some(pwsh) = resolve_binary_in_path("pwsh", &path_env) {
        out.push(("PowerShell 7 (pwsh)".to_string(), pwsh));
    }
    if let Some(ps) = resolve_binary_in_path("powershell", &path_env) {
        out.push(("Windows PowerShell".to_string(), ps));
    }
    if let Some(cmd) = resolve_binary_in_path("cmd", &path_env) {
        out.push(("Command Prompt (cmd)".to_string(), cmd));
    }
    if let Some(wsl) = resolve_binary_in_path("wsl", &path_env) {
        let distros = detect_wsl_distros(&wsl);
        if distros.is_empty() {
            out.push(("WSL (default)".to_string(), "wsl:".to_string()));
        } else {
            for distro in distros {
                out.push((format!("WSL · {distro}"), format!("wsl:{distro}")));
            }
        }
    }

    if out.is_empty() {
        out.push(("Command Prompt".to_string(), "cmd.exe".to_string()));
    }
    out
}

fn detect_wsl_distros(wsl_exe: &str) -> Vec<String> {
    let Ok(out) = background_command(wsl_exe).args(["-l", "-q"]).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    // `wsl -l -q` outputs UTF-16LE on Windows
    let text = if out.stdout.len() >= 2 && out.stdout.iter().skip(1).step_by(2).any(|&b| b == 0) {
        let u16s: Vec<u16> = out
            .stdout
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    text.lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}').to_string())
        .filter(|l| !l.is_empty() && !l.starts_with("docker-desktop"))
        .collect()
}

pub fn config_root_dir() -> PathBuf {
    dirs::config_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("breso")
}

pub fn runtime_dir() -> PathBuf {
    dirs::data_local_dir()
        .or_else(dirs::config_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("breso")
        .join("run")
}

pub fn ensure_private_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path)
        .map_err(|e| format!("Failed creating runtime dir {}: {e}", path.display()))
}

pub fn write_private_file(path: &Path, content: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    for attempt in 0..5 {
        match fs::write(path, content) {
            Ok(()) => return Ok(()),
            Err(e) if attempt < 4 => {
                let _ = e;
                std::thread::sleep(Duration::from_millis(15 * (attempt as u64 + 1)));
            }
            Err(e) => return Err(format!("Failed writing {}: {e}", path.display())),
        }
    }
    Ok(())
}

pub fn atomic_rename_with_retry(tmp: &Path, target: &Path) -> Result<(), String> {
    let mut last_err = None;
    for attempt in 0..6 {
        match fs::rename(tmp, target) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt < 5 && target.exists() {
                    // On Windows, `fs::rename` fails when `target` already exists or is briefly locked.
                    // Move `target` aside to a backup rather than deleting it, and restore on failure
                    // so the original file is never permanently lost.
                    let bak = target.with_extension(format!(
                        "breso-bak.{}.{}",
                        std::process::id(),
                        attempt
                    ));
                    if fs::rename(target, &bak).is_ok() {
                        match fs::rename(tmp, target) {
                            Ok(()) => {
                                let _ = fs::remove_file(&bak);
                                return Ok(());
                            }
                            Err(e2) => {
                                last_err = Some(e2);
                                let _ = fs::rename(&bak, target);
                            }
                        }
                    }
                }
                if attempt < 5 {
                    std::thread::sleep(Duration::from_millis(15 * (attempt as u64 + 1)));
                }
            }
        }
    }
    Err(format!(
        "Failed finalizing {}: {}",
        target.display(),
        last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "unknown error".to_string())
    ))
}

pub fn probe_system_proxy() -> SystemProxyInfo {
    let mut cfg: WINHTTP_CURRENT_USER_IE_PROXY_CONFIG = unsafe { std::mem::zeroed() };
    let ok = unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut cfg) };
    if ok == 0 {
        return SystemProxyInfo::default();
    }

    let pac_url = unsafe { read_and_free_pwstr(cfg.lpszAutoConfigUrl) };
    let proxy_raw = unsafe { read_and_free_pwstr(cfg.lpszProxy) };
    let bypass_raw = unsafe { read_and_free_pwstr(cfg.lpszProxyBypass) };

    let (http_url, https_url, socks_url) = proxy_raw
        .as_deref()
        .map(parse_winhttp_proxy_string)
        .unwrap_or((None, None, None));

    let exceptions = bypass_raw
        .as_deref()
        .map(parse_windows_bypass_list)
        .unwrap_or_default();

    SystemProxyInfo {
        http_enabled: http_url.is_some(),
        http_url,
        https_enabled: https_url.is_some(),
        https_url,
        socks_enabled: socks_url.is_some(),
        socks_url,
        pac_enabled: cfg.fAutoDetect != 0 || pac_url.is_some(),
        pac_url,
        exceptions,
    }
}

unsafe fn read_and_free_pwstr(ptr: *mut u16) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let mut len = 0usize;
    while *ptr.add(len) != 0 {
        len += 1;
    }
    let slice = std::slice::from_raw_parts(ptr, len);
    let text = String::from_utf16_lossy(slice).trim().to_string();
    let _ = GlobalFree(ptr as _);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

pub fn detect_installed_terminals() -> Vec<ExternalTerminalKind> {
    let mut list = Vec::new();
    let path_env = std::env::var("PATH").unwrap_or_default();
    if resolve_binary_in_path("wt", &path_env).is_some() {
        list.push(ExternalTerminalKind::WindowsTerminal);
    }
    if resolve_binary_in_path("pwsh", &path_env).is_some()
        || resolve_binary_in_path("powershell", &path_env).is_some()
    {
        list.push(ExternalTerminalKind::PowerShell);
    }
    if resolve_binary_in_path("wsl", &path_env).is_some() {
        list.push(ExternalTerminalKind::Wsl);
    }
    list.push(ExternalTerminalKind::Custom);
    list
}

pub fn resolve_binary_in_path(name: &str, path_env: &str) -> Option<String> {
    let pathext_raw =
        std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD;.PS1".to_string());
    let exts: Vec<String> = pathext_raw
        .split(';')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let name_lower = name.to_ascii_lowercase();
    let has_ext = exts.iter().any(|e| name_lower.ends_with(e));

    if name.contains('\\') || name.contains('/') {
        let p = Path::new(name);
        if p.is_file() {
            return Some(name.to_string());
        }
        if !has_ext {
            for ext in &exts {
                let with_ext = PathBuf::from(format!("{name}{ext}"));
                if with_ext.is_file() {
                    return Some(with_ext.to_string_lossy().to_string());
                }
            }
        }
        return None;
    }

    for dir in std::env::split_paths(path_env) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if has_ext {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate.to_string_lossy().to_string());
            }
        } else {
            // Check exact match first, then PATHEXT order (catches npm .cmd shims like claude.cmd)
            let exact = dir.join(name);
            if exact.is_file() {
                return Some(exact.to_string_lossy().to_string());
            }
            for ext in &exts {
                let candidate = dir.join(format!("{name}{ext}"));
                if candidate.is_file() {
                    return Some(candidate.to_string_lossy().to_string());
                }
            }
        }
    }
    None
}

pub fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut exit_code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut exit_code);
        CloseHandle(handle);
        ok != 0 && exit_code == STILL_ACTIVE as u32
    }
}

pub fn detect_foreground_agent(
    _master: &dyn MasterPty,
    shell_pid: Option<u32>,
    known_agents: &[AgentPreset],
) -> Option<(String, String)> {
    let root_pid = shell_pid?;
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
        return None;
    }

    let mut children: HashMap<u32, Vec<(u32, String)>> = HashMap::new();
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

    unsafe {
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                let nul = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let exe = String::from_utf16_lossy(&entry.szExeFile[..nul]);
                children
                    .entry(entry.th32ParentProcessID)
                    .or_default()
                    .push((entry.th32ProcessID, exe));
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
    }

    // BFS descendants from shell_pid and match leaf/descendant exe names against known agents
    let mut queue = VecDeque::new();
    queue.push_back(root_pid);
    let mut visited = 0usize;
    while let Some(pid) = queue.pop_front() {
        visited += 1;
        if visited > 128 {
            break;
        }
        if let Some(kids) = children.get(&pid) {
            for (kid_pid, exe) in kids {
                if let Some(matched) = match_foreground_agent(exe, known_agents) {
                    return Some(matched);
                }
                queue.push_back(*kid_pid);
            }
        }
    }
    None
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

pub fn open_url_in_browser(url: &str) {
    // Win32 ShellExecuteW opens URLs directly via the OS handler — NEVER via `cmd /C start`,
    // eliminating `&`/`|` command injection and console flashes.
    let encoded = super::encode_url_for_os_open(url);
    if encoded.is_empty() {
        return;
    }
    let op = to_wide_null("open");
    let target = to_wide_null(&encoded);
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn open_path_in_system(path: &str) {
    let op = to_wide_null("open");
    let target = to_wide_null(path);
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn reveal_in_file_manager(path: &str) {
    let arg = format!("/select,{path}");
    let _ = background_command("explorer.exe").arg(arg).spawn();
}

const WIN_CRED_PREFIX: &str = "Breso:SSH:";

pub fn store_secret(account: &str, secret: &str) -> Result<(), String> {
    let mut target_w = to_wide_null(&format!("{WIN_CRED_PREFIX}{account}"));
    let mut user_w = to_wide_null(account);
    let mut blob = secret.as_bytes().to_vec();
    let cred = CREDENTIALW {
        Flags: 0,
        Type: CRED_TYPE_GENERIC,
        TargetName: target_w.as_mut_ptr(),
        Comment: std::ptr::null_mut(),
        LastWritten: unsafe { std::mem::zeroed() },
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        AttributeCount: 0,
        Attributes: std::ptr::null_mut(),
        TargetAlias: std::ptr::null_mut(),
        UserName: user_w.as_mut_ptr(),
    };
    let ok = unsafe { CredWriteW(&cred, 0) };
    blob.fill(0);
    if ok == 0 {
        return Err("Failed storing password in Windows Credential Manager".to_string());
    }
    Ok(())
}

pub fn load_secret(account: &str) -> Result<Option<String>, String> {
    let target_w = to_wide_null(&format!("{WIN_CRED_PREFIX}{account}"));
    let mut cred_ptr: *mut CREDENTIALW = std::ptr::null_mut();
    let ok = unsafe { CredReadW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) };
    if ok == 0 || cred_ptr.is_null() {
        return Ok(None);
    }
    let result = unsafe {
        let cred = &*cred_ptr;
        if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
            Ok(None)
        } else {
            let slice =
                std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize);
            String::from_utf8(slice.to_vec())
                .map(Some)
                .map_err(|e| format!("Invalid UTF-8 in Windows Credential Manager entry: {e}"))
        }
    };
    unsafe { CredFree(cred_ptr.cast()) };
    result
}

pub fn delete_secret(account: &str) -> Result<(), String> {
    let target_w = to_wide_null(&format!("{WIN_CRED_PREFIX}{account}"));
    let _ = unsafe { CredDeleteW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0) };
    Ok(())
}

pub struct ProcessGuardInner {
    job: usize, // Stored as usize so ProcessGuard is Send + Sync
}

impl ProcessGuardInner {
    pub fn attach(child_pid: Option<u32>) -> Self {
        let Some(pid) = child_pid else {
            return Self { job: 0 };
        };
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Self { job: 0 };
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let _ = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            let proc_handle = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if !proc_handle.is_null() {
                let _ = AssignProcessToJobObject(job, proc_handle);
                CloseHandle(proc_handle);
            }
            Self { job: job as usize }
        }
    }

    pub fn terminate(&mut self) {
        if self.job != 0 {
            let handle = self.job as HANDLE;
            self.job = 0;
            unsafe {
                let _ = TerminateJobObject(handle, 1);
                CloseHandle(handle);
            }
        }
    }
}

impl Drop for ProcessGuardInner {
    fn drop(&mut self) {
        self.terminate();
    }
}
