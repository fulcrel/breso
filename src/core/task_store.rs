use crate::config_store::{
    backup_corrupt_file, restrict_dir_permissions, restrict_file_permissions,
};
use crate::models::{PersistedTask, ProxyMode};
use base64::Engine;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Maximum terminal output bytes kept per task snapshot (~32 KiB).
pub const MAX_SNAPSHOT_BYTES: usize = 32 * 1024;

static STORE_LOCK: Mutex<()> = Mutex::new(());

fn breso_dir() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or_else(|| "Unable to locate home directory".to_string())?;
    Ok(home.join(".config").join("breso"))
}

pub fn tasks_file_path() -> Result<PathBuf, String> {
    Ok(breso_dir()?.join("tasks.json"))
}

pub fn snapshot_file_path(task_id: &str) -> Result<PathBuf, String> {
    if !is_safe_id(task_id) {
        return Err(format!("Invalid task id for snapshot: {task_id}"));
    }
    Ok(breso_dir()?
        .join("snapshots")
        .join(format!("{task_id}.log")))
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
    load_tasks_from_path(&path)
}

fn load_tasks_from_path(path: &Path) -> Vec<PersistedTask> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut tasks: Vec<PersistedTask> = match serde_json::from_str(&raw) {
        Ok(parsed) => parsed,
        Err(err) => {
            backup_corrupt_file(path, &err.to_string());
            return Vec::new();
        }
    };
    let mut repaired = false;
    for task in &mut tasks {
        let should_repair = if task.custom_title {
            task.title.contains('\x1b') || is_unambiguous_escape_garbage(&task.title)
        } else {
            looks_like_escape_garbage(&task.title)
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
    tasks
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
    // Match CSI cursor position reports like `[20;1R` or private mode replies like `[<0;...M`
    if let Some(rest) = trimmed.strip_prefix('[') {
        if rest.starts_with('<') || rest.starts_with('>') || rest.starts_with(';') {
            return true;
        }
        // Check pure `<digits>;<digits><final_letter>` CSI reply shape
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
        fs::create_dir_all(parent).map_err(|e| format!("Failed creating Breso dir: {e}"))?;
        restrict_dir_permissions(parent);
    }
    let tmp = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4()));
    let data = serde_json::to_string_pretty(tasks)
        .map_err(|e| format!("Failed serializing tasks: {e}"))?;
    fs::write(&tmp, data).map_err(|e| format!("Failed writing temp tasks file: {e}"))?;
    restrict_file_permissions(&tmp);
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Failed persisting tasks file: {e}")
    })?;
    Ok(())
}

pub fn upsert_task(task: PersistedTask) -> Result<(), String> {
    let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = tasks_file_path()?;
    let mut tasks = load_tasks_from_path(&path);
    if let Some(existing) = tasks.iter_mut().find(|t| t.id == task.id) {
        *existing = task;
    } else {
        tasks.push(task);
    }
    save_tasks_to_path(&path, &tasks)
}

#[allow(dead_code)]
pub fn upsert_tasks_batch(batch: Vec<PersistedTask>) -> Result<(), String> {
    if batch.is_empty() {
        return Ok(());
    }
    let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = tasks_file_path()?;
    let mut tasks = load_tasks_from_path(&path);
    for task in batch {
        if let Some(existing) = tasks.iter_mut().find(|t| t.id == task.id) {
            *existing = task;
        } else {
            tasks.push(task);
        }
    }
    save_tasks_to_path(&path, &tasks)
}

