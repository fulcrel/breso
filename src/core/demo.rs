//! Deterministic synthetic fleet for `Breso --demo`.
//!
//! Pure data + time math (no GPUI, no PTY, no config/tasks/network access) so the demo
//! window and its tests share the exact same timeline.

use crate::models::{AttentionKind, SessionStatus};

pub const DEMO_LOOP_MS: u64 = 24_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoTone {
    Default,
    Accent,
    Muted,
    Warn,
    Success,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DemoLine {
    pub text: String,
    pub tone: DemoTone,
}

impl DemoLine {
    fn plain(text: &str) -> Self {
        Self {
            text: text.to_string(),
            tone: DemoTone::Default,
        }
    }
    fn accent(text: &str) -> Self {
        Self {
            text: text.to_string(),
            tone: DemoTone::Accent,
        }
    }
    fn muted(text: &str) -> Self {
        Self {
            text: text.to_string(),
            tone: DemoTone::Muted,
        }
    }
    fn warn(text: &str) -> Self {
        Self {
            text: text.to_string(),
            tone: DemoTone::Warn,
        }
    }
    fn success(text: &str) -> Self {
        Self {
            text: text.to_string(),
            tone: DemoTone::Success,
        }
    }
}

#[derive(Clone, Debug)]
pub struct DemoCardVm {
    pub project: String,
    pub title: String,
    pub agent_id: String,
    pub agent_name: String,
    pub branch: String,
    pub status: SessionStatus,
    pub attention_kind: Option<AttentionKind>,
    pub status_age_ms: u64,
    pub last_output_age_ms: u64,
    pub preview: Vec<DemoLine>,
}

/// Snapshot of one scripted agent at a given loop phase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DemoAgent {
    pub project: &'static str,
    pub title: &'static str,
    pub agent_id: &'static str,
    pub agent_name: &'static str,
    pub branch: &'static str,
    lines: &'static [&'static str],
    /// (start_ms, status, attention_kind)
    phases: &'static [(u64, SessionStatus, Option<AttentionKind>)],
}

const fn seg(
    start_ms: u64,
    status: SessionStatus,
    kind: Option<AttentionKind>,
) -> (u64, SessionStatus, Option<AttentionKind>) {
    (start_ms, status, kind)
}

