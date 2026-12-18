use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::models::{AttentionKind, SessionStatus};

/// Maximum number of fleet status events kept in memory. The log is a bounded ring so
/// long-running desktop sessions never accumulate unbounded history.
pub const MAX_FLEET_EVENTS: usize = 512;

/// A single session status transition. Kept in memory only; never persisted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetEvent {
    pub seq: u64,
    pub ts_ms: u64,
    pub session_id: String,
    pub title: String,
    pub status: SessionStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attention_kind: Option<AttentionKind>,
}

/// Bounded in-memory event log shared by all live sessions and exposed through the CLI
/// (`Breso events`) so agents can observe status transitions without polling full state.
#[derive(Debug, Default)]
pub struct FleetEventLog {
    next_seq: u64,
    events: VecDeque<FleetEvent>,
}

impl FleetEventLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(
        &mut self,
        now_ms: u64,
        session_id: impl Into<String>,
        title: impl Into<String>,
        status: SessionStatus,
        attention_kind: Option<AttentionKind>,
    ) -> u64 {
        let seq = self.next_seq + 1;
        self.next_seq = seq;
        let attention_kind = if status == SessionStatus::Attention {
            attention_kind
        } else {
            None
        };
        self.events.push_back(FleetEvent {
            seq,
            ts_ms: now_ms,
            session_id: session_id.into(),
            title: title.into(),
            status,
            attention_kind,
        });
        while self.events.len() > MAX_FLEET_EVENTS {
            self.events.pop_front();
        }
        seq
    }

    pub fn latest_seq(&self) -> u64 {
        self.next_seq
    }

    /// Events with `seq > since_seq`, optionally filtered by session id, bounded by `limit`.
    /// When `limit` is exceeded the most recent matching events are returned.
    pub fn since(&self, since_seq: u64, session_id: Option<&str>, limit: usize) -> Vec<FleetEvent> {
        if limit == 0 {
            return Vec::new();
        }
        let mut matched: Vec<FleetEvent> = self
            .events
            .iter()
            .filter(|e| e.seq > since_seq)
            .filter(|e| session_id.is_none_or(|sid| e.session_id == sid))
            .cloned()
            .collect();
        if matched.len() > limit {
            matched.drain(..matched.len() - limit);
        }
        matched
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.events.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_monotonic_sequences_and_filters_since() {
        let mut log = FleetEventLog::new();
        let s1 = log.record(10, "a", "Alpha", SessionStatus::Running, None);
        let s2 = log.record(
            20,
            "b",
            "Beta",
            SessionStatus::Attention,
            Some(AttentionKind::Approval),
        );
        let s3 = log.record(30, "a", "Alpha", SessionStatus::Exited, None);
        assert_eq!((s1, s2, s3), (1, 2, 3));
        assert_eq!(log.latest_seq(), 3);

        let all = log.since(0, None, 10);
        assert_eq!(all.len(), 3);
        assert_eq!(all[1].attention_kind, Some(AttentionKind::Approval));

        let after_first = log.since(1, None, 10);
        assert_eq!(
            after_first.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![2, 3]
        );

        let only_a = log.since(0, Some("a"), 10);
        assert_eq!(only_a.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![1, 3]);

        let latest_two = log.since(0, None, 2);
        assert_eq!(
            latest_two.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![2, 3]
        );
    }

    #[test]
    fn clears_attention_kind_for_non_attention_status_and_bounds_log() {
        let mut log = FleetEventLog::new();
        let seq = log.record(
            1,
            "a",
            "Alpha",
            SessionStatus::Running,
            Some(AttentionKind::Approval),
        );
        assert_eq!(seq, 1);
        assert_eq!(log.since(0, None, 10)[0].attention_kind, None);

        for i in 0..(MAX_FLEET_EVENTS + 5) {
            log.record(i as u64, "a", "Alpha", SessionStatus::Running, None);
        }
        assert_eq!(log.len(), MAX_FLEET_EVENTS);
        assert!(log.since(0, None, MAX_FLEET_EVENTS)[0].seq > 1);
    }
}
