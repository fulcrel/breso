//! Pure launch helpers: deferred prompt injection (never via `initial_command`, which bypasses
//! agent startup and hook wiring) for programmatic task creation (IPC `/new`, Broadcast, Arena).

use crate::models::{SessionDigest, SessionInfo, SessionStatus};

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
}
