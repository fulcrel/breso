//! Deterministic automatic Harness/model routing for Team workflows and Swarms.
//!
//! Automatic choices are driven by explicit, inspectable capability profiles — never random,
//! never by calling a model API. Built-in profiles score installed Harnesses and leave the model
//! blank so the CLI uses its own current/default model (Breso cannot know which model ids a
//! user's CLI version/account actually offers). Users can override, disable, or add concrete
//! model-specific profiles through `AppConfig::auto_route_profiles` in config.json.
//! If the top matches tie or fall below the confidence threshold, routing returns a low-confidence
//! outcome so the UI can ask the user to switch to Manual instead of guessing.

use crate::team::{model_args, SwarmRole, SWARM_ROLES};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CapabilityScores {
    #[serde(default)]
    pub planning: u8,
    #[serde(default)]
    pub coding: u8,
    #[serde(default)]
    pub testing: u8,
    #[serde(default)]
    pub review: u8,
    #[serde(default)]
    pub researching: u8,
    #[serde(default)]
    pub docs: u8,
    #[serde(default)]
    pub orchestration: u8,
    #[serde(default)]
    pub speed: u8,
}

impl CapabilityScores {
    pub fn weighted_score(&self, weights: &CapabilityScores) -> u32 {
        let pairs = [
            (self.planning, weights.planning),
            (self.coding, weights.coding),
            (self.testing, weights.testing),
            (self.review, weights.review),
            (self.researching, weights.researching),
            (self.docs, weights.docs),
            (self.orchestration, weights.orchestration),
            (self.speed, weights.speed),
        ];
        pairs
            .iter()
            .map(|(score, weight)| u32::from(*score) * u32::from(*weight))
            .sum()
    }

    pub fn max_score(weights: &CapabilityScores) -> u32 {
        let total_weight = u32::from(weights.planning)
            + u32::from(weights.coding)
            + u32::from(weights.testing)
            + u32::from(weights.review)
            + u32::from(weights.researching)
            + u32::from(weights.docs)
            + u32::from(weights.orchestration)
            + u32::from(weights.speed);
        total_weight * 5
    }

