//! Broadcast: send one message to several explicitly selected live sessions.
//!
//! Pure selection/reporting logic; callers resolve target ids from the workspace IPC layer.

use crate::session_manager::{InputOrigin, SessionManager, WriteError};
use serde::{Deserialize, Serialize};

pub const MAX_BROADCAST_TARGETS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BroadcastOutcome {
    Delivered,
    SkippedNotFound,
    SkippedDormant,
    SkippedQueueFull,
    SkippedClosed,
}

impl BroadcastOutcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Delivered => "delivered",
            Self::SkippedNotFound => "skipped_not_found",
            Self::SkippedDormant => "skipped_dormant",
            Self::SkippedQueueFull => "skipped_queue_full",
            Self::SkippedClosed => "skipped_closed",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BroadcastTargetResult {
    pub target: String,
    pub session_id: Option<String>,
    pub title: Option<String>,
    pub outcome: BroadcastOutcome,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BroadcastReport {
    pub results: Vec<BroadcastTargetResult>,
}

impl BroadcastReport {
    pub fn delivered(&self) -> usize {
        self.results
            .iter()
            .filter(|r| r.outcome == BroadcastOutcome::Delivered)
            .count()
    }
}

/// Trim, drop empties and dedupe target identifiers while preserving first-seen order,
/// capped at `MAX_BROADCAST_TARGETS`.
pub fn normalize_targets(raw: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in raw {
        for part in item.split(',') {
            let trimmed = part.trim();
            if trimmed.is_empty() || out.iter().any(|x| x == trimmed) {
                continue;
            }
            out.push(trimmed.to_string());
            if out.len() >= MAX_BROADCAST_TARGETS {
                return out;
            }
        }
    }
    out
}

/// Send `text` to already-resolved session ids. Never mutates auto-titles or clears Attention;
/// dormant/closed/queue-full sessions are reported explicitly instead of silently skipped.
pub fn broadcast_resolved(
    sessions: &SessionManager,
    raw_targets: &[String],
    text: &str,
    submit: bool,
) -> BroadcastReport {
    let mut report = BroadcastReport::default();
    if text.trim().is_empty() {
        for target in normalize_targets(raw_targets) {
            report.results.push(BroadcastTargetResult {
                target,
                session_id: None,
                title: None,
                outcome: BroadcastOutcome::SkippedNotFound,
            });
        }
        return report;
    }
    let payload = if submit {
        format!("{text}\r")
    } else {
        text.to_string()
    };
    for target in normalize_targets(raw_targets) {
        let Some(sess) = sessions.get(&target) else {
            report.results.push(BroadcastTargetResult {
                target,
                session_id: None,
                title: None,
                outcome: BroadcastOutcome::SkippedNotFound,
            });
            continue;
        };
        let info = sess.info_snapshot();
        let outcome = if !sess.is_live() {
            BroadcastOutcome::SkippedDormant
        } else {
            match sess.write_input(payload.as_bytes(), InputOrigin::Broadcast) {
                Ok(()) => BroadcastOutcome::Delivered,
                Err(WriteError::QueueFull) => BroadcastOutcome::SkippedQueueFull,
                Err(WriteError::Closed) => BroadcastOutcome::SkippedClosed,
            }
        };
        report.results.push(BroadcastTargetResult {
            target,
            session_id: Some(info.id),
            title: Some(info.title),
            outcome,
        });
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_targets_trims_dedupes_and_caps() {
        let raw = vec![
            " a, b ".to_string(),
            "b".to_string(),
            "".to_string(),
            "c".to_string(),
        ];
        assert_eq!(normalize_targets(&raw), vec!["a", "b", "c"]);

        let many: Vec<String> = (0..50).map(|i| format!("id-{i}")).collect();
        assert_eq!(normalize_targets(&many).len(), MAX_BROADCAST_TARGETS);
    }
}
