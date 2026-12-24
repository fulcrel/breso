use crate::credential_guard;
use crate::models::{AgentHookKind, AttentionKind, SessionStatus};
use crate::platform;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

pub const MAX_SUBAGENTS_PER_TASK: usize = 8;
pub const MAX_FEEDBACK_ENTRY_CHARS: usize = 32_000;
pub const MAX_SUMMARY_PREVIEW_CHARS: usize = 4_000;
const MAX_PROMPT_BYTES: usize = 4_000;
const MAX_OUTPUT_CHARS: usize = 4_000;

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
    #[serde(default)]
    pub headless: bool,
    #[serde(default)]
    pub output_path: String,
    #[serde(default)]
    pub log_path: String,
    #[serde(default)]
    pub exit_path: String,
}

/// Native non-interactive execution spec for a subagent CLI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadlessExecSpec {
    pub program: String,
    pub args: Vec<String>,
    pub stdin_prompt: Option<String>,
    pub result_file: Option<PathBuf>,
}

/// Builds a native non-interactive read-only command for CLIs with first-class print/exec modes.
/// Returns `None` for harnesses without a verified headless mode (those fall back to a terminal session).
pub fn build_headless_spec(
    agent_id: &str,
    binary_path: &str,
    model: &str,
    cwd: &str,
    subagent_dir: &Path,
    prompt: &str,
    result_path: &Path,
) -> Option<HeadlessExecSpec> {
    let trimmed_model = model.trim();
    let dir_str = subagent_dir.to_string_lossy().into_owned();
    match agent_id {
        "codex" => {
            let mut args = vec![
                "exec".to_string(),
                "--skip-git-repo-check".to_string(),
                "--ephemeral".to_string(),
                "-s".to_string(),
                "read-only".to_string(),
                "-C".to_string(),
                cwd.to_string(),
                "-o".to_string(),
                result_path.to_string_lossy().into_owned(),
            ];
            if !trimmed_model.is_empty() {
                args.push("-m".to_string());
                args.push(trimmed_model.to_string());
            }
            args.push("-".to_string());
            Some(HeadlessExecSpec {
                program: binary_path.to_string(),
                args,
                stdin_prompt: Some(prompt.to_string()),
                result_file: Some(result_path.to_path_buf()),
            })
        }
        "claude" => {
            let mut args = vec![
                "-p".to_string(),
                "--permission-mode".to_string(),
                "plan".to_string(),
                "--no-session-persistence".to_string(),
                "--output-format".to_string(),
                "text".to_string(),
                "--add-dir".to_string(),
                dir_str,
            ];
            if !trimmed_model.is_empty() {
                args.push("--model".to_string());
                args.push(trimmed_model.to_string());
            }
            Some(HeadlessExecSpec {
                program: binary_path.to_string(),
                args,
                stdin_prompt: Some(prompt.to_string()),
                result_file: None,
            })
        }
        "agy" => {
            let mut args = vec![
                "--print-timeout".to_string(),
                "0".to_string(),
                "--mode".to_string(),
                "plan".to_string(),
                "--output-format".to_string(),
                "text".to_string(),
                "--add-dir".to_string(),
                dir_str,
            ];
            if !trimmed_model.is_empty() {
                args.push("--model".to_string());
                args.push(trimmed_model.to_string());
            }
            // Attach prompt directly to `-p=...` so agy never misparses a following flag or leading dash.
            args.push(format!("-p={prompt}"));
            Some(HeadlessExecSpec {
                program: binary_path.to_string(),
                args,
                stdin_prompt: None,
                result_file: None,
            })
        }
        _ => None,
    }
}

/// Extracts the final clean answer from a completed headless subagent run, preferring
/// the dedicated `-o` result file (Codex), then stdout (Claude/agy), then stderr on failure.
pub fn read_headless_output(
    result_file: Option<&Path>,
    stdout: &[u8],
    stderr: &[u8],
    exit_ok: bool,
) -> String {
    if let Some(rf) = result_file {
        if let Ok(text) = fs::read_to_string(rf) {
            let clean = sanitize_bounded_text(&text, MAX_FEEDBACK_ENTRY_CHARS);
            if !clean.is_empty() {
                return clean;
            }
        }
    }
    let out = sanitize_bounded_text(&String::from_utf8_lossy(stdout), MAX_FEEDBACK_ENTRY_CHARS);
    if !out.is_empty() {
        return out;
    }
    let err = sanitize_bounded_text(&String::from_utf8_lossy(stderr), MAX_FEEDBACK_ENTRY_CHARS);
    if !err.is_empty() {
        if exit_ok {
            return err;
        }
        return format!("(stderr)\n{err}");
    }
    String::new()
}

