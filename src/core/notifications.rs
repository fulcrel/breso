use crate::models::SessionStatus;
use gpui::{SharedString, SystemNotification};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttentionNotifyDecision {
    /// Session is not waiting for attention or was already handled for this turn.
    Skip,
    /// Mark this attention turn as seen/suppressed without popping an OS banner
    /// (e.g., currently viewed in the active window, bare shell, or notifications disabled).
    MarkSeenOnly,
    /// Emit a native OS notification for this background agent turn.
    Notify,
}

/// Decides whether a session in `Attention` should emit a native OS desktop notification.
///
/// Key anti-spam invariants:
/// 1. Currently viewed sessions MUST return `MarkSeenOnly` so switching tabs or apps later
///    never fires a belated "ghost" notification for a turn the user already watched finish.
/// 2. Bare `shell` sessions never emit "agent waiting for input" popups.
/// 3. Disabling desktop notifications also suppresses backfilling old `Attention` sessions
///    if the user turns notifications back on later.
pub fn evaluate_attention_notification(
    enabled: bool,
    status: SessionStatus,
    agent_id: &str,
    is_currently_viewed: bool,
    already_notified: bool,
) -> AttentionNotifyDecision {
    if status != SessionStatus::Attention {
        return AttentionNotifyDecision::Skip;
    }
    if already_notified {
        return AttentionNotifyDecision::Skip;
    }
    if !enabled || is_currently_viewed || agent_id == "shell" {
        return AttentionNotifyDecision::MarkSeenOnly;
    }
    AttentionNotifyDecision::Notify
}

/// Builds a native GPUI `SystemNotification` delivered directly by Breso's own OS app identity
/// (`UNUserNotificationCenter` on macOS, WinRT Toast on Windows, freedesktop on Linux) —
/// avoiding `osascript` ("Script Editor") attribution and intrusive hardcoded sounds.
pub fn build_attention_notification(
    session_id: &str,
    project_name: &str,
    agent_name: &str,
    task_title: &str,
    is_zh: bool,
) -> SystemNotification {
    let clean_proj = project_name.trim();
    let clean_agent = agent_name.trim();
    let clean_title = task_title.trim();

    let title = match (clean_proj.is_empty(), clean_agent.is_empty()) {
        (false, false) => format!("{clean_proj} · {clean_agent}"),
        (false, true) => clean_proj.to_string(),
        (true, false) => clean_agent.to_string(),
        (true, true) => "Breso".to_string(),
    };

    let body = if is_zh {
        if clean_title.is_empty() {
            "等待你的输入或审批".to_string()
        } else {
            format!("{clean_title} · 等待你的输入或审批")
        }
    } else if clean_title.is_empty() {
        "Waiting for your input".to_string()
    } else {
        format!("{clean_title} · Waiting for your input")
    };

    SystemNotification {
        tag: SharedString::from(session_id.to_string()),
        title: SharedString::from(title),
        body: SharedString::from(body),
        actions: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn currently_viewed_session_is_marked_seen_to_prevent_ghost_notifications() {
        assert_eq!(
            evaluate_attention_notification(true, SessionStatus::Attention, "agy", true, false),
            AttentionNotifyDecision::MarkSeenOnly
        );
        // After switching away, `already_notified` is now true -> must NOT notify retroactively
        assert_eq!(
            evaluate_attention_notification(true, SessionStatus::Attention, "agy", false, true),
            AttentionNotifyDecision::Skip
        );
    }

    #[test]
    fn bare_shell_and_disabled_setting_never_notify() {
        assert_eq!(
            evaluate_attention_notification(true, SessionStatus::Attention, "shell", false, false),
            AttentionNotifyDecision::MarkSeenOnly
        );
        assert_eq!(
            evaluate_attention_notification(
                false,
                SessionStatus::Attention,
                "claude",
                false,
                false
            ),
            AttentionNotifyDecision::MarkSeenOnly
        );
        assert_eq!(
            evaluate_attention_notification(true, SessionStatus::Running, "claude", false, false),
            AttentionNotifyDecision::Skip
        );
    }

    #[test]
    fn background_agent_notifies_once_and_builds_clean_native_payload() {
        assert_eq!(
            evaluate_attention_notification(true, SessionStatus::Attention, "claude", false, false),
            AttentionNotifyDecision::Notify
        );

        let zh = build_attention_notification("s-1", "breso", "Claude Code", "Fix auth", true);
        assert_eq!(zh.tag.as_ref(), "s-1");
        assert_eq!(zh.title.as_ref(), "breso · Claude Code");
        assert_eq!(zh.body.as_ref(), "Fix auth · 等待你的输入或审批");

        let en = build_attention_notification("s-2", "api", "Codex", "Add tests", false);
        assert_eq!(en.title.as_ref(), "api · Codex");
        assert_eq!(en.body.as_ref(), "Add tests · Waiting for your input");
    }
}