const DEMO_AGENTS: &[DemoAgent] = &[
    DemoAgent {
        project: "billing-api",
        title: "Fix idempotency key race in checkout",
        agent_id: "claude",
        agent_name: "Claude Code",
        branch: "fix/idempotency-race",
        lines: &[
            "Read src/checkout/idempotency.rs",
            "Edit src/checkout/idempotency.rs +38 -12",
            "Bash(cargo test checkout::)",
            "test checkout::idempotency ... ok",
            "Bash(cargo test --all)",
            "test result: ok. 214 passed",
        ],
        phases: &[
            seg(0, SessionStatus::Running, None),
            seg(
                6_000,
                SessionStatus::Attention,
                Some(AttentionKind::Approval),
            ),
            seg(13_000, SessionStatus::Running, None),
            seg(20_000, SessionStatus::Idle, None),
        ],
    },
    DemoAgent {
        project: "billing-api",
        title: "Add invoice webhook retry tests",
        agent_id: "codex",
        agent_name: "Codex",
        branch: "test/webhook-retries",
        lines: &[
            "Thinking about retry backoff edges",
            "Edit tests/webhooks_retry.rs +64 -0",
            "Edit src/webhooks/dispatch.rs +9 -4",
            "Bash(npm test -- webhooks)",
            "Waiting for the next instruction",
        ],
        phases: &[
            seg(0, SessionStatus::Running, None),
            seg(
                9_000,
                SessionStatus::Attention,
                Some(AttentionKind::TurnFinished),
            ),
        ],
    },
    DemoAgent {
        project: "web-console",
        title: "Migrate settings drawer to signals",
        agent_id: "agy",
        agent_name: "Antigravity",
        branch: "refactor/settings-signals",
        lines: &[
            "Scanning src/settings/*.tsx",
            "Edit src/settings/Drawer.tsx +120 -88",
            "Edit src/settings/store.ts +44 -31",
            "Bash(npm run typecheck)",
            "Typecheck passed in 2.4s",
        ],
        phases: &[
            seg(0, SessionStatus::Idle, None),
            seg(3_000, SessionStatus::Running, None),
            seg(
                16_000,
                SessionStatus::Attention,
                Some(AttentionKind::Heuristic),
            ),
        ],
    },
    DemoAgent {
        project: "infra",
        title: "Pin base image and trim Docker layers",
        agent_id: "opencode",
        agent_name: "OpenCode",
        branch: "chore/slim-image",
        lines: &[
            "Read Dockerfile",
            "Edit Dockerfile +14 -9",
            "Bash(docker build --target=api .)",
            "Step 7/12 : RUN cargo build --release",
            "Caching layer 6f3a9c",
        ],
        phases: &[seg(0, SessionStatus::Running, None)],
    },
    DemoAgent {
        project: "web-console",
        title: "Fix keyboard focus trap in modal",
        agent_id: "claude",
        agent_name: "Claude Code",
        branch: "fix/focus-trap",
        lines: &[
            "Grep \"focusTrap\" src/",
            "Edit src/a11y/focus-trap.ts +27 -5",
            "Bash(pnpm test a11y)",
            "Allow Bash(npm test)? [y/N]",
        ],
        phases: &[
            seg(0, SessionStatus::Running, None),
            seg(
                14_000,
                SessionStatus::Attention,
                Some(AttentionKind::Approval),
            ),
        ],
    },
    DemoAgent {
        project: "docs",
        title: "Draft zero-port remote setup guide",
        agent_id: "codex",
        agent_name: "Codex",
        branch: "docs/remote-setup",
        lines: &[
            "Read docs/mobile-remote-setup.md",
            "Edit docs/remote-setup.mdx +96 -4",
            "Bash(mdbook build)",
            "Docs build succeeded",
            "Ready to summarize changes",
        ],
        phases: &[
            seg(0, SessionStatus::Running, None),
            seg(
                11_000,
                SessionStatus::Attention,
                Some(AttentionKind::TurnFinished),
            ),
            seg(18_000, SessionStatus::Running, None),
        ],
    },
    DemoAgent {
        project: "infra",
        title: "Audit Terraform plan for drift",
        agent_id: "gemini",
        agent_name: "Gemini CLI",
        branch: "audit/tf-drift",
        lines: &[
            "Read infra/modules/network/main.tf",
            "Plan: 2 to change, 0 to destroy",
            "No drift in production state",
            "Audit complete",
        ],
        phases: &[
            seg(0, SessionStatus::Running, None),
            seg(8_000, SessionStatus::Idle, None),
        ],
    },
    DemoAgent {
        project: "billing-api",
        title: "Profile settlement batch job",
        agent_id: "codex",
        agent_name: "Codex",
        branch: "perf/settlement-batch",
        lines: &[
            "Bash(cargo bench settlement)",
            "baseline: 4.2s p95",
            "Edit src/jobs/settlement.rs +15 -8",
            "Bash(cargo bench settlement)",
            "candidate: 2.7s p95 (-35%)",
        ],
        phases: &[
            seg(0, SessionStatus::Running, None),
            seg(
                17_000,
                SessionStatus::Attention,
                Some(AttentionKind::TurnFinished),
            ),
        ],
    },
];

#[derive(Clone, Debug)]
pub struct DemoFleet {
    clock_ms: u64,
}

impl Default for DemoFleet {
    fn default() -> Self {
        Self::new()
    }
}

impl DemoFleet {
    pub fn new() -> Self {
        Self { clock_ms: 0 }
    }

    #[cfg(test)]
    fn clock_ms(&self) -> u64 {
        self.clock_ms
    }

    pub fn tick(&mut self, dt_ms: u64) {
        self.clock_ms = (self.clock_ms.saturating_add(dt_ms)) % DEMO_LOOP_MS;
    }

