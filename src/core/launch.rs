//! Pure launch helpers: deferred prompt injection (never via `initial_command`, which bypasses
//! agent startup and hook wiring) for programmatic task creation (IPC `/new`, Broadcast, Arena).

use crate::models::{AttentionKind, SessionDigest, SessionInfo, SessionStatus};

pub const PROMPT_READY_SETTLE_MS: u64 = 450;
pub const PROMPT_TIMEOUT_MS: u64 = 20_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptGate {
    /// Not ready yet (still starting, TUI painting, or waiting for first output).
    Wait,
    /// Ready: send the prompt exactly once now.
    Send,
    /// Session never became ready in time (or exited/dormant).
    Timeout,
    /// Prompt was already dispatched.
    AlreadySent,
}

/// Confirms that a follow-up prompt actually started a new turn after paste + Enter.
/// For Attention sessions the timestamp must advance so an old pending prompt isn't mistaken
/// for a successful submission.
pub fn follow_up_submission_confirmed(
    prior_status: &SessionStatus,
    prior_since_ms: u64,
    status: &SessionStatus,
    status_since_ms: u64,
) -> bool {
    *status == SessionStatus::Running
        || (*status == SessionStatus::Attention
            && (*prior_status != SessionStatus::Attention || status_since_ms > prior_since_ms))
}

/// A dialog that owns the agent's input area. Pasting a prompt or pressing Enter while one is
/// open can answer the dialog (for example approving a command) instead of submitting the prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptBlocker {
    Approval,
    Dialog,
}

/// Result of attempting a follow-up prompt over the PTY.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FollowUpDeliveryOutcome {
    /// A new turn was observed (Running, or a fresh Attention state).
    Submitted,
    /// Input was written, but no new turn was observed within the retry budget.
    Unconfirmed,
    /// An approval prompt was already open (or appeared); later Enters were withheld.
    BlockedApproval,
    /// A question/selection/startup dialog was open (or appeared); later Enters were withheld.
    BlockedDialog,
    /// The session is no longer live.
    NotLive,
}

impl FollowUpDeliveryOutcome {
    pub fn blocker(blocker: PromptBlocker) -> Self {
        match blocker {
            PromptBlocker::Approval => Self::BlockedApproval,
            PromptBlocker::Dialog => Self::BlockedDialog,
        }
    }
}

/// Conservative bottom-of-screen detector for interactive question/selection/startup dialogs.
/// Pairs the visible key footer or cursored option list with option rows so ordinary prose that
/// mentions "Enter to select" is not treated as a dialog.
pub fn looks_like_interactive_dialog(tail_plain: &str) -> bool {
    const DIALOG_REGION_LINES: usize = 14;
    const FOOTERS: &[&str] = &[
        "enter to select",
        "esc to cancel",
        "enter to confirm",
        "enter to continue",
        "enter continue",
        "enter select",
        "enter confirm",
        "esc back",
        "↑/↓",
        "up/down",
    ];
    const STARTUP_MARKERS: &[&str] = &[
        "do you trust",
        "trust this folder",
        "trust and continue",
        "hooks need review",
        "new mcp servers found",
        "detected a custom api key",
        "running in bypass permissions mode",
        "allow external claude.md",
        "codex just got an upgrade",
        "choose working directory",
        "press t to trust",
    ];

    fn numbered_option(line: &str) -> (bool, bool) {
        let trimmed = line.trim_start();
        let (cursored, rest) = ["❯", "›", ">"]
            .iter()
            .find_map(|marker| {
                trimmed
                    .strip_prefix(marker)
                    .map(|rest| (true, rest.trim_start()))
            })
            .unwrap_or((false, trimmed));
        let bytes = rest.as_bytes();
        let mut i = 0;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let numbered = i > 0
            && bytes.get(i) == Some(&b'.')
            && bytes.get(i + 1).is_some_and(u8::is_ascii_whitespace);
        (numbered, cursored && numbered)
    }

    let all_lines: Vec<&str> = tail_plain
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let start = all_lines.len().saturating_sub(DIALOG_REGION_LINES);
    let region = &all_lines[start..];
    if region.is_empty() {
        return false;
    }
    let parsed: Vec<(bool, bool)> = region.iter().map(|line| numbered_option(line)).collect();
    let option_count = parsed.iter().filter(|(numbered, _)| *numbered).count();
    let has_cursored = parsed.iter().any(|(_, cursored)| *cursored);
    let has_cursored_pair = parsed.iter().enumerate().any(|(index, (_, cursored))| {
        *cursored
            && ((index > 0 && parsed[index - 1].0)
                || (index + 1 < parsed.len() && parsed[index + 1].0))
    });
    if has_cursored_pair {
        return true;
    }
    let footer_lines: Vec<String> = region
        .iter()
        .rev()
        .take(5)
        .map(|line| line.to_lowercase())
        .collect();
    let has_footer = footer_lines
        .iter()
        .any(|line| FOOTERS.iter().any(|needle| line.contains(needle)));
    if !has_footer {
        return false;
    }
    if option_count >= 2 && has_cursored {
        return true;
    }
    let lower_region = region.join("\n").to_lowercase();
    STARTUP_MARKERS
        .iter()
        .any(|marker| lower_region.contains(marker))
}

