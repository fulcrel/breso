use crate::config_store::backup_corrupt_file;
use crate::credential_guard;
use crate::models::{PersistedTask, ProxyMode};
use crate::platform;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Maximum terminal output bytes kept per task snapshot (~32 KiB).
pub const MAX_SNAPSHOT_BYTES: usize = 32 * 1024;
pub const CURRENT_TASKS_SCHEMA_VERSION: u32 = 2;

static STORE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Serialize, Deserialize)]
struct VersionedTasksFile {
    schema_version: u32,
    tasks: Vec<PersistedTask>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum TasksFileCompat {
    Versioned(VersionedTasksFile),
    LegacyArray(Vec<PersistedTask>),
}

fn breso_dir() -> PathBuf {
    platform::config_root_dir()
}

pub fn tasks_file_path() -> Result<PathBuf, String> {
    Ok(breso_dir().join("tasks.json"))
}

pub fn snapshot_file_path(task_id: &str) -> Result<PathBuf, String> {
    if !is_safe_id(task_id) {
        return Err(format!("Invalid task id for snapshot: {task_id}"));
    }
    Ok(breso_dir().join("snapshots").join(format!("{task_id}.log")))
}

fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn load_tasks() -> Vec<PersistedTask> {
    let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(path) = tasks_file_path() else {
        return Vec::new();
    };
    load_tasks_from_path(&path).unwrap_or_default()
}

fn load_tasks_from_path(path: &Path) -> Result<Vec<PersistedTask>, String> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => {
            eprintln!("[Breso] Failed reading {}: {err}", path.display());
            return Err(format!("Failed reading {}: {err}", path.display()));
        }
    };
    let mut tasks: Vec<PersistedTask> = match serde_json::from_str::<TasksFileCompat>(&raw) {
        Ok(TasksFileCompat::Versioned(v)) => v.tasks,
        Ok(TasksFileCompat::LegacyArray(arr)) => arr,
        Err(err) => {
            if !backup_corrupt_file(path, &err.to_string()) {
                return Err(format!(
                    "Refusing to overwrite corrupt {} because backup failed",
                    path.display()
                ));
            }
            return Ok(Vec::new());
        }
    };
    let mut repaired = false;
    for task in &mut tasks {
        let should_repair = if task.custom_title {
            task.title.contains('\x1b') || is_unambiguous_escape_garbage(&task.title)
        } else {
            looks_like_escape_garbage(&task.title)
                || credential_guard::is_sensitive_auto_title(&task.title)
        };
        if should_repair {
            task.title = task.agent_name.clone();
            task.custom_title = false;
            repaired = true;
        }
    }
    if repaired {
        let _ = save_tasks_to_path(path, &tasks);
    }
    Ok(tasks)
}

fn is_unambiguous_escape_garbage(s: &str) -> bool {
    let trimmed = s.trim();
    trimmed.contains('\x1b')
        || trimmed.contains("[?")
        || trimmed.contains("$y")
        || trimmed.contains("]11;rgb:")
        || trimmed.contains("]10;rgb:")
        || trimmed.contains("[200~")
        || trimmed.contains("[201~")
}

/// Detects corrupted titles caused by terminal escape sequence replies (e.g. DECRPM / OSC 11 / CPR)
/// without false-positiving on normal titles like `[123] Fix auth` or `[2026] Q4 plan`.
pub fn looks_like_escape_garbage(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return true;
    }
    if is_unambiguous_escape_garbage(trimmed)
        || trimmed.contains("]11;")
        || trimmed.contains("]10;")
    {
        return true;
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        if rest.starts_with('<') || rest.starts_with('>') || rest.starts_with(';') {
            return true;
        }
        let mut chars = rest.chars().peekable();
        let mut saw_digit1 = false;
        while chars.peek().map(|c| c.is_ascii_digit()).unwrap_or(false) {
            saw_digit1 = true;
            chars.next();
        }
        if saw_digit1 && chars.next() == Some(';') {
            let mut saw_digit2 = false;
            while chars.peek().map(|c| c.is_ascii_digit()).unwrap_or(false) {
                saw_digit2 = true;
                chars.next();
            }
            if saw_digit2
                && chars
                    .next()
                    .map(|c| matches!(c, 'R' | 'm' | 'M' | 'c' | 'n' | 'y' | '~'))
                    .unwrap_or(false)
            {
                return true;
            }
        }
    }
    if let Some(rest) = trimmed.strip_prefix(']') {
        if rest
            .chars()
            .next()
            .map(|c| c.is_ascii_digit())
            .unwrap_or(false)
            && rest.contains(';')
        {
            return true;
        }
    }
    false
}