pub fn posix_shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Builds a portable POSIX `sh` command that runs a native headless subagent directly inside
/// a visible Breso terminal PTY while deterministically saving the clean final result to
/// `result_file` and the exact exit code to `exit_file`.
pub fn build_unix_terminal_command(
    spec: &HeadlessExecSpec,
    cwd: &str,
    prompt_file: &Path,
    result_file: &Path,
    exit_file: &Path,
) -> String {
    let q_cwd = posix_shell_quote(cwd);
    let q_bin = posix_shell_quote(&spec.program);
    let q_prompt = posix_shell_quote(&prompt_file.to_string_lossy());
    let q_result = posix_shell_quote(&result_file.to_string_lossy());
    let q_exit = posix_shell_quote(&exit_file.to_string_lossy());
    let rc_file = exit_file.with_extension("rc");
    let q_rc = posix_shell_quote(&rc_file.to_string_lossy());

    let mut path_prefix = String::new();
    if let Some(parent) = Path::new(&spec.program)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
    {
        let q_parent = posix_shell_quote(&parent.to_string_lossy());
        path_prefix = format!(
            "case \":$PATH:\" in *\":{raw}:\"*) ;; *) export PATH={q_parent}:\"$PATH\" ;; esac; ",
            raw = parent.to_string_lossy().replace('"', "\\\""),
        );
    }

    let mut rendered_args = Vec::with_capacity(spec.args.len());
    for arg in &spec.args {
        if arg.starts_with("-p=") {
            // Read agy prompt straight from the 0600 file inside double quotes (no glob/word-split/re-eval).
            rendered_args.push(format!("\"-p=$(cat {q_prompt})\""));
        } else {
            rendered_args.push(posix_shell_quote(arg));
        }
    }
    let arg_str = rendered_args.join(" ");
    let stdin_redir = if spec.stdin_prompt.is_some() {
        format!(" < {q_prompt}")
    } else {
        String::new()
    };

    let banner = format!(
        "printf '\\033[2m[Breso Subagent] %s\\033[0m\\n\\n' {}; ",
        posix_shell_quote(&format!(
            "{} {}",
            spec.program,
            spec.args.first().map(String::as_str).unwrap_or("")
        ))
    );

    if spec.result_file.is_some() {
        // Native `-o <result.md>` CLI (Codex): live progress goes straight to the terminal,
        // clean final Markdown answer goes directly to `result_file`.
        format!(
            "{path_prefix}rm -f {q_rc} {q_exit} {q_result}; cd {q_cwd} || {{ printf '1\\n' > {q_exit}; exit 1; }}; {banner}{q_bin} {arg_str}{stdin_redir}; _breso_rc=$?; printf '%s\\n' \"$_breso_rc\" > {q_exit}; printf '\\n\\033[2m[Breso Subagent finished (exit %s) — %s]\\033[0m\\n' \"$_breso_rc\" {q_result}"
        )
    } else {
        // Stdout CLI (Claude / agy): stream live to terminal AND capture cleanly into `result_file`.
        format!(
            "{path_prefix}rm -f {q_rc} {q_exit} {q_result}; cd {q_cwd} || {{ printf '1\\n' > {q_exit}; exit 1; }}; {banner}( {q_bin} {arg_str}{stdin_redir}; printf '%s\\n' \"$?\" > {q_rc} ) 2>&1 | tee {q_result}; if [ -f {q_rc} ]; then _breso_rc=\"$(cat {q_rc})\"; else _breso_rc=1; fi; rm -f {q_rc}; printf '%s\\n' \"$_breso_rc\" > {q_exit}; printf '\\n\\033[2m[Breso Subagent finished (exit %s) — %s]\\033[0m\\n' \"$_breso_rc\" {q_result}"
        )
    }
}