/// Returns why automated prompt input must not be written/submitted right now. Hook-reported
/// Approval is authoritative; the tail check covers hookless TUIs and dialogs that appear after
/// paste but before Enter.
pub fn prompt_blocker(
    status: &SessionStatus,
    attention_kind: Option<AttentionKind>,
    tail_plain: &str,
) -> Option<PromptBlocker> {
    if *status == SessionStatus::Attention && attention_kind == Some(AttentionKind::Approval) {
        return Some(PromptBlocker::Approval);
    }
    if crate::team::looks_like_command_approval(tail_plain) {
        return Some(PromptBlocker::Approval);
    }
    if looks_like_interactive_dialog(tail_plain) {
        return Some(PromptBlocker::Dialog);
    }
    None
}

/// Pure state machine deciding when it is safe to inject a prompt into a freshly spawned CLI agent.
#[derive(Clone, Debug)]
pub struct PromptDispatcher {
    started_at_ms: u64,
    deadline_ms: u64,
    ready_quiet_ms: u64,
    sent: bool,
}

impl PromptDispatcher {
    pub fn new(started_at_ms: u64, timeout_ms: u64) -> Self {
        Self {
            started_at_ms,
            deadline_ms: timeout_ms,
            ready_quiet_ms: PROMPT_READY_SETTLE_MS,
            sent: false,
        }
    }