    /// Compute the full fleet snapshot at the current loop phase (deterministic, pure).
    pub fn snapshot(&self) -> Vec<DemoCardVm> {
        let phase = self.clock_ms % DEMO_LOOP_MS;
        DEMO_AGENTS
            .iter()
            .enumerate()
            .map(|(idx, agent)| {
                let seg_index = agent
                    .phases
                    .iter()
                    .rposition(|(start, _, _)| *start <= phase)
                    .unwrap_or(0);
                let start = agent.phases[seg_index].0;
                let status = agent.phases[seg_index].1.clone();
                let kind = agent.phases[seg_index].2;
                let status_age_ms = phase.saturating_sub(start);
                let output_period = match status {
                    SessionStatus::Running => 900 + (idx as u64) * 130,
                    SessionStatus::Attention => 4_500 + (idx as u64) * 220,
                    _ => 6_000 + (idx as u64) * 300,
                };
                let last_output_age_ms = (status_age_ms % output_period).max(100);

                let preview_count = match status {
                    SessionStatus::Attention => agent.lines.len(),
                    _ => {
                        let reveal = 2
                            + (status_age_ms / 1_500)
                                .min((agent.lines.len() as u64).saturating_sub(2));
                        reveal as usize
                    }
                };
                let preview = agent.lines[..preview_count.min(agent.lines.len())]
                    .iter()
                    .enumerate()
                    .map(|(i, line)| stylize_line(line, &status, i))
                    .collect();
                DemoCardVm {
                    project: agent.project.to_string(),
                    title: agent.title.to_string(),
                    agent_id: agent.agent_id.to_string(),
                    agent_name: agent.agent_name.to_string(),
                    branch: agent.branch.to_string(),
                    status,
                    attention_kind: kind,
                    status_age_ms,
                    last_output_age_ms,
                    preview,
                }
            })
            .collect()
    }
}

fn stylize_line(line: &str, status: &SessionStatus, index: usize) -> DemoLine {
    if line.starts_with("test result") || line.contains("passed") || line.contains("succeeded") {
        DemoLine::success(line)
    } else if line.contains("[y/N]") || line.contains("Allow ") {
        DemoLine::warn(line)
    } else if line.starts_with("Bash(") || line.starts_with("Read ") || line.starts_with("Grep ") {
        DemoLine::accent(line)
    } else if line.starts_with("Thinking") || line.starts_with("Waiting") {
        DemoLine::warn(line)
    } else if *status == SessionStatus::Idle && index + 1 == 4 {
        DemoLine::success(line)
    } else if index == 0 && *status == SessionStatus::Idle {
        DemoLine::muted(line)
    } else {
        DemoLine::plain(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_timeline_has_running_and_waiting_agents_and_is_deterministic() {
        let mut fleet = DemoFleet::new();
        fleet.tick(6_500);
        let first = fleet.snapshot();
        let second = fleet.snapshot();
        assert_eq!(first.len(), 8);
        assert!(first.iter().any(|c| c.status == SessionStatus::Running));
        assert!(first.iter().any(|c| c.status == SessionStatus::Attention));
        assert!(first
            .iter()
            .any(|c| c.attention_kind == Some(AttentionKind::Approval)));
        // Pure snapshot: repeated calls at the same clock are identical.
        assert_eq!(
            first.iter().map(|c| &c.status).collect::<Vec<_>>(),
            second.iter().map(|c| &c.status).collect::<Vec<_>>()
        );
        assert!(!first[0].preview.is_empty());
    }

    #[test]
    fn demo_loop_wraps_without_overflow() {
        let mut fleet = DemoFleet::new();
        fleet.tick(DEMO_LOOP_MS + 250);
        assert_eq!(fleet.clock_ms(), 250);
        fleet.tick(u64::MAX);
        assert!(fleet.clock_ms() < DEMO_LOOP_MS);
        let cards = fleet.snapshot();
        assert!(cards.iter().all(|c| c.status_age_ms < DEMO_LOOP_MS));
    }
}