pub fn format_elapsed_short(elapsed_ms: u64) -> String {
    let total_secs = elapsed_ms / 1000;
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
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
    for (idx, entry) in batch.entries.iter().enumerate() {
        if idx > 0 {
            md.push_str("---\n\n");
        }
        let clean_name = sanitize_bounded_text(entry.name.trim(), 120);
        md.push_str(&format!(
            "## {} ({} · {})\n\n",
            clean_name,
            entry.agent_id,
            entry.status.label()
        ));
        let full_from_file = (!entry.output_path.is_empty())
            .then(|| fs::read_to_string(&entry.output_path).ok())
            .flatten()
            .map(|s| sanitize_bounded_text(&s, MAX_FEEDBACK_ENTRY_CHARS))
            .filter(|s| !s.is_empty());
        let body = full_from_file
            .unwrap_or_else(|| sanitize_bounded_text(&entry.summary, MAX_FEEDBACK_ENTRY_CHARS));
        if body.is_empty() {
            md.push_str("_(no output captured)_\n\n");
        } else if entry.headless {
            // Headless CLIs emit clean Markdown directly; embed un-fenced so nested code blocks render properly.
            md.push_str(&body);
            md.push_str("\n\n");
        } else {
            md.push_str("~~~~\n");
            md.push_str(&body);
            md.push_str("\n~~~~\n\n");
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

/// Normalize loaded sets after an app restart:
/// - Reset `last_auto_checked_input_seq` because `LiveTerminalSession::user_input_seq` starts at 0
///   on every launch; keeping a persisted seq silently swallows the first turn(s) after restart.
/// - Settle any stale `Running` entries cleanly.
pub fn normalize_loaded_sets(sets: &mut [TaskSubagentSet]) {
    for set in sets {
        set.last_auto_checked_input_seq = None;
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
                    headless: true,
                    output_path: String::new(),
                    log_path: String::new(),
                    exit_path: String::new(),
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
                    headless: false,
                    output_path: String::new(),
                    log_path: String::new(),
                    exit_path: String::new(),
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
    fn headless_spec_builds_exact_readonly_commands_and_preserves_full_output() {
        let dir = std::env::temp_dir().join(format!("breso-headless-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let res = dir.join("codex-out.md");

        let codex = build_headless_spec(
            "codex",
            "/usr/local/bin/codex",
            "gpt-5",
            "/repo",
            &dir,
            "check brief",
            &res,
        )
        .unwrap();
        assert_eq!(codex.stdin_prompt.as_deref(), Some("check brief"));
        assert!(codex.args.contains(&"read-only".to_string()));
        assert!(codex.args.contains(&"--ephemeral".to_string()));
        assert!(codex.args.contains(&"-o".to_string()));
        assert_eq!(codex.args.last().map(String::as_str), Some("-"));

        let claude = build_headless_spec(
            "claude",
            "/usr/local/bin/claude",
            "",
            "/repo",
            &dir,
            "check brief",
            &res,
        )
        .unwrap();
        assert!(claude.args.contains(&"-p".to_string()));
        assert!(claude.args.contains(&"plan".to_string()));
        assert!(claude
            .args
            .contains(&"--no-session-persistence".to_string()));
        assert!(claude.args.contains(&"--add-dir".to_string()));

        let agy = build_headless_spec(
            "agy",
            "/usr/local/bin/agy",
            "gemini",
            "/repo",
            &dir,
            "check brief",
            &res,
        )
        .unwrap();
        assert!(agy.stdin_prompt.is_none());
        assert!(agy.args.contains(&"0".to_string()));
        assert!(agy.args.iter().any(|a| a == "-p=check brief"));

        assert!(build_headless_spec("custom", "custom", "", "/repo", &dir, "hi", &res).is_none());

        // Feedback reads full output_path instead of truncating to 1,400 chars.
        let long_body = format!("HEAD-MARKER\n{}\nTAIL-MARKER", "x".repeat(3_500));
        fs::write(&res, &long_body).unwrap();
        let extracted = read_headless_output(Some(&res), b"ignored stdout", b"", true);
        assert!(extracted.contains("HEAD-MARKER"));
        assert!(extracted.contains("TAIL-MARKER"));
        assert!(extracted.len() > 3_500);

        let batch = SubagentBatch {
            batch_id: "b2".to_string(),
            user_input_seq: 1,
            manual: false,
            started_at_ms: 0,
            brief_path: String::new(),
            feedback_path: String::new(),
            entries: vec![SubagentRunEntry {
                config_id: "sa-1".to_string(),
                name: "Deep Review".to_string(),
                agent_id: "codex".to_string(),
                model: String::new(),
                session_id: String::new(),
                status: SubagentRunStatus::Done,
                started_at_ms: 0,
                summary: "short preview".to_string(),
                prompted: true,
                started_after_prompt: true,
                headless: true,
                output_path: res.to_string_lossy().into_owned(),
                log_path: String::new(),
                exit_path: String::new(),
            }],
            feedback_delivered: false,
            feedback_notice: None,
        };
        let md = build_feedback_markdown(&batch);
        assert!(md.contains("HEAD-MARKER"));
        assert!(md.contains("TAIL-MARKER"));
        assert!(!md.contains("~~~~"));
        assert_eq!(format_elapsed_short(5_000), "5s");
        assert_eq!(format_elapsed_short(148_000), "2m 28s");
        assert_eq!(format_elapsed_short(3_665_000), "1h 01m");
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn unix_terminal_command_streams_live_and_records_exact_exit_code_and_result() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("breso-term-cmd-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let prompt_file = dir.join("prompt.txt");
        let result_file = dir.join("result.md");
        let exit_file = dir.join("run.exit");
        let script = dir.join("fake_cli.sh");
        fs::write(&prompt_file, "check 'quotes' & $HOME\nline2").unwrap();
        fs::write(&script, "#!/bin/sh\necho 'LIVE-OUT'\ncat\nexit 0\n").unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        let spec = HeadlessExecSpec {
            program: script.to_string_lossy().into_owned(),
            args: vec![],
            stdin_prompt: Some("ignored".to_string()),
            result_file: None,
        };
        let cmd = build_unix_terminal_command(
            &spec,
            &dir.to_string_lossy(),
            &prompt_file,
            &result_file,
            &exit_file,
        );
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", &cmd])
            .output()
            .unwrap();
        assert!(out.status.success());
        let term_stdout = String::from_utf8_lossy(&out.stdout);
        assert!(term_stdout.contains("LIVE-OUT"));
        assert!(term_stdout.contains("Breso Subagent finished (exit 0)"));
        assert_eq!(fs::read_to_string(&exit_file).unwrap().trim(), "0");
        let saved = fs::read_to_string(&result_file).unwrap();
        assert!(saved.contains("LIVE-OUT"));
        assert!(saved.contains("check 'quotes' & $HOME"));

        // Non-zero exit code through `tee` must still record the real exit code.
        let fail_script = dir.join("fail_cli.sh");
        fs::write(&fail_script, "#!/bin/sh\necho 'ERR-OUT' >&2\nexit 7\n").unwrap();
        let mut p2 = fs::metadata(&fail_script).unwrap().permissions();
        p2.set_mode(0o755);
        fs::set_permissions(&fail_script, p2).unwrap();
        let fail_spec = HeadlessExecSpec {
            program: fail_script.to_string_lossy().into_owned(),
            args: vec![],
            stdin_prompt: None,
            result_file: None,
        };
        let fail_cmd = build_unix_terminal_command(
            &fail_spec,
            &dir.to_string_lossy(),
            &prompt_file,
            &result_file,
            &exit_file,
        );
        let _ = std::process::Command::new("/bin/sh")
            .args(["-c", &fail_cmd])
            .output()
            .unwrap();
        assert_eq!(fs::read_to_string(&exit_file).unwrap().trim(), "7");
        assert!(fs::read_to_string(&result_file)
            .unwrap()
            .contains("ERR-OUT"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn roundtrips_subagent_sets_and_marks_running_entries_failed_on_reload() {
        let dir = std::env::temp_dir().join(format!("breso-postturn-{}", uuid::Uuid::new_v4()));
        let path = dir.join("subagents.json");
        let mut set = sample_set();
        set.last_auto_checked_input_seq = Some(5);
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
                headless: false,
                output_path: String::new(),
                log_path: String::new(),
                exit_path: String::new(),
            }],
            feedback_delivered: false,
            feedback_notice: None,
        });
        save_sets_to(&path, &[set]).unwrap();
        let mut loaded = load_sets_from(&path).unwrap();
        assert_eq!(loaded.len(), 1);
        normalize_loaded_sets(&mut loaded);
        // In-memory `user_input_seq` resets to 0 on launch, so persisted seq must clear too.
        assert_eq!(loaded[0].last_auto_checked_input_seq, None);
        assert_eq!(
            loaded[0].last_batch.as_ref().unwrap().entries[0].status,
            SubagentRunStatus::Failed
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