fn save_tasks_to_path(path: &Path, tasks: &[PersistedTask]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        platform::ensure_private_dir(parent)?;
    }
    let tmp = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4()));
    let wrapped = VersionedTasksFile {
        schema_version: CURRENT_TASKS_SCHEMA_VERSION,
        tasks: tasks.to_vec(),
    };
    let data = serde_json::to_string_pretty(&wrapped)
        .map_err(|e| format!("Failed serializing tasks: {e}"))?;
    platform::write_private_file(&tmp, data.as_bytes())?;
    platform::atomic_rename_with_retry(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    Ok(())
}

pub fn upsert_task(mut task: PersistedTask) -> Result<(), String> {
    if !task.custom_title && credential_guard::is_sensitive_auto_title(&task.title) {
        task.title = task.agent_name.clone();
    }
    let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = tasks_file_path()?;
    let mut tasks = load_tasks_from_path(&path)?;
    if let Some(existing) = tasks.iter_mut().find(|t| t.id == task.id) {
        *existing = task;
    } else {
        tasks.push(task);
    }
    save_tasks_to_path(&path, &tasks)
}

pub fn update_task_title(task_id: &str, title: &str, custom_title: bool) {
    if !custom_title && credential_guard::is_sensitive_auto_title(title) {
        return;
    }
    let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(path) = tasks_file_path() else {
        return;
    };
    let Ok(mut tasks) = load_tasks_from_path(&path) else {
        return;
    };
    if let Some(existing) = tasks.iter_mut().find(|t| t.id == task_id) {
        // Never allow an async auto-title write to clobber an explicit user rename.
        if !custom_title && existing.custom_title {
            return;
        }
        existing.title = title.to_string();
        existing.custom_title = custom_title;
        let _ = save_tasks_to_path(&path, &tasks);
    }
}

pub fn update_task_cwd(task_id: &str, cwd: &str) {
    let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(path) = tasks_file_path() else {
        return;
    };
    let Ok(mut tasks) = load_tasks_from_path(&path) else {
        return;
    };
    if let Some(existing) = tasks.iter_mut().find(|t| t.id == task_id) {
        existing.cwd = cwd.to_string();
        let _ = save_tasks_to_path(&path, &tasks);
    }
}

pub fn cascade_delete_proxy_profile(profile_id: &str, fallback: &ProxyMode) {
    let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(path) = tasks_file_path() else {
        return;
    };
    let Ok(mut tasks) = load_tasks_from_path(&path) else {
        return;
    };
    let mut changed = false;
    for task in &mut tasks {
        if matches!(&task.proxy_mode, ProxyMode::Custom { profile_id: pid } if pid == profile_id) {
            task.proxy_mode = fallback.clone();
            changed = true;
        }
    }
    if changed {
        let _ = save_tasks_to_path(&path, &tasks);
    }
}

pub fn reorder_tasks(ordered_ids: &[String]) -> Result<(), String> {
    let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = tasks_file_path()?;
    let mut tasks = load_tasks_from_path(&path)?;
    reorder_vec_by_ids(&mut tasks, ordered_ids);
    save_tasks_to_path(&path, &tasks)
}

pub fn move_task_project(
    task_id: &str,
    target_project_id: &str,
    ordered_ids: Option<&[String]>,
) -> Result<Option<PersistedTask>, String> {
    let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = tasks_file_path()?;
    let mut tasks = load_tasks_from_path(&path)?;
    let mut found = None;
    for task in &mut tasks {
        if task.id == task_id {
            task.project_id = target_project_id.to_string();
            found = Some(task.clone());
            break;
        }
    }
    if let Some(ids) = ordered_ids {
        reorder_vec_by_ids(&mut tasks, ids);
    }
    save_tasks_to_path(&path, &tasks)?;
    Ok(found)
}