    /// Concise, inspectable explanation of the dimensions that mattered for this match.
    pub fn match_summary(&self, weights: &CapabilityScores) -> String {
        let dims = [
            ("planning", self.planning, weights.planning),
            ("coding", self.coding, weights.coding),
            ("testing", self.testing, weights.testing),
            ("review", self.review, weights.review),
            ("researching", self.researching, weights.researching),
            ("docs", self.docs, weights.docs),
            ("orchestration", self.orchestration, weights.orchestration),
            ("speed", self.speed, weights.speed),
        ];
        dims.iter()
            .filter(|(_, _, weight)| *weight > 0)
            .map(|(name, score, weight)| format!("{name} {score}/5 ×{weight}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn enabled_by_default() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HarnessProfile {
    pub agent_id: String,
    /// Empty string means the harness's own default model; otherwise a model id.
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub scores: CapabilityScores,
    #[serde(default)]
    pub note: String,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
}

#[allow(clippy::too_many_arguments)]
fn scores(
    planning: u8,
    coding: u8,
    testing: u8,
    review: u8,
    researching: u8,
    docs: u8,
    orchestration: u8,
    speed: u8,
) -> CapabilityScores {
    CapabilityScores {
        planning,
        coding,
        testing,
        review,
        researching,
        docs,
        orchestration,
        speed,
    }
}

fn profile(
    agent_id: &str,
    model: &str,
    capability_scores: CapabilityScores,
    note: &str,
) -> HarnessProfile {
    HarnessProfile {
        agent_id: agent_id.to_string(),
        model: model.to_string(),
        scores: capability_scores,
        note: note.to_string(),
        enabled: true,
    }
}

/// Heuristic seed profiles bundled with Breso. Not a benchmark: they are intentionally simple,
/// visible in code and overridable via `AppConfig::auto_route_profiles`.
///
/// Every built-in profile intentionally uses an empty model (the CLI's own default/current model)
/// so automatic routing can never pass an unavailable model id. Users who want automatic route
/// selection among models they actually have can add explicit `(agent_id, model)` profiles in
/// `auto_route_profiles`.
pub fn builtin_profiles() -> Vec<HarnessProfile> {
    vec![
        profile(
            "claude",
            "",
            scores(4, 4, 3, 5, 3, 5, 5, 4),
            "Claude Code · CLI default model: planning/review/docs seed",
        ),
        profile(
            "codex",
            "",
            scores(4, 5, 4, 4, 3, 2, 4, 3),
            "Codex · CLI default model: coding/tests seed",
        ),
        profile(
            "gemini",
            "",
            scores(4, 4, 4, 4, 4, 4, 3, 4),
            "Gemini CLI · CLI default model: balanced generalist seed",
        ),
        profile(
            "agy",
            "",
            scores(4, 4, 3, 4, 5, 3, 3, 3),
            "Antigravity · CLI default model: research/planning seed",
        ),
        profile(
            "opencode",
            "",
            scores(3, 4, 3, 3, 3, 3, 3, 4),
            "OpenCode · CLI default model: generalist seed",
        ),
        profile(
            "pi",
            "",
            scores(3, 4, 3, 3, 3, 2, 3, 4),
            "Pi · CLI default model: coding seed",
        ),
        profile(
            "copilot",
            "",
            scores(3, 4, 4, 4, 3, 3, 3, 4),
            "Copilot CLI · CLI default model: coding/review seed",
        ),
        profile(
            "cursor",
            "",
            scores(4, 4, 3, 4, 3, 3, 4, 4),
            "Cursor CLI · CLI default model: balanced seed",
        ),
        profile(
            "qwen",
            "",
            scores(3, 4, 3, 3, 3, 2, 2, 4),
            "Qwen Code · CLI default model: coding seed",
        ),
        profile(
            "amp",
            "",
            scores(4, 4, 3, 4, 4, 3, 4, 3),
            "Amp · CLI default model: research/review seed",
        ),
        profile(
            "cline",
            "",
            scores(4, 4, 4, 4, 4, 3, 3, 3),
            "Cline · CLI default model: generalist seed",
        ),
        profile(
            "kilo",
            "",
            scores(4, 4, 4, 4, 4, 3, 3, 4),
            "Kilo · CLI default model: generalist seed",
        ),
    ]
}

/// Merges built-in profiles with user overrides. Overrides match on `(agent_id, model)`
/// case-insensitively; `enabled: false` disables a built-in profile for this user.
pub fn merged_profiles(overrides: &[HarnessProfile]) -> Vec<HarnessProfile> {
    let mut out = builtin_profiles();
    for ov in overrides {
        let agent = ov.agent_id.trim();
        if agent.is_empty() {
            continue;
        }
        let model = ov.model.trim();
        let existing = out.iter().position(|p| {
            p.agent_id.eq_ignore_ascii_case(agent) && p.model.eq_ignore_ascii_case(model)
        });
        let mut normalized = HarnessProfile {
            agent_id: agent.to_string(),
            model: model.to_string(),
            scores: ov.scores.clone(),
            note: if ov.note.trim().is_empty() {
                "user override".to_string()
            } else {
                ov.note.trim().to_string()
            },
            enabled: ov.enabled,
        };
        if let Some(idx) = existing {
            if normalized.enabled {
                out[idx] = normalized;
            } else {
                out.remove(idx);
            }
        } else if normalized.enabled {
            normalized.enabled = true;
            out.push(normalized);
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoRouteChoice {
    pub agent_id: String,
    pub model: String,
    pub score: u32,
    pub max_score: u32,
    pub summary: String,
    pub note: String,
}

impl AutoRouteChoice {
    pub fn model_or_default(&self, default_label: &str) -> String {
        if self.model.trim().is_empty() {
            default_label.to_string()
        } else {
            self.model.trim().to_string()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutoRouteOutcome {
    Selected(AutoRouteChoice),
    /// Best candidates exist, but they tie or fall below the confidence threshold.
    LowConfidence {
        problem: String,
        candidates: Vec<AutoRouteChoice>,
    },
    /// No installed harness has a usable profile for this requirement.
    Unavailable {
        problem: String,
    },
}

impl AutoRouteOutcome {
    pub fn selected(&self) -> Option<&AutoRouteChoice> {
        match self {
            Self::Selected(choice) => Some(choice),
            _ => None,
        }
    }

    pub fn problem(&self) -> String {
        match self {
            Self::Selected(_) => String::new(),
            Self::LowConfidence { problem, .. } | Self::Unavailable { problem } => problem.clone(),
        }
    }
}

/// Capability weights for a Workflow stage (0=Plan, 1=Run, 2+=Review).
pub fn workflow_stage_requirement(stage_index: usize) -> CapabilityScores {
    match stage_index {
        0 => scores(5, 1, 1, 1, 2, 0, 2, 1),
        1 => scores(1, 5, 2, 0, 0, 0, 1, 1),
        _ => scores(1, 1, 4, 6, 0, 0, 0, 0),
    }
}

/// Capability weights for a Swarm canonical role.
pub fn swarm_role_requirement(role: SwarmRole) -> CapabilityScores {
    match role {
        SwarmRole::Planner => scores(5, 1, 0, 1, 2, 1, 3, 1),
        SwarmRole::Implementer => scores(1, 5, 2, 0, 0, 0, 0, 1),
        SwarmRole::Tester => scores(0, 3, 5, 1, 0, 0, 0, 1),
        SwarmRole::Reviewer => scores(1, 1, 3, 6, 0, 0, 0, 0),
        SwarmRole::Verifier => scores(0, 1, 4, 6, 1, 0, 0, 0),
        SwarmRole::Researcher => scores(2, 0, 0, 0, 5, 1, 1, 1),
        SwarmRole::Docs => scores(0, 0, 0, 1, 1, 5, 0, 2),
    }
}

/// Capability weights for the Swarm Coordinator itself.
pub fn coordinator_requirement() -> CapabilityScores {
    scores(4, 1, 0, 2, 1, 1, 5, 1)
}

fn select_best_filtered(
    requirement: &CapabilityScores,
    available_agents: &[String],
    profiles: &[HarnessProfile],
    avoid_agent: Option<&str>,
) -> AutoRouteOutcome {
    let max_score = CapabilityScores::max_score(requirement);
    if max_score == 0 {
        return AutoRouteOutcome::Unavailable {
            problem: "role requirement has no capability weights".to_string(),
        };
    }
    let mut choices: Vec<AutoRouteChoice> = profiles
        .iter()
        .filter(|profile| profile.enabled)
        .filter(|profile| {
            let agent = profile.agent_id.trim();
            agent != "shell"
                && available_agents
                    .iter()
                    .any(|id| id.eq_ignore_ascii_case(agent))
        })
        .filter(|profile| {
            !avoid_agent.is_some_and(|avoid| profile.agent_id.eq_ignore_ascii_case(avoid))
        })
        .filter(|profile| {
            let model = profile.model.trim();
            model.is_empty() || !model_args(&profile.agent_id, model).is_empty()
        })
        .map(|profile| {
            let score = profile.scores.weighted_score(requirement);
            let model = profile.model.trim().to_string();
            AutoRouteChoice {
                agent_id: profile.agent_id.trim().to_string(),
                model,
                score,
                max_score,
                summary: profile.scores.match_summary(requirement),
                note: profile.note.clone(),
            }
        })
        .collect();
    if choices.is_empty() {
        return AutoRouteOutcome::Unavailable {
            problem: "no installed harness has a capability profile".to_string(),
        };
    }
    choices.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.agent_id.cmp(&b.agent_id))
            .then_with(|| a.model.cmp(&b.model))
    });
    let top = choices[0].clone();
    if top.score == 0 || top.score.saturating_mul(2) < max_score {
        return AutoRouteOutcome::LowConfidence {
            problem: "best profile score is below the confidence threshold".to_string(),
            candidates: choices.into_iter().take(3).collect(),
        };
    }
    if choices.len() > 1 && choices[1].score == top.score {
        return AutoRouteOutcome::LowConfidence {
            problem: "multiple candidates tie for the best profile score".to_string(),
            candidates: choices.into_iter().take(3).collect(),
        };
    }
    AutoRouteOutcome::Selected(top)
}

/// Select a deterministic best match for an arbitrary requirement. Never random; ties or
/// low scores return `LowConfidence` so callers can fall back to Manual selection.
#[cfg(test)]
pub fn select_best(
    requirement: &CapabilityScores,
    available_agents: &[String],
    overrides: &[HarnessProfile],
) -> AutoRouteOutcome {
    let profiles = merged_profiles(overrides);
    select_best_filtered(requirement, available_agents, &profiles, None)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwarmAutoPlan {
    pub coordinator: AutoRouteOutcome,
    pub roles: Vec<(SwarmRole, AutoRouteOutcome)>,
}

/// Resolve automatic routes for all Workflow stages.
pub fn resolve_workflow_auto(
    available_agents: &[String],
    overrides: &[HarnessProfile],
) -> Vec<AutoRouteOutcome> {
    let profiles = merged_profiles(overrides);
    (0..3)
        .map(|stage| {
            select_best_filtered(
                &workflow_stage_requirement(stage),
                available_agents,
                &profiles,
                None,
            )
        })
        .collect()
}

/// Resolve automatic routes for the Swarm member roles only.
pub fn resolve_swarm_auto_roles(
    available_agents: &[String],
    overrides: &[HarnessProfile],
) -> Vec<(SwarmRole, AutoRouteOutcome)> {
    let profiles = merged_profiles(overrides);
    let mut roles = Vec::with_capacity(SWARM_ROLES.len());
    let mut implementer_agent: Option<String> = None;
    for role in SWARM_ROLES {
        let requirement = swarm_role_requirement(role);
        let outcome = if role == SwarmRole::Implementer {
            let outcome = select_best_filtered(&requirement, available_agents, &profiles, None);
            implementer_agent = outcome.selected().map(|c| c.agent_id.clone());
            outcome
        } else if role == SwarmRole::Verifier {
            if let Some(avoid) = implementer_agent.as_deref() {
                let alt =
                    select_best_filtered(&requirement, available_agents, &profiles, Some(avoid));
                if alt.selected().is_some() {
                    alt
                } else {
                    select_best_filtered(&requirement, available_agents, &profiles, None)
                }
            } else {
                select_best_filtered(&requirement, available_agents, &profiles, None)
            }
        } else {
            select_best_filtered(&requirement, available_agents, &profiles, None)
        };
        roles.push((role, outcome));
    }
    roles
}

/// Resolve automatic routes for the Swarm Coordinator and all canonical roles.
pub fn resolve_swarm_auto(
    available_agents: &[String],
    overrides: &[HarnessProfile],
) -> SwarmAutoPlan {
    let profiles = merged_profiles(overrides);
    let coordinator = select_best_filtered(
        &coordinator_requirement(),
        available_agents,
        &profiles,
        None,
    );
    let roles = resolve_swarm_auto_roles(available_agents, overrides);
    SwarmAutoPlan { coordinator, roles }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn builtin_profiles_never_invent_concrete_model_ids() {
        for profile in builtin_profiles() {
            assert!(
                profile.model.trim().is_empty(),
                "built-in profile for {} must use CLI default model, found {}",
                profile.agent_id,
                profile.model
            );
        }
    }

    #[test]
    fn all_builtin_harnesses_route_without_ties() {
        let available = installed(&[
            "claude", "codex", "gemini", "agy", "opencode", "pi", "copilot", "cursor", "qwen",
            "amp", "cline", "kilo",
        ]);
        for outcome in resolve_workflow_auto(&available, &[]) {
            assert!(
                outcome.selected().is_some(),
                "workflow route failed: {}",
                outcome.problem()
            );
        }
        let plan = resolve_swarm_auto(&available, &[]);
        assert!(
            plan.coordinator.selected().is_some(),
            "coordinator route failed: {}",
            plan.coordinator.problem()
        );
        for (role, outcome) in &plan.roles {
            assert!(
                outcome.selected().is_some(),
                "{role:?} route failed: {}",
                outcome.problem()
            );
        }
    }

    #[test]
    fn workflow_routes_are_deterministic_and_role_fit() {
        let available = installed(&["claude", "codex", "gemini"]);
        let first = resolve_workflow_auto(&available, &[]);
        let second = resolve_workflow_auto(&available, &[]);
        assert_eq!(first, second);
        let plan = first[0].selected().expect("plan routed");
        let run = first[1].selected().expect("run routed");
        let review = first[2].selected().expect("review routed");
        assert_eq!(
            (plan.agent_id.as_str(), plan.model.as_str()),
            ("claude", "")
        );
        assert_eq!((run.agent_id.as_str(), run.model.as_str()), ("codex", ""));
        assert_eq!(
            (review.agent_id.as_str(), review.model.as_str()),
            ("claude", "")
        );
    }

    #[test]
    fn role_only_resolution_matches_the_roles_inside_full_swarm_plan() {
        let available = installed(&["claude", "codex", "gemini"]);
        let full = resolve_swarm_auto(&available, &[]);
        let roles = resolve_swarm_auto_roles(&available, &[]);
        assert_eq!(roles, full.roles);
        assert_eq!(roles.len(), SWARM_ROLES.len());
    }

    #[test]
    fn swarm_routes_cover_catalog_and_prefer_independent_verifier() {
        let available = installed(&["claude", "codex", "gemini"]);
        let plan = resolve_swarm_auto(&available, &[]);
        let coordinator = plan.coordinator.selected().expect("coordinator routed");
        assert_eq!(coordinator.agent_id, "claude");
        let by_role: std::collections::HashMap<_, _> = plan
            .roles
            .iter()
            .map(|(role, outcome)| (*role, outcome.selected().expect("role routed")))
            .collect();
        assert_eq!(by_role[&SwarmRole::Planner].agent_id, "claude");
        assert_eq!(by_role[&SwarmRole::Implementer].agent_id, "codex");
        assert_eq!(by_role[&SwarmRole::Tester].agent_id, "codex");
        assert_eq!(by_role[&SwarmRole::Reviewer].agent_id, "claude");
        assert_eq!(by_role[&SwarmRole::Researcher].agent_id, "gemini");
        assert_eq!(by_role[&SwarmRole::Docs].agent_id, "claude");
        for (role, choice) in &by_role {
            assert_eq!(choice.model, "", "{role:?} must keep CLI default model");
        }
        // Verifier avoids the Implementer's harness (codex) when the alternative is confident.
        assert_eq!(by_role[&SwarmRole::Verifier].agent_id, "claude");
        assert_ne!(
            by_role[&SwarmRole::Verifier].agent_id,
            by_role[&SwarmRole::Implementer].agent_id
        );
    }

    #[test]
    fn user_model_profiles_can_opt_into_concrete_models() {
        let available = installed(&["claude", "codex"]);
        let overrides = vec![
            HarnessProfile {
                agent_id: "claude".into(),
                model: "".into(),
                scores: scores(0, 0, 0, 0, 0, 0, 0, 5),
                note: "user only wants Claude's fast default".into(),
                enabled: true,
            },
            HarnessProfile {
                agent_id: "codex".into(),
                model: "".into(),
                scores: CapabilityScores::default(),
                note: String::new(),
                enabled: false,
            },
            HarnessProfile {
                agent_id: "codex".into(),
                model: "gpt-5.4".into(),
                scores: scores(2, 5, 4, 2, 1, 1, 2, 3),
                note: "user actually has this Codex model".into(),
                enabled: true,
            },
            HarnessProfile {
                agent_id: "custom".into(),
                model: "custom-model".into(),
                scores: scores(5, 5, 5, 5, 5, 5, 5, 5),
                note: "custom".into(),
                enabled: true,
            },
        ];
        let available_with_custom = installed(&["claude", "codex", "custom"]);
        let outcome = select_best(
            &workflow_stage_requirement(0),
            &available_with_custom,
            &overrides,
        );
        let choice = outcome.selected().expect("custom profile selected");
        assert_eq!(choice.agent_id, "custom");
        assert_eq!(choice.model, "custom-model");

        let outcome = select_best(&workflow_stage_requirement(1), &available, &overrides);
        let choice = outcome
            .selected()
            .expect("user-defined codex model selected");
        assert_eq!(choice.agent_id, "codex");
        assert_eq!(choice.model, "gpt-5.4");
    }

    #[test]
    fn overrides_can_disable_builtin_profiles() {
        let available = installed(&["claude", "codex"]);
        let overrides = vec![HarnessProfile {
            agent_id: "codex".into(),
            model: "".into(),
            scores: CapabilityScores::default(),
            note: String::new(),
            enabled: false,
        }];
        let outcome = select_best(&workflow_stage_requirement(1), &available, &overrides);
        let choice = outcome.selected().expect("only claude remains");
        assert_eq!(choice.agent_id, "claude");
        assert_eq!(choice.model, "");
    }

    #[test]
    fn ties_and_missing_profiles_return_low_confidence_not_random() {
        let available = installed(&["codex"]);
        let overrides = vec![
            HarnessProfile {
                agent_id: "codex".into(),
                model: "".into(),
                scores: CapabilityScores::default(),
                note: String::new(),
                enabled: false,
            },
            HarnessProfile {
                agent_id: "codex".into(),
                model: "a".into(),
                scores: scores(5, 5, 5, 5, 5, 5, 5, 5),
                note: String::new(),
                enabled: true,
            },
            HarnessProfile {
                agent_id: "codex".into(),
                model: "b".into(),
                scores: scores(5, 5, 5, 5, 5, 5, 5, 5),
                note: String::new(),
                enabled: true,
            },
        ];
        let outcome = select_best(&workflow_stage_requirement(0), &available, &overrides);
        assert!(matches!(outcome, AutoRouteOutcome::LowConfidence { .. }));

        // Unknown agent has no profile.
        let unknown = installed(&["my-unprofiled-agent"]);
        let outcome = select_best(&workflow_stage_requirement(0), &unknown, &[]);
        assert!(matches!(outcome, AutoRouteOutcome::Unavailable { .. }));
    }
}