pub fn update_task_title(task_id: &str, title: &str, custom_title: bool) {
    let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(path) = tasks_file_path() else {
        return;
    };
    let mut tasks = load_tasks_from_path(&path);
    if let Some(existing) = tasks.iter_mut().find(|t| t.id == task_id) {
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
    let mut tasks = load_tasks_from_path(&path);
    if let Some(existing) = tasks.iter_mut().find(|t| t.id == task_id) {
        existing.cwd = cwd.to_string();
        let _ = save_tasks_to_path(&path, &tasks);
    }
}

#[allow(dead_code)]
pub fn update_task_meta(task_id: &str, cwd: &str, agent_id: &str, agent_name: &str, title: &str) {
    let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(path) = tasks_file_path() else {
        return;
    };
    let mut tasks = load_tasks_from_path(&path);
    if let Some(existing) = tasks.iter_mut().find(|t| t.id == task_id) {
        existing.cwd = cwd.to_string();
        // Never downgrade a persisted non-shell coding agent task back to "shell"
        if agent_id != "shell" || existing.agent_id == "shell" {
            existing.agent_id = agent_id.to_string();
            existing.agent_name = agent_name.to_string();
        }
        // Never overwrite an explicitly customized title from a background metadata sync
        if !existing.custom_title {
            existing.title = title.to_string();
        }
        let _ = save_tasks_to_path(&path, &tasks);
    }
}

pub fn cascade_delete_proxy_profile(profile_id: &str, fallback: &ProxyMode) {
    let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(path) = tasks_file_path() else {
        return;
    };
    let mut tasks = load_tasks_from_path(&path);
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
    let mut tasks = load_tasks_from_path(&path);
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
    let mut tasks = load_tasks_from_path(&path);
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
    let mut tasks = load_tasks_from_path(&path);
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
    let mut tasks = load_tasks_from_path(&path);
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

/// Saves a clean serialized terminal snapshot (produced from xterm's active buffer).
pub fn save_clean_snapshot(task_id: &str, content: &str) -> Result<(), String> {
    if content.trim().is_empty() {
        return Ok(());
    }
    let path = snapshot_file_path(task_id)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed creating snapshot dir: {e}"))?;
        restrict_dir_permissions(parent);
    }
    let bytes = content.as_bytes();
    let slice = if bytes.len() > MAX_SNAPSHOT_BYTES {
        let mut start = bytes.len() - MAX_SNAPSHOT_BYTES;
        while start < bytes.len() && !content.is_char_boundary(start) {
            start += 1;
        }
        &bytes[start..]
    } else {
        bytes
    };
    let tmp = path.with_extension(format!("log.tmp.{}", uuid::Uuid::new_v4()));
    fs::write(&tmp, slice).map_err(|e| format!("Failed writing temp snapshot: {e}"))?;
    restrict_file_permissions(&tmp);
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Failed persisting task snapshot: {e}")
    })?;
    Ok(())
}

/// Fallback raw PTY tail snapshot writer. Avoids overwriting a fresher clean UI snapshot
/// and strips alternate-screen exit sequences (`ESC[?1049l`) that would blank out replay.
#[allow(dead_code)]
pub fn save_raw_snapshot_fallback(task_id: &str, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Ok(());
    }
    // Prevent deleted-task snapshot resurrection by verifying the task still exists
    {
        let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tasks_path = tasks_file_path()?;
        let tasks = load_tasks_from_path(&tasks_path);
        if !tasks.iter().any(|t| t.id == task_id) {
            return Ok(());
        }
    }
    let path = snapshot_file_path(task_id)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed creating snapshot dir: {e}"))?;
        restrict_dir_permissions(parent);
    }
    let slice = if bytes.len() > MAX_SNAPSHOT_BYTES {
        let tail = &bytes[bytes.len() - MAX_SNAPSHOT_BYTES..];
        // Align to first newline so we don't start mid-UTF8 or mid-escape sequence
        match tail.iter().position(|&b| b == b'\n') {
            Some(pos) if pos + 1 < tail.len() => &tail[pos + 1..],
            _ => tail,
        }
    } else {
        bytes
    };

    // Strip alternate-screen leave sequences so replaying a TUI snapshot doesn't clear itself blank
    let mut cleaned = String::from_utf8_lossy(slice).into_owned();
    for seq in ["\x1b[?1049l", "\x1b[?1047l", "\x1b[?47l"] {
        cleaned = cleaned.replace(seq, "");
    }
    let tmp = path.with_extension(format!("log.tmp.{}", uuid::Uuid::new_v4()));
    fs::write(&tmp, cleaned.as_bytes())
        .map_err(|e| format!("Failed writing temp snapshot: {e}"))?;
    restrict_file_permissions(&tmp);
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Failed persisting task snapshot: {e}")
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

#[allow(dead_code)]
pub fn load_snapshot_b64(task_id: &str) -> Option<String> {
    let path = snapshot_file_path(task_id).ok()?;
    let bytes = fs::read(path).ok()?;
    if bytes.is_empty() {
        return None;
    }
    Some(base64::engine::general_purpose::STANDARD.encode(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ProxyMode;

    #[test]
    fn roundtrips_persisted_tasks_atomically() {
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
            proxy_mode: ProxyMode::Direct,
            created_at: 1000,
            last_active_at: 1200,
        };

        save_tasks_to_path(&file, std::slice::from_ref(&task)).unwrap();
        let loaded = load_tasks_from_path(&file);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "task-1");
        assert_eq!(loaded[0].title, "Fix proxy timeout");
        assert_eq!(loaded[0].proxy_mode, ProxyMode::Direct);

        // Verify corrupted escape-sequence title is automatically repaired on load
        let broken = PersistedTask {
            id: "task-2".into(),
            project_id: "proj-1".into(),
            agent_id: "agy".into(),
            agent_name: "Antigravity (agy)".into(),
            title: "[?2026;0$y[?2027;0$y]11…".into(),
            custom_title: true,
            cwd: "/tmp/demo".into(),
            proxy_mode: ProxyMode::InheritShell,
            created_at: 1001,
            last_active_at: 1201,
        };
        save_tasks_to_path(&file, &[broken]).unwrap();
        let repaired = load_tasks_from_path(&file);
        assert_eq!(repaired[0].title, "Antigravity (agy)");
        assert!(!repaired[0].custom_title);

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
