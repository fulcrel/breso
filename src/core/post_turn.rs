use crate::credential_guard;
use crate::models::{AgentHookKind, AttentionKind, SessionStatus};
use crate::platform;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

pub const SUBAGENT_TIMEOUT_SECS: u64 = 180;
pub const MAX_SUBAGENTS_PER_TASK: usize = 8;
const MAX_PROMPT_BYTES: usize = 4_000;
const MAX_OUTPUT_CHARS: usize = 2_400;

static STORE_LOCK: Mutex<()> = Mutex::new(());
static LOAD_FAILED: AtomicBool = AtomicBool::new(false);

/// One pre-configured post-turn subagent attached to a main task session.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PostTurnSubagentConfig {
    pub id: String,
    pub name: String,
    pub agent_id: String,
    #[serde(default)]
    pub model: String,
    pub prompt: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SubagentRunStatus {
    Running,
    Done,
    Failed,
    TimedOut,
}

impl SubagentRunStatus {
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Running)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::TimedOut => "timed out",
        }
    }
}

/// Execution record for one subagent within a fan-out batch.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SubagentRunEntry {
    pub config_id: String,
    pub name: String,
    pub agent_id: String,
    #[serde(default)]
    pub model: String,
    pub session_id: String,
    pub status: SubagentRunStatus,
    pub started_at_ms: u64,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub prompted: bool,
    #[serde(default)]
    pub started_after_prompt: bool,
}

/// One fan-out -> gather -> return-once cycle triggered after a main agent turn (or manually).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SubagentBatch {
    pub batch_id: String,
    pub user_input_seq: u64,
    pub manual: bool,
    pub started_at_ms: u64,
    #[serde(default)]
    pub brief_path: String,
    #[serde(default)]
    pub feedback_path: String,
    #[serde(default)]
    pub entries: Vec<SubagentRunEntry>,
    #[serde(default)]
    pub feedback_delivered: bool,
    #[serde(default)]
    pub feedback_notice: Option<String>,
}

impl SubagentBatch {
    pub fn all_settled(&self) -> bool {
        !self.entries.is_empty() && self.entries.iter().all(|e| e.status.is_terminal())
    }

    pub fn is_running(&self) -> bool {
        self.entries.iter().any(|e| !e.status.is_terminal())
    }
}

/// Persistent post-turn subagent configuration + latest batch for one main task.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskSubagentSet {
    pub main_task_id: String,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub subagents: Vec<PostTurnSubagentConfig>,
    /// Reusable live session id per `PostTurnSubagentConfig.id`.
    #[serde(default)]
    pub bound_sessions: std::collections::HashMap<String, String>,
    /// Hard anti-loop guard: the `user_input_seq` already auto-checked.
    #[serde(default)]
    pub last_auto_checked_input_seq: Option<u64>,
    #[serde(default)]
    pub last_batch: Option<SubagentBatch>,
}

impl TaskSubagentSet {
    pub fn enabled_subagents(&self) -> Vec<PostTurnSubagentConfig> {
        self.subagents
            .iter()
            .filter(|s| s.enabled)
            .cloned()
            .collect()
    }

    pub fn active_batch_running(&self) -> bool {
        self.last_batch
            .as_ref()
            .is_some_and(SubagentBatch::is_running)
    }
}

/// True for CLIs that emit deterministic turn-end events via hooks or OSC 7501.
pub fn supports_deterministic_turn_end(hook_kind: &AgentHookKind) -> bool {
    matches!(
        hook_kind,
        AgentHookKind::ClaudeSettings | AgentHookKind::CodexNotify | AgentHookKind::OscOnly
    )
}

/// Hard anti-loop trigger gate for automatic post-turn fan-out.
pub fn should_auto_trigger_batch(
    set: &TaskSubagentSet,
    main_supports_deterministic: bool,
    main_status: &SessionStatus,
    attention_kind: Option<AttentionKind>,
    user_input_seq: u64,
    had_user_turn: bool,
) -> bool {
    if !main_supports_deterministic || set.paused || !had_user_turn {
        return false;
    }
    if set.enabled_subagents().is_empty() || set.active_batch_running() {
        return false;
    }
    if *main_status != SessionStatus::Attention {
        return false;
    }
    if attention_kind != Some(AttentionKind::TurnFinished) {
        return false;
    }
    // Hard cap: max 1 automatic fan-out per user turn so feedback->main->turn-end never loops.
    set.last_auto_checked_input_seq != Some(user_input_seq)
}