fn reorder_vec_by_ids(tasks: &mut Vec<PersistedTask>, ordered_ids: &[String]) {
    let mut reordered = Vec::with_capacity(tasks.len());
    for id in ordered_ids {
        if let Some(pos) = tasks.iter().position(|t| &t.id == id) {
            reordered.push(tasks.remove(pos));
        }
    }
    reordered.append(tasks);
    *tasks = reordered;
}

pub fn remove_snapshot(task_id: &str) {
    if let Ok(snap) = snapshot_file_path(task_id) {
        let _ = fs::remove_file(snap);
    }
}

pub fn remove_task(task_id: &str) -> Result<(), String> {
    let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = tasks_file_path()?;
    let mut tasks = load_tasks_from_path(&path)?;
    tasks.retain(|t| t.id != task_id);
    save_tasks_to_path(&path, &tasks)?;
    if let Ok(snap) = snapshot_file_path(task_id) {
        let _ = fs::remove_file(snap);
    }
    Ok(())
}

pub fn remove_tasks_for_project(project_id: &str) -> Result<(), String> {
    let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = tasks_file_path()?;
    let mut tasks = load_tasks_from_path(&path)?;
    let removed_ids: Vec<String> = tasks
        .iter()
        .filter(|t| t.project_id == project_id)
        .map(|t| t.id.clone())
        .collect();
    tasks.retain(|t| t.project_id != project_id);
    save_tasks_to_path(&path, &tasks)?;
    for id in removed_ids {
        if let Ok(snap) = snapshot_file_path(&id) {
            let _ = fs::remove_file(snap);
        }
    }
    Ok(())
}

/// Truncates a terminal ANSI snapshot to `MAX_SNAPSHOT_BYTES` cleanly on a line boundary
/// so replay never begins mid-UTF-8 or mid-`\x1b[...m` escape sequence.
pub fn truncate_snapshot_line_safe(content: &str) -> &[u8] {
    let bytes = content.as_bytes();
    if bytes.len() <= MAX_SNAPSHOT_BYTES {
        return bytes;
    }
    let tail = &bytes[bytes.len() - MAX_SNAPSHOT_BYTES..];
    if let Some(nl) = tail.iter().position(|&b| b == b'\n') {
        if nl + 1 < tail.len() {
            return &tail[nl + 1..];
        }
    }
    let mut start = bytes.len() - MAX_SNAPSHOT_BYTES;
    while start < bytes.len() && !content.is_char_boundary(start) {
        start += 1;
    }
    &bytes[start..]
}