    pub fn on_observe(
        &mut self,
        info: &SessionInfo,
        digest: &SessionDigest,
        now_ms: u64,
    ) -> PromptGate {
        if self.sent {
            return PromptGate::AlreadySent;
        }
        if now_ms.saturating_sub(self.started_at_ms) >= self.deadline_ms {
            return PromptGate::Timeout;
        }
        if !info.is_live || matches!(info.status, SessionStatus::Stopped | SessionStatus::Exited) {
            return PromptGate::Timeout;
        }
        if info.status == SessionStatus::Starting {
            return PromptGate::Wait;
        }
        let Some(last_output) = digest.last_output_at_ms else {
            return PromptGate::Wait;
        };
        if now_ms.saturating_sub(last_output) >= self.ready_quiet_ms {
            self.sent = true;
            PromptGate::Send
        } else {
            PromptGate::Wait
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(status: SessionStatus, is_live: bool) -> SessionInfo {
        let mut info = crate::models::PersistedTask {
            id: "t-1".into(),
            project_id: "p-1".into(),
            agent_id: "claude".into(),
            agent_name: "Claude Code".into(),
            title: "Test".into(),
            custom_title: false,
            cwd: "/tmp".into(),
            target: crate::models::WorkspaceTarget::Local,
            worktree_path: None,
            worktree_branch: None,
            pinned_cwd: None,
            proxy_mode: crate::models::ProxyMode::Direct,
            created_at: 0,
            last_active_at: 0,
        }
        .to_stopped_session_info();
        info.status = status;
        info.is_live = is_live;
        info
    }

    #[test]
    fn follow_up_submission_requires_running_or_fresh_attention() {
        assert!(follow_up_submission_confirmed(
            &SessionStatus::Idle,
            0,
            &SessionStatus::Running,
            10,
        ));
        assert!(follow_up_submission_confirmed(
            &SessionStatus::Attention,
            100,
            &SessionStatus::Running,
            110,
        ));
        assert!(!follow_up_submission_confirmed(
            &SessionStatus::Attention,
            100,
            &SessionStatus::Attention,
            100,
        ));
        assert!(follow_up_submission_confirmed(
            &SessionStatus::Attention,
            100,
            &SessionStatus::Attention,
            101,
        ));
        assert!(!follow_up_submission_confirmed(
            &SessionStatus::Idle,
            0,
            &SessionStatus::Idle,
            0,
        ));
    }

    #[test]
    fn prompt_dispatcher_waits_for_first_output_and_settle_then_fires_once() {
        let mut d = PromptDispatcher::new(1_000, PROMPT_TIMEOUT_MS);
        let starting = info(SessionStatus::Starting, true);
        let running = info(SessionStatus::Running, true);
        let empty = SessionDigest::default();
        assert_eq!(d.on_observe(&starting, &empty, 1_100), PromptGate::Wait);

        let with_output = SessionDigest {
            last_output_at_ms: Some(2_000),
            status_since_ms: 2_000,
            attention_kind: None,
        };
        // Output just arrived: wait for the TUI to settle.
        assert_eq!(
            d.on_observe(&running, &with_output, 2_100),
            PromptGate::Wait
        );
        // Quiet long enough: send once.
        assert_eq!(
            d.on_observe(&running, &with_output, 2_000 + PROMPT_READY_SETTLE_MS),
            PromptGate::Send
        );
        assert_eq!(
            d.on_observe(&running, &with_output, 5_000),
            PromptGate::AlreadySent
        );
    }

    #[test]
    fn prompt_dispatcher_times_out_for_dormant_or_silent_sessions() {
        let mut d = PromptDispatcher::new(0, 1_000);
        let stopped = info(SessionStatus::Stopped, false);
        assert_eq!(
            d.on_observe(&stopped, &SessionDigest::default(), 100),
            PromptGate::Timeout
        );
        let mut d = PromptDispatcher::new(0, 1_000);
        let running = info(SessionStatus::Running, true);
        let empty = SessionDigest::default();
        assert_eq!(d.on_observe(&running, &empty, 500), PromptGate::Wait);
        assert_eq!(d.on_observe(&running, &empty, 1_000), PromptGate::Timeout);
    }
    #[test]
    fn interactive_dialog_detection_is_conservative() {
        let claude_question =
            "? Which approach?\n❯ 1. Option A\n  2. Option B\nEnter to select · Esc to cancel";
        assert!(looks_like_interactive_dialog(claude_question));
        let plan_approval = "Ready to code?\n❯ 1. Yes, proceed\n  2. No, go back";
        assert!(looks_like_interactive_dialog(plan_approval));
        let trust_dialog = "Do you trust this folder?\n› 1. Yes, trust and continue\n  2. No\nEnter to confirm · Esc to cancel";
        assert!(looks_like_interactive_dialog(trust_dialog));
        assert!(!looks_like_interactive_dialog(
            "Here is a numbered list:\n1. first item\n2. second item\nDone."
        ));
        assert!(!looks_like_interactive_dialog(
            "Press Enter to select a branch in git later.\n1. alpha\n2. beta"
        ));
    }

    #[test]
    fn prompt_blocker_prefers_hook_approval_and_flags_dialogues() {
        assert_eq!(
            prompt_blocker(&SessionStatus::Attention, Some(AttentionKind::Approval), ""),
            Some(PromptBlocker::Approval)
        );
        assert_eq!(
            prompt_blocker(
                &SessionStatus::Idle,
                None,
                "❯ 1. Option A\n  2. Option B\nEnter to select · Esc to cancel"
            ),
            Some(PromptBlocker::Dialog)
        );
        assert_eq!(
            prompt_blocker(&SessionStatus::Idle, None, "plain shell prompt $"),
            None
        );
    }
}