pub fn sanitize_bounded_text(raw: &str, max_chars: usize) -> String {
    let mut kept = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim_end();
        if credential_guard::contains_secret_value(trimmed) {
            kept.push("[redacted line]");
        } else {
            kept.push(trimmed);
        }
    }
    let joined = kept.join("\n").trim().to_string();
    if joined.chars().count() <= max_chars {
        joined
    } else {
        let tail_start = joined
            .char_indices()
            .rev()
            .nth(max_chars.saturating_sub(1))
            .map(|(i, _)| i)
            .unwrap_or(0);
        format!("…{}", &joined[tail_start..])
    }
}

pub fn default_readonly_prompt() -> &'static str {
    "Check the main agent's latest result for missing requirements, flawed assumptions, risks, and edge cases. Do NOT edit files in place; respond concisely with concrete findings."
}

pub fn build_subagent_brief(
    main_title: &str,
    main_cwd: &str,
    main_output: &str,
    git_status_short: &str,
) -> String {
    let clean_title = sanitize_bounded_text(main_title, 240);
    let clean_cwd = sanitize_bounded_text(main_cwd, 400);
    let clean_output = sanitize_bounded_text(main_output, MAX_OUTPUT_CHARS);
    let clean_git = sanitize_bounded_text(git_status_short, 800);
    let mut doc = format!(
        "# Main Agent Turn Context\n\n- Task: {}\n- Working dir: `{}`\n",
        if clean_title.is_empty() {
            "(untitled)"
        } else {
            &clean_title
        },
        clean_cwd
    );
    if !clean_git.is_empty() {
        doc.push_str("\n## Git Status (optional context)\n\n```\n");
        doc.push_str(&clean_git);
        doc.push_str("\n```\n");
    }
    doc.push_str("\n## Main Agent Recent Output (credential-filtered)\n\n```\n");
    if clean_output.is_empty() {
        doc.push_str("(no recent terminal output captured)");
    } else {
        doc.push_str(&clean_output);
    }
    doc.push_str("\n```\n");
    doc
}

pub fn build_subagent_prompt(cfg: &PostTurnSubagentConfig, brief_path: &str) -> String {
    let task_instr = {
        let trimmed = cfg.prompt.trim();
        let base = if trimmed.is_empty() {
            default_readonly_prompt()
        } else {
            trimmed
        };
        let mut s = base.split_whitespace().collect::<Vec<_>>().join(" ");
        if s.len() > MAX_PROMPT_BYTES {
            let mut end = MAX_PROMPT_BYTES;
            while end > 0 && !s.is_char_boundary(end) {
                end -= 1;
            }
            s.truncate(end);
        }
        s
    };
    let clean_name = sanitize_bounded_text(cfg.name.trim(), 120)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "You are Breso post-turn subagent '{clean_name}'. Read the context brief at '{brief_path}' (and inspect any referenced files if needed). Task: {task_instr}. IMPORTANT: Do NOT modify repository files; stay read-only and end with a concise summary of findings (or 'NO ISSUES')."
    )
}

pub fn build_feedback_markdown(batch: &SubagentBatch) -> String {
    let mut md = format!(
        "# Post-Turn Subagent Feedback (batch `{}`)\n\n",
        batch.batch_id
    );
    for entry in &batch.entries {
        let clean_name = sanitize_bounded_text(entry.name.trim(), 120);
        md.push_str(&format!(
            "## {} ({} · {})\n\n",
            clean_name,
            entry.agent_id,
            entry.status.label()
        ));
        let summary = sanitize_bounded_text(&entry.summary, 1_400);
        if summary.is_empty() {
            md.push_str("_(no output captured)_\n\n");
        } else {
            md.push_str("```\n");
            md.push_str(&summary);
            md.push_str("\n```\n\n");
        }
    }
    md
}

pub fn build_main_feedback_prompt(batch: &SubagentBatch) -> String {
    let statuses: Vec<String> = batch
        .entries
        .iter()
        .map(|e| {
            let clean_name = sanitize_bounded_text(e.name.trim(), 120);
            format!("{clean_name}={}", e.status.label())
        })
        .collect();
    format!(
        "Post-turn subagents finished ({}). Read the aggregated feedback at '{}' and address any valid issues or questions before your final response.",
        statuses.join(", "),
        batch.feedback_path
    )
}

pub fn subagent_dir_for_task(main_task_id: &str) -> PathBuf {
    let safe_id: String = main_task_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    platform::config_root_dir()
        .join("subagents")
        .join(if safe_id.is_empty() { "task" } else { &safe_id })
}