/// Saves a serialized colored ANSI terminal snapshot from `alacritty_terminal`'s grid.
pub fn save_clean_snapshot(task_id: &str, content: &str) -> Result<(), String> {
    if content.trim().is_empty() {
        return Ok(());
    }
    let path = snapshot_file_path(task_id)?;
    if let Some(parent) = path.parent() {
        platform::ensure_private_dir(parent)?;
    }
    let slice = truncate_snapshot_line_safe(content);
    let tmp = path.with_extension(format!("log.tmp.{}", uuid::Uuid::new_v4()));
    platform::write_private_file(&tmp, slice)?;
    platform::atomic_rename_with_retry(&tmp, &path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    Ok(())
}

pub fn load_snapshot_text(task_id: &str) -> Option<String> {
    let path = snapshot_file_path(task_id).ok()?;
    let bytes = fs::read(path).ok()?;
    if bytes.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ProxyMode;

    #[test]
    fn roundtrips_versioned_and_legacy_tasks_atomically() {
        let dir =
            std::env::temp_dir().join(format!("breso-taskstore-test-{}", uuid::Uuid::new_v4()));
        let file = dir.join("tasks.json");

        let task = PersistedTask {
            id: "task-1".into(),
            project_id: "proj-1".into(),
            agent_id: "agy".into(),
            agent_name: "Antigravity (agy)".into(),
            title: "Fix proxy timeout".into(),
            custom_title: true,
            cwd: "/tmp/demo".into(),
            target: crate::models::WorkspaceTarget::Local,
            worktree_path: None,
            worktree_branch: None,
            pinned_cwd: None,
            proxy_mode: ProxyMode::Direct,
            created_at: 1000,
            last_active_at: 1200,
        };

        save_tasks_to_path(&file, std::slice::from_ref(&task)).unwrap();
        let raw_written = fs::read_to_string(&file).unwrap();
        assert!(raw_written.contains("\"schema_version\": 2"));

        let loaded = load_tasks_from_path(&file).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "task-1");
        assert_eq!(loaded[0].title, "Fix proxy timeout");
        assert_eq!(loaded[0].proxy_mode, ProxyMode::Direct);

        // Legacy bare-array format still loads seamlessly
        let legacy_json = serde_json::to_string_pretty(&[task]).unwrap();
        fs::write(&file, legacy_json).unwrap();
        let loaded_legacy = load_tasks_from_path(&file).unwrap();
        assert_eq!(loaded_legacy.len(), 1);
        assert_eq!(loaded_legacy[0].id, "task-1");

        // Verify corrupted escape-sequence title is automatically repaired on load
        let broken = PersistedTask {
            id: "task-2".into(),
            project_id: "proj-1".into(),
            agent_id: "agy".into(),
            agent_name: "Antigravity (agy)".into(),
            title: "[?2026;0$y[?2027;0$y]11…".into(),
            custom_title: true,
            cwd: "/tmp/demo".into(),
            target: crate::models::WorkspaceTarget::Local,
            worktree_path: None,
            worktree_branch: None,
            pinned_cwd: None,
            proxy_mode: ProxyMode::InheritShell,
            created_at: 1001,
            last_active_at: 1201,
        };
        save_tasks_to_path(&file, &[broken]).unwrap();
        let repaired = load_tasks_from_path(&file).unwrap();
        assert_eq!(repaired[0].title, "Antigravity (agy)");
        assert!(!repaired[0].custom_title);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn truncates_ansi_snapshots_cleanly_at_line_boundary() {
        let mut big = String::new();
        for i in 0..1200 {
            big.push_str(&format!(
                "\x1b[38;2;100;200;255mline-{i:04}-payload-abcdef\r\n"
            ));
        }
        let truncated = std::str::from_utf8(truncate_snapshot_line_safe(&big)).unwrap();
        assert!(truncated.len() <= MAX_SNAPSHOT_BYTES);
        assert!(truncated.starts_with("\x1b[38;2;100;200;255mline-"));
    }

    #[test]
    fn repairs_leaked_secret_auto_titles_on_load() {
        let dir = std::env::temp_dir().join(format!(
            "breso-taskstore-secret-test-{}",
            uuid::Uuid::new_v4()
        ));
        let file = dir.join("tasks.json");
        let leaked = PersistedTask {
            id: "task-secret".into(),
            project_id: "proj-1".into(),
            agent_id: "cline".into(),
            agent_name: "Cline CLI".into(),
            title: "sk-ant-api03-AbCdEf1234567890".into(),
            custom_title: false,
            cwd: "/tmp/demo".into(),
            target: crate::models::WorkspaceTarget::Local,
            worktree_path: None,
            worktree_branch: None,
            pinned_cwd: None,
            proxy_mode: ProxyMode::Direct,
            created_at: 1000,
            last_active_at: 1200,
        };
        save_tasks_to_path(&file, &[leaked]).unwrap();
        let repaired = load_tasks_from_path(&file).unwrap();
        assert_eq!(repaired[0].title, "Cline CLI");
        assert!(!repaired[0].custom_title);
        let raw = fs::read_to_string(&file).unwrap();
        assert!(!raw.contains("sk-ant-api03"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn detects_escape_garbage_titles() {
        assert!(looks_like_escape_garbage("[?2026;0$y[?2027;0$y]11…"));
        assert!(looks_like_escape_garbage("]11;rgb:2828/2c2c/3434"));
        assert!(looks_like_escape_garbage("[20;1R"));
        assert!(!looks_like_escape_garbage("Fix OAuth login timeout"));
        assert!(!looks_like_escape_garbage("排查代理超时问题"));
        assert!(!looks_like_escape_garbage("[123] Fix auth"));
        assert!(!looks_like_escape_garbage("[2026] Q4 plan"));
    }
}