pub fn write_brief_file(
    main_task_id: &str,
    filename: &str,
    content: &str,
) -> Result<String, String> {
    let dir = subagent_dir_for_task(main_task_id);
    platform::ensure_private_dir(&dir)?;
    let path = dir.join(filename);
    platform::write_private_file(&path, content.as_bytes())?;
    Ok(path.to_string_lossy().into_owned())
}

fn sets_file_path() -> Result<PathBuf, String> {
    Ok(platform::config_root_dir().join("subagents.json"))
}

pub fn load_sets() -> Vec<TaskSubagentSet> {
    let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(path) = sets_file_path() else {
        return Vec::new();
    };
    match load_sets_from(&path) {
        Ok(sets) => {
            LOAD_FAILED.store(false, Ordering::Release);
            sets
        }
        Err(err) => {
            LOAD_FAILED.store(true, Ordering::Release);
            eprintln!("[Breso] Failed loading {}: {err}", path.display());
            Vec::new()
        }
    }
}

pub fn save_sets(sets: &[TaskSubagentSet]) {
    let _guard = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if LOAD_FAILED.load(Ordering::Acquire) {
        eprintln!(
            "[Breso] Refusing to overwrite subagents.json because the previous load failed due to an I/O error"
        );
        return;
    }
    if let Ok(path) = sets_file_path() {
        if let Err(err) = save_sets_to(&path, sets) {
            eprintln!("[Breso] Failed saving {}: {err}", path.display());
        }
    }
}

fn load_sets_from(path: &Path) -> Result<Vec<TaskSubagentSet>, String> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(format!("read error: {err}")),
    };
    match serde_json::from_str::<Vec<TaskSubagentSet>>(&raw) {
        Ok(sets) => Ok(sets),
        Err(err) => {
            if !crate::config_store::backup_corrupt_file(path, &err.to_string()) {
                return Err(format!(
                    "Refusing to overwrite corrupt {} because backup failed",
                    path.display()
                ));
            }
            Ok(Vec::new())
        }
    }
}

fn save_sets_to(path: &Path, sets: &[TaskSubagentSet]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        platform::ensure_private_dir(parent)?;
    }
    let raw = serde_json::to_string_pretty(sets).map_err(|e| e.to_string())?;
    let tmp = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4()));
    platform::write_private_file(&tmp, raw.as_bytes())?;
    platform::atomic_rename_with_retry(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    Ok(())
}

/// Normalize loaded batches after an app restart so stale `Running` entries settle cleanly.
pub fn normalize_loaded_sets(sets: &mut [TaskSubagentSet]) {
    for set in sets {
        if let Some(batch) = set.last_batch.as_mut() {
            for entry in &mut batch.entries {
                if entry.status == SubagentRunStatus::Running {
                    entry.status = SubagentRunStatus::Failed;
                    if entry.summary.is_empty() {
                        entry.summary = "Interrupted by app restart".to_string();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_set() -> TaskSubagentSet {
        TaskSubagentSet {
            main_task_id: "main-1".to_string(),
            paused: false,
            subagents: vec![PostTurnSubagentConfig {
                id: "sa-1".to_string(),
                name: "Plan Check".to_string(),
                agent_id: "codex".to_string(),
                model: String::new(),
                prompt: "Verify assumptions".to_string(),
                enabled: true,
            }],
            bound_sessions: Default::default(),
            last_auto_checked_input_seq: None,
            last_batch: None,
        }
    }

    #[test]
    fn anti_loop_gate_triggers_once_per_user_turn_and_skips_non_finished_states() {
        let mut set = sample_set();
        assert!(should_auto_trigger_batch(
            &set,
            true,
            &SessionStatus::Attention,
            Some(AttentionKind::TurnFinished),
            1,
            true
        ));
        // Heuristic CLI main agent never auto-triggers.
        assert!(!should_auto_trigger_batch(
            &set,
            false,
            &SessionStatus::Attention,
            Some(AttentionKind::TurnFinished),
            1,
            true
        ));
        // Approval / Heuristic attention never auto-triggers.
        assert!(!should_auto_trigger_batch(
            &set,
            true,
            &SessionStatus::Attention,
            Some(AttentionKind::Approval),
            1,
            true
        ));
        assert!(!should_auto_trigger_batch(
            &set,
            true,
            &SessionStatus::Attention,
            Some(AttentionKind::Heuristic),
            1,
            true
        ));
        // Already checked this user turn -> hard stop (no infinite loop).
        set.last_auto_checked_input_seq = Some(1);
        assert!(!should_auto_trigger_batch(
            &set,
            true,
            &SessionStatus::Attention,
            Some(AttentionKind::TurnFinished),
            1,
            true
        ));
        // Next user turn increments seq -> eligible again.
        assert!(should_auto_trigger_batch(
            &set,
            true,
            &SessionStatus::Attention,
            Some(AttentionKind::TurnFinished),
            2,
            true
        ));
        // Paused suppresses auto-trigger.
        set.paused = true;
        assert!(!should_auto_trigger_batch(
            &set,
            true,
            &SessionStatus::Attention,
            Some(AttentionKind::TurnFinished),
            2,
            true
        ));
    }

    #[test]
    fn brief_and_feedback_redact_secrets_and_build_single_return_prompt() {
        let brief = build_subagent_brief(
            "Design auth ghp_1234567890abcdefABCDEF1234567890",
            "/tmp/repo/sk-ant-api03-AbCdEf1234567890",
            "line ok\nAPI_KEY=sk-ant-api03-AbCdEf1234567890\nfinal summary",
            "M src/lib.rs",
        );
        assert!(brief.contains("line ok"));
        assert!(brief.contains("[redacted line]"));
        assert!(!brief.contains("sk-ant-api03"));
        assert!(!brief.contains("ghp_1234567890"));

        let batch = SubagentBatch {
            batch_id: "b1".to_string(),
            user_input_seq: 3,
            manual: false,
            started_at_ms: 100,
            brief_path: "/tmp/brief.md".to_string(),
            feedback_path: "/tmp/feedback.md".to_string(),
            entries: vec![
                SubagentRunEntry {
                    config_id: "sa-1".to_string(),
                    name: "Plan Check".to_string(),
                    agent_id: "codex".to_string(),
                    model: String::new(),
                    session_id: "s1".to_string(),
                    status: SubagentRunStatus::Done,
                    started_at_ms: 100,
                    summary: "Looks solid".to_string(),
                    prompted: true,
                    started_after_prompt: true,
                },
                SubagentRunEntry {
                    config_id: "sa-2".to_string(),
                    name: "Edge Cases".to_string(),
                    agent_id: "pi".to_string(),
                    model: String::new(),
                    session_id: "s2".to_string(),
                    status: SubagentRunStatus::TimedOut,
                    started_at_ms: 100,
                    summary: "Timed out after 180s".to_string(),
                    prompted: true,
                    started_after_prompt: false,
                },
            ],
            feedback_delivered: false,
            feedback_notice: None,
        };
        let md = build_feedback_markdown(&batch);
        assert!(md.contains("Plan Check (codex · done)"));
        assert!(md.contains("Edge Cases (pi · timed out)"));
        let ret = build_main_feedback_prompt(&batch);
        assert!(ret.contains("Plan Check=done"));
        assert!(ret.contains("Edge Cases=timed out"));
        assert!(ret.contains("/tmp/feedback.md"));
    }

    #[test]
    fn roundtrips_subagent_sets_and_marks_running_entries_failed_on_reload() {
        let dir = std::env::temp_dir().join(format!("breso-postturn-{}", uuid::Uuid::new_v4()));
        let path = dir.join("subagents.json");
        let mut set = sample_set();
        set.last_batch = Some(SubagentBatch {
            batch_id: "b1".to_string(),
            user_input_seq: 1,
            manual: true,
            started_at_ms: 10,
            brief_path: "/tmp/b.md".to_string(),
            feedback_path: String::new(),
            entries: vec![SubagentRunEntry {
                config_id: "sa-1".to_string(),
                name: "Plan Check".to_string(),
                agent_id: "codex".to_string(),
                model: String::new(),
                session_id: "s1".to_string(),
                status: SubagentRunStatus::Running,
                started_at_ms: 10,
                summary: String::new(),
                prompted: false,
                started_after_prompt: false,
            }],
            feedback_delivered: false,
            feedback_notice: None,
        });
        save_sets_to(&path, &[set]).unwrap();
        let mut loaded = load_sets_from(&path).unwrap();
        assert_eq!(loaded.len(), 1);
        normalize_loaded_sets(&mut loaded);
        assert_eq!(
            loaded[0].last_batch.as_ref().unwrap().entries[0].status,
            SubagentRunStatus::Failed
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
