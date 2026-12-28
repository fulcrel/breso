//! Composite Team tasks (Workflow + Swarm) rendered in the main stage and nested in Sidebar /
//! Mission Control. Team members are ordinary Breso tasks; context handoff uses structured
//! artifacts + workspace state rather than terminal history.

use crate::models::{AttentionKind, SessionDigest, SessionInfo, SessionStatus, UiLanguage};
use crate::team::{
    self, StageConfig, SwarmSetupMode, TeamKind, TeamMember, TeamQuestion, TeamRun, TeamStatus,
};
use crate::ui::icons::agent_logo;
use crate::ui::workspace::{ActiveModal, BresoWorkspace, WorkspaceViewMode};
use crate::ui::{palette, team_kind_colors, ThemeChrome};
use gpui::{
    div, prelude::*, px, AnyElement, Context, FontWeight, IntoElement, MouseButton, Window,
};
use std::time::Duration;

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

fn team_short_title(goal: &str) -> String {
    let collapsed = goal.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return "Team".to_string();
    }
    truncate_chars(&collapsed, 34)
}

fn lang_text(lang: UiLanguage, en: &'static str, zh: &'static str) -> &'static str {
    lang.t(en, zh)
}

fn team_status_label(status: TeamStatus, lang: UiLanguage) -> &'static str {
    match status {
        TeamStatus::Running => lang_text(lang, "Running", "运行中"),
        TeamStatus::Waiting => lang_text(lang, "Needs attention", "待处理"),
        TeamStatus::Completed => lang_text(lang, "Completed", "已完成"),
        TeamStatus::Failed => lang_text(lang, "Failed", "失败"),
        TeamStatus::Interrupted => lang_text(lang, "Stopped", "已停止"),
    }
}

fn session_status_label(status: &SessionStatus, lang: UiLanguage) -> &'static str {
    match status {
        SessionStatus::Starting => lang_text(lang, "Starting", "启动中"),
        SessionStatus::Running => lang_text(lang, "Running", "运行中"),
        SessionStatus::Idle => lang_text(lang, "Idle", "空闲"),
        SessionStatus::Attention => lang_text(lang, "Waiting", "待处理"),
        SessionStatus::Stopped => lang_text(lang, "Stopped", "已停止"),
        SessionStatus::Exited => lang_text(lang, "Exited", "已退出"),
    }
}

fn now_secs() -> u64 {
    crate::session_manager::now_epoch_ms() / 1000
}

impl BresoWorkspace {
    pub(crate) fn team_available_agent_ids(&self) -> Vec<String> {
        let detected: Vec<String> = self
            .env
            .detected_agents
            .iter()
            .filter(|d| d.available && d.id != "shell")
            .map(|d| d.id.clone())
            .collect();
        let probed = self
            .env
            .detected_agents
            .iter()
            .any(|d| d.id != "shell" && (d.available || d.resolved_path.is_some()));
        if probed && detected.is_empty() {
            return vec!["shell".to_string()];
        }
        team::available_agent_ids(&self.config.agents, &detected)
    }

    pub(crate) fn team_agent_name(&self, agent_id: &str) -> String {
        self.config
            .agents
            .iter()
            .find(|a| a.id == agent_id)
            .map(|a| a.name.clone())
            .unwrap_or_else(|| agent_id.to_string())
    }

    fn team_member_notice_name(member: &TeamMember) -> String {
        if member.role.eq_ignore_ascii_case("Coordinator") {
            "Coordinator".to_string()
        } else if !member.handle.trim().is_empty() {
            member.handle.clone()
        } else {
            member.role.clone()
        }
    }

    fn is_blocked_delivery_notice(notice: &str) -> bool {
        notice.starts_with("Agent is waiting for approval")
            || notice.starts_with("Agent has an open dialog")
    }

    /// Combines hook-reported approval Attention with a conservative bottom-of-screen prompt
    /// check for hookless agents (agy/Gemini/OpenCode). Tracks the last output timestamp so a
    /// resolved prompt doesn't stick as pending forever.
    fn member_approval_state(
        &self,
        member: &TeamMember,
        info: &SessionInfo,
        digest: Option<&SessionDigest>,
    ) -> (bool, u64) {
        let last_output = digest.and_then(|d| d.last_output_at_ms).unwrap_or(0);
        let kind = digest.and_then(|d| d.attention_kind);
        if kind == Some(AttentionKind::Approval) {
            return (true, last_output);
        }
        if !member.prompted {
            return (false, last_output);
        }
        if matches!(info.status, SessionStatus::Stopped | SessionStatus::Exited) {
            return (false, last_output);
        }
        let is_running = matches!(
            info.status,
            SessionStatus::Starting | SessionStatus::Running
        );
        if member.approval_pending {
            if is_running || last_output != member.approval_output_ms {
                return (false, last_output);
            }
            return (true, member.approval_output_ms);
        }
        if is_running || last_output == member.approval_output_ms || last_output == 0 {
            return (false, member.approval_output_ms);
        }
        let tail = self
            .sessions
            .get(&member.task_id)
            .map(|s| s.tail_plain_text(40))
            .unwrap_or_default();
        if team::looks_like_command_approval(&tail) {
            (true, last_output)
        } else {
            (false, last_output)
        }
    }

    fn open_team_detail(&mut self, team_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = ActiveModal::None;
        self.open_context_menu = None;
        self.peek_session_id = None;
        self.return_view = None;
        self.view_mode = WorkspaceViewMode::Terminal;
        self.active_session_id = Some(team_id.to_string());
        self.terminal_view
            .update(cx, |tv, cx| tv.set_session(None, cx));
        self.root_focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn submit_team_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kind) = self.new_task_team_kind else {
            return;
        };
        let Some(project_id) = (match &self.modal {
            ActiveModal::NewTask { project_id, .. } => Some(project_id.clone()),
            _ => None,
        }) else {
            return;
        };
        let goal = self.new_task_title_input.read(cx).text().trim().to_string();
        if goal.is_empty() {
            self.set_toast(self.t("Describe the goal first", "请先输入目标"), true, cx);
            return;
        }
        let Some(project) = self
            .config
            .projects
            .iter()
            .find(|p| p.id == project_id)
            .cloned()
        else {
            self.set_toast(self.t("Project no longer exists", "项目已不存在"), true, cx);
            return;
        };
        if project.target.is_ssh() {
            self.set_toast(
                self.t(
                    "Team tasks currently support local projects only",
                    "Team 任务目前仅支持本地项目",
                ),
                true,
                cx,
            );
            return;
        }
        let created_at = now_secs();
        let run_id = uuid::Uuid::new_v4().to_string();
        let short = team_short_title(&goal);

        match kind {
            TeamKind::Workflow => {
                let mut stages = Vec::with_capacity(team::STAGE_COUNT);
                if self.workflow_auto_route {
                    let available = self.team_available_agent_ids();
                    let outcomes = crate::routing::resolve_workflow_auto(
                        &available,
                        &self.config.auto_route_profiles,
                    );
                    for (i, outcome) in outcomes.iter().enumerate() {
                        let Some(choice) = outcome.selected() else {
                            let msg = format!(
                                "{} {}: {}. {}",
                                self.t(
                                    "Auto routing needs Manual input for",
                                    "自动匹配置信度不足，请切到 Manual："
                                ),
                                team::stage_label(i),
                                outcome.problem(),
                                self.t(
                                    "Switch to Manual or adjust auto_route_profiles in config.json.",
                                    "请切到人工选择，或在 config.json 中调整 auto_route_profiles。"
                                )
                            );
                            self.set_toast(msg, true, cx);
                            return;
                        };
                        stages.push(StageConfig {
                            agent_id: choice.agent_id.clone(),
                            model: choice.model.clone(),
                        });
                    }
                } else {
                    for i in 0..team::STAGE_COUNT {
                        let agent_id = self
                            .workflow_stage_agents
                            .get(i)
                            .cloned()
                            .unwrap_or_else(|| "claude".to_string());
                        let available = self.team_available_agent_ids();
                        if agent_id == "shell"
                            || !available
                                .iter()
                                .any(|id| id.eq_ignore_ascii_case(&agent_id))
                        {
                            self.set_toast(
                                self.t(
                                    "Pick an installed agent harness for every stage",
                                    "请为每个阶段选择已安装的 Agent",
                                ),
                                true,
                                cx,
                            );
                            return;
                        }
                        let model = self
                            .workflow_model_inputs
                            .get(i)
                            .map(|inp| inp.read(cx).text().trim().to_string())
                            .unwrap_or_default();
                        if !model.is_empty() && team::model_args(&agent_id, &model).is_empty() {
                            self.set_toast(
                                self.t(
                                    "Model name cannot contain spaces or start with '-'",
                                    "模型名不能包含空格或以 '-' 开头",
                                ),
                                true,
                                cx,
                            );
                            return;
                        }
                        stages.push(StageConfig { agent_id, model });
                    }
                }
                let first = stages[0].clone();
                let prompt = team::workflow_stage_prompt(&goal, 0, None, None);
                let extra_args = team::model_args(&first.agent_id, &first.model);
                let Some(sid) = self.create_task_session(
                    &project.id,
                    &first.agent_id,
                    crate::models::LaunchMode::Fresh,
                    Some(format!("{short} · Plan")),
                    None,
                    false,
                    extra_args,
                    false,
                    window,
                    cx,
                ) else {
                    return;
                };
                let mut run =
                    TeamRun::workflow(run_id.clone(), goal, project.id.clone(), created_at, stages);
                run.members.push(TeamMember {
                    task_id: sid.clone(),
                    role: team::stage_label(0).to_string(),
                    handle: team::stage_label(0).to_string(),
                    agent_id: first.agent_id.clone(),
                    model: first.model.clone(),
                    stage: Some(0),
                    prompted: false,
                    prompted_at_ms: 0,
                    started_after_prompt: false,
                    handoff_written: false,
                    worktree_branch: None,
                    approval_pending: false,
                    approval_output_ms: 0,
                    branch_merged: false,
                });
                team::write_brief(&run, &project.path);
                self.team_runs.insert(0, run);
                self.team_runs.truncate(40);
                team::save_runs(&self.team_runs);
                self.open_team_detail(&run_id, window, cx);
                self.schedule_team_prompt_injection(run_id, sid, prompt, cx);
                let msg = self
                    .t(
                        "Workflow started — Plan → Run → Review",
                        "Workflow 已启动：Plan → Run → Review",
                    )
                    .to_string();
                self.set_toast(msg, false, cx);
            }
            TeamKind::Swarm => {
                let (coordinator, model, role_configs) = match self.swarm_mode {
                    SwarmSetupMode::Auto => {
                        let available = self.team_available_agent_ids();
                        let plan = crate::routing::resolve_swarm_auto(
                            &available,
                            &self.config.auto_route_profiles,
                        );
                        let Some(coord_choice) = plan.coordinator.selected() else {
                            let msg = format!(
                                "{} Coordinator: {}. {}",
                                self.t(
                                    "Auto routing needs Manual input for",
                                    "自动匹配置信度不足，请切到 Manual："
                                ),
                                plan.coordinator.problem(),
                                self.t(
                                    "Switch to Manual or adjust auto_route_profiles in config.json.",
                                    "请切到人工选择，或在 config.json 中调整 auto_route_profiles。"
                                )
                            );
                            self.set_toast(msg, true, cx);
                            return;
                        };
                        let Some(role_configs) = self.resolve_swarm_auto_role_configs(cx) else {
                            return;
                        };
                        (
                            coord_choice.agent_id.clone(),
                            coord_choice.model.clone(),
                            role_configs,
                        )
                    }
                    SwarmSetupMode::CoordinatorOnly => {
                        let available = self.team_available_agent_ids();
                        let Some((coordinator, model)) =
                            self.validate_swarm_coordinator(&available, cx)
                        else {
                            return;
                        };
                        let Some(role_configs) = self.resolve_swarm_auto_role_configs(cx) else {
                            return;
                        };
                        (coordinator, model, role_configs)
                    }
                    SwarmSetupMode::Manual => {
                        let available = self.team_available_agent_ids();
                        let Some((coordinator, model)) =
                            self.validate_swarm_coordinator(&available, cx)
                        else {
                            return;
                        };
                        let Some(role_configs) = self.collect_swarm_manual_roles(&available, cx)
                        else {
                            return;
                        };
                        (coordinator, model, role_configs)
                    }
                };
                let prompt = team::swarm_coordinator_prompt(
                    &goal,
                    &project.id,
                    &run_id,
                    team::MAX_SWARM_WORKERS,
                    &role_configs,
                );
                let extra_args = team::model_args(&coordinator, &model);
                let Some(sid) = self.create_task_session(
                    &project.id,
                    &coordinator,
                    crate::models::LaunchMode::Fresh,
                    Some(format!("{short} · Coordinator")),
                    None,
                    false,
                    extra_args,
                    false,
                    window,
                    cx,
                ) else {
                    return;
                };
                let mut run = TeamRun::swarm(
                    run_id.clone(),
                    goal,
                    project.id.clone(),
                    created_at,
                    coordinator.clone(),
                    model.clone(),
                    role_configs,
                );
                run.members.push(TeamMember {
                    task_id: sid.clone(),
                    role: "Coordinator".to_string(),
                    handle: "@coordinator".to_string(),
                    agent_id: coordinator,
                    model,
                    stage: None,
                    prompted: false,
                    prompted_at_ms: 0,
                    started_after_prompt: false,
                    handoff_written: false,
                    worktree_branch: None,
                    approval_pending: false,
                    approval_output_ms: 0,
                    branch_merged: false,
                });
                team::write_brief(&run, &project.path);
                self.team_runs.insert(0, run);
                self.team_runs.truncate(40);
                team::save_runs(&self.team_runs);
                self.open_team_detail(&run_id, window, cx);
                self.schedule_team_prompt_injection(run_id, sid, prompt, cx);
                let msg = self
                    .t(
                        "Swarm started — Coordinator will assign Workers and a Verifier",
                        "Swarm 已启动：Coordinator 会自动分配 Worker 与 Verifier",
                    )
                    .to_string();
                self.set_toast(msg, false, cx);
            }
        }
    }

    fn validate_swarm_coordinator(
        &mut self,
        available: &[String],
        cx: &mut Context<Self>,
    ) -> Option<(String, String)> {
        let coordinator = self.swarm_lead_agent.clone();
        if coordinator.is_empty()
            || coordinator == "shell"
            || !available.iter().any(|a| a == &coordinator)
        {
            self.set_toast(
                self.t(
                    "Pick an installed harness for the Swarm Coordinator",
                    "请为 Swarm Coordinator 选择一个已安装的 Harness",
                ),
                true,
                cx,
            );
            return None;
        }
        let model = self.swarm_model_input.read(cx).text().trim().to_string();
        if !model.is_empty() && team::model_args(&coordinator, &model).is_empty() {
            self.set_toast(
                self.t(
                    "Model name cannot contain spaces or start with '-'",
                    "模型名不能包含空格或以 '-' 开头",
                ),
                true,
                cx,
            );
            return None;
        }
        Some((coordinator, model))
    }

    fn collect_swarm_manual_roles(
        &mut self,
        available: &[String],
        cx: &mut Context<Self>,
    ) -> Option<Vec<team::SwarmRoleConfig>> {
        let mut role_configs = Vec::with_capacity(team::SWARM_ROLES.len());
        for (idx, role) in team::SWARM_ROLES.iter().enumerate() {
            let agent_id = self.swarm_role_agents.get(idx).cloned().unwrap_or_default();
            if agent_id.is_empty()
                || agent_id == "shell"
                || !available.iter().any(|a| a == &agent_id)
            {
                let msg = format!(
                    "{} {}",
                    self.t(
                        "Pick an installed harness for role",
                        "请为角色选择已安装的 Harness：",
                    ),
                    role.label()
                );
                self.set_toast(msg, true, cx);
                return None;
            }
            let role_model = self
                .swarm_role_models
                .get(idx)
                .map(|inp| inp.read(cx).text().trim().to_string())
                .unwrap_or_default();
            if !role_model.is_empty() && team::model_args(&agent_id, &role_model).is_empty() {
                self.set_toast(
                    self.t(
                        "Model name cannot contain spaces or start with '-'",
                        "模型名不能包含空格或以 '-' 开头",
                    ),
                    true,
                    cx,
                );
                return None;
            }
            role_configs.push(team::SwarmRoleConfig {
                role: role.slug().to_string(),
                agent_id,
                model: role_model,
            });
        }
        Some(role_configs)
    }

    fn resolve_swarm_auto_role_configs(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<Vec<team::SwarmRoleConfig>> {
        let available = self.team_available_agent_ids();
        let outcomes =
            crate::routing::resolve_swarm_auto_roles(&available, &self.config.auto_route_profiles);
        let mut role_configs = Vec::with_capacity(team::SWARM_ROLES.len());
        for (role, outcome) in &outcomes {
            let Some(choice) = outcome.selected() else {
                let msg = format!(
                    "{} {}: {}. {}",
                    self.t(
                        "Auto routing needs Manual input for",
                        "自动匹配置信度不足，请切到 Manual："
                    ),
                    role.label(),
                    outcome.problem(),
                    self.t(
                        "Switch to Manual or adjust auto_route_profiles in config.json.",
                        "请切到人工选择，或在 config.json 中调整 auto_route_profiles。"
                    )
                );
                self.set_toast(msg, true, cx);
                return None;
            };
            role_configs.push(team::SwarmRoleConfig {
                role: role.slug().to_string(),
                agent_id: choice.agent_id.clone(),
                model: choice.model.clone(),
            });
        }
        Some(role_configs)
    }

    fn persist_team_defaults(&mut self, success: String, cx: &mut Context<Self>) {
        match crate::config_store::save_config(&self.config) {
            Ok(()) => self.set_toast(success, false, cx),
            Err(e) => {
                let msg = format!("{} {e}", self.t("Failed saving config:", "保存配置失败："));
                self.set_toast(msg, true, cx);
            }
        }
    }

    pub(crate) fn save_workflow_defaults(&mut self, cx: &mut Context<Self>) {
        if self.workflow_auto_route {
            self.config.workflow_defaults = team::WorkflowDefaults::default();
        } else {
            let available = self.team_available_agent_ids();
            let mut stages = Vec::with_capacity(team::STAGE_COUNT);
            for i in 0..team::STAGE_COUNT {
                let agent_id = self
                    .workflow_stage_agents
                    .get(i)
                    .cloned()
                    .unwrap_or_default();
                if agent_id.is_empty()
                    || agent_id == "shell"
                    || !available.iter().any(|a| a == &agent_id)
                {
                    self.set_toast(
                        self.t(
                            "Pick an installed agent harness for every stage",
                            "请为每个阶段选择已安装的 Agent",
                        ),
                        true,
                        cx,
                    );
                    return;
                }
                let model = self
                    .workflow_model_inputs
                    .get(i)
                    .map(|inp| inp.read(cx).text().trim().to_string())
                    .unwrap_or_default();
                if !model.is_empty() && team::model_args(&agent_id, &model).is_empty() {
                    self.set_toast(
                        self.t(
                            "Model name cannot contain spaces or start with '-'",
                            "模型名不能包含空格或以 '-' 开头",
                        ),
                        true,
                        cx,
                    );
                    return;
                }
                stages.push(StageConfig { agent_id, model });
            }
            self.config.workflow_defaults = team::WorkflowDefaults {
                manual: true,
                stages,
            };
        }
        let msg = self
            .t("Workflow default saved", "Workflow 默认配置已保存")
            .to_string();
        self.persist_team_defaults(msg, cx);
    }

    pub(crate) fn save_swarm_defaults(&mut self, cx: &mut Context<Self>) {
        match self.swarm_mode {
            SwarmSetupMode::Auto => {
                self.config.swarm_defaults = team::SwarmDefaults::default();
            }
            SwarmSetupMode::CoordinatorOnly => {
                let available = self.team_available_agent_ids();
                let Some((coordinator_agent, coordinator_model)) =
                    self.validate_swarm_coordinator(&available, cx)
                else {
                    return;
                };
                self.config.swarm_defaults = team::SwarmDefaults {
                    mode: SwarmSetupMode::CoordinatorOnly,
                    coordinator_agent,
                    coordinator_model,
                    role_configs: Vec::new(),
                };
            }
            SwarmSetupMode::Manual => {
                let available = self.team_available_agent_ids();
                let Some((coordinator_agent, coordinator_model)) =
                    self.validate_swarm_coordinator(&available, cx)
                else {
                    return;
                };
                let Some(role_configs) = self.collect_swarm_manual_roles(&available, cx) else {
                    return;
                };
                self.config.swarm_defaults = team::SwarmDefaults {
                    mode: SwarmSetupMode::Manual,
                    coordinator_agent,
                    coordinator_model,
                    role_configs,
                };
            }
        }
        let msg = self
            .t("Swarm default saved", "Swarm 默认配置已保存")
            .to_string();
        self.persist_team_defaults(msg, cx);
    }

    pub(crate) fn reset_workflow_default_to_auto(&mut self, cx: &mut Context<Self>) {
        self.config.workflow_defaults = team::WorkflowDefaults::default();
        self.workflow_auto_route = true;
        let available = self.team_available_agent_ids();
        self.workflow_stage_agents = team::default_stage_agents(&available);
        self.workflow_picker_stage = None;
        self.workflow_model_picker = None;
        for input in &self.workflow_model_inputs {
            input.update(cx, |inp, cx| inp.clear(cx));
        }
        let msg = self
            .t(
                "Workflow default reset to Auto",
                "Workflow 默认配置已重置为 Auto",
            )
            .to_string();
        self.persist_team_defaults(msg, cx);
    }

    pub(crate) fn reset_swarm_default_to_auto(&mut self, cx: &mut Context<Self>) {
        self.config.swarm_defaults = team::SwarmDefaults::default();
        self.swarm_mode = SwarmSetupMode::Auto;
        self.swarm_lead_agent.clear();
        self.swarm_role_agents = vec![String::new(); team::SWARM_ROLES.len()];
        self.swarm_role_picker = None;
        self.swarm_role_model_picker = None;
        self.swarm_agent_picker = false;
        self.swarm_model_picker = false;
        for input in &self.swarm_role_models {
            input.update(cx, |inp, cx| inp.clear(cx));
        }
        self.swarm_model_input.update(cx, |inp, cx| inp.clear(cx));
        let msg = self
            .t("Swarm default reset to Auto", "Swarm 默认配置已重置为 Auto")
            .to_string();
        self.persist_team_defaults(msg, cx);
    }

    /// Delivers a Team member prompt once and persists `prompted` on the member so completion
    /// detection never mistakes the startup screen for a finished turn. Real TUIs (Claude Code,
    /// Antigravity, etc.) often treat a single `text + CR` chunk as paste without submitting, or
    /// swallow input during a startup banner; we wait for readiness, send body and Enter
    /// separately, verify the body appeared, and retry submit/resend when needed.
    pub(crate) fn schedule_team_prompt_injection(
        &mut self,
        team_id: String,
        task_id: String,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        if prompt.trim().is_empty() {
            return;
        }
        let prompt = prompt.trim().replace(['\r', '\n'], " ");
        let sessions = std::sync::Arc::clone(&self.sessions);
        let lane = self
            .followup_lanes
            .entry(task_id.clone())
            .or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(())))
            .clone();
        cx.spawn(async move |weak, cx| {
            let _lane_guard = lane.lock().await;
            let start = crate::session_manager::now_epoch_ms();
            let mut dispatcher = crate::core::launch::PromptDispatcher::new(
                start,
                crate::core::launch::PROMPT_TIMEOUT_MS,
            );
            let ready = loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let Some(sess) = sessions.get(&task_id) else {
                    return;
                };
                let info = sess.info_snapshot();
                let digest = sess.digest();
                let now = crate::session_manager::now_epoch_ms();
                match dispatcher.on_observe(&info, &digest, now) {
                    crate::core::launch::PromptGate::Wait => continue,
                    crate::core::launch::PromptGate::Send
                    | crate::core::launch::PromptGate::AlreadySent => break true,
                    crate::core::launch::PromptGate::Timeout => {
                        if sess.is_live() && info.status != SessionStatus::Starting {
                            break true;
                        }
                        log::warn!("Team prompt injection timed out for {task_id}");
                        break false;
                    }
                }
            };
            if !ready {
                return;
            }
            // Give startup banners (e.g. agy intro overlay) time to settle before typing.
            cx.background_executor()
                .timer(Duration::from_millis(900))
                .await;
            let Some(sess) = sessions.get(&task_id) else {
                return;
            };
            if !sess.is_live() {
                return;
            }
            let prefix: String = prompt.chars().take(24).collect();
            let mut outcome = crate::core::launch::FollowUpDeliveryOutcome::Unconfirmed;
            'attempts: for attempt in 0..4 {
                let Some(sess) = sessions.get(&task_id) else {
                    return;
                };
                if !sess.is_live() {
                    outcome = crate::core::launch::FollowUpDeliveryOutcome::NotLive;
                    break;
                }
                if attempt > 0 {
                    cx.background_executor()
                        .timer(Duration::from_millis(700))
                        .await;
                }
                // Dismiss startup overlays such as Antigravity's "esc to dismiss" banner; the
                // banner can appear slightly after the first quiet period, so re-check per attempt.
                for _ in 0..3 {
                    let Some(sess) = sessions.get(&task_id) else {
                        return;
                    };
                    if !sess.is_live() {
                        break;
                    }
                    if !sess
                        .tail_plain_text(80)
                        .to_lowercase()
                        .contains("esc to dismiss")
                    {
                        break;
                    }
                    let _ =
                        sess.write_input(b"\x1b", crate::session_manager::InputOrigin::Automation);
                    cx.background_executor()
                        .timer(Duration::from_millis(400))
                        .await;
                }
                let Some(sess) = sessions.get(&task_id) else {
                    return;
                };
                if !sess.is_live() {
                    outcome = crate::core::launch::FollowUpDeliveryOutcome::NotLive;
                    break;
                }
                let info = sess.info_snapshot();
                let digest = sess.digest();
                if let Some(blocker) = crate::core::launch::prompt_blocker(
                    &info.status,
                    digest.attention_kind,
                    &sess.tail_plain_text(40),
                ) {
                    outcome = crate::core::launch::FollowUpDeliveryOutcome::blocker(blocker);
                    break;
                }
                let prior_status = info.status;
                let prior_since = digest.status_since_ms;
                if sess
                    .write_input(
                        prompt.as_bytes(),
                        crate::session_manager::InputOrigin::Automation,
                    )
                    .is_err()
                {
                    break;
                }
                // Let TUI paste handling finish before pressing Enter; some TUIs (Codex) drop an
                // Enter that arrives inside the paste burst, leaving the prompt as an unsubmitted
                // draft in the composer.
                cx.background_executor()
                    .timer(Duration::from_millis(600))
                    .await;
                let mut submitted = false;
                for enter_try in 0..8 {
                    let Some(sess) = sessions.get(&task_id) else {
                        return;
                    };
                    if !sess.is_live() {
                        outcome = crate::core::launch::FollowUpDeliveryOutcome::NotLive;
                        break;
                    }
                    if enter_try > 0 {
                        cx.background_executor()
                            .timer(Duration::from_millis(500))
                            .await;
                    }
                    let Some(sess) = sessions.get(&task_id) else {
                        return;
                    };
                    let info = sess.info_snapshot();
                    let digest = sess.digest();
                    if matches!(
                        info.status,
                        SessionStatus::Stopped | SessionStatus::Exited
                    ) {
                        break;
                    }
                    let tail = sess.tail_plain_text(40);
                    if let Some(blocker) = crate::core::launch::prompt_blocker(
                        &info.status,
                        digest.attention_kind,
                        &tail,
                    ) {
                        outcome = crate::core::launch::FollowUpDeliveryOutcome::blocker(blocker);
                        break 'attempts;
                    }
                    // Never blind-Enter once our draft is gone: the dialogue or editor may have
                    // changed and Enter could answer an overlay instead of submitting our prompt.
                    if enter_try > 0 && !tail.contains(&prefix) {
                        break;
                    }
                    let _ =
                        sess.write_input(b"\r", crate::session_manager::InputOrigin::Automation);
                    cx.background_executor()
                        .timer(Duration::from_millis(450))
                        .await;
                    let Some(sess) = sessions.get(&task_id) else {
                        return;
                    };
                    let info = sess.info_snapshot();
                    let digest = sess.digest();
                    if crate::core::launch::follow_up_submission_confirmed(
                        &prior_status,
                        prior_since,
                        &info.status,
                        digest.status_since_ms,
                    ) {
                        submitted = true;
                        break;
                    }
                    if matches!(
                        info.status,
                        SessionStatus::Stopped | SessionStatus::Exited
                    ) {
                        break;
                    }
                    let tail = sess.tail_plain_text(40);
                    if let Some(blocker) = crate::core::launch::prompt_blocker(
                        &info.status,
                        digest.attention_kind,
                        &tail,
                    ) {
                        outcome = crate::core::launch::FollowUpDeliveryOutcome::blocker(blocker);
                        break 'attempts;
                    }
                    if !tail.contains(&prefix) {
                        break;
                    }
                }
                if submitted {
                    outcome = crate::core::launch::FollowUpDeliveryOutcome::Submitted;
                    break;
                }
                let Some(sess) = sessions.get(&task_id) else {
                    return;
                };
                // Body is in the composer but never submitted — do not paste it again on top
                // of itself; report failure so the user can open the terminal or Retry.
                if sess.tail_plain_text(160).contains(&prefix) {
                    break;
                }
            }
            let delivered_at = crate::session_manager::now_epoch_ms();
            let _ = weak.update(cx, |this, cx| {
                if let Some(run) = this.team_runs.iter_mut().find(|r| r.id == team_id) {
                    if let Some(member) = run.member_by_task_mut(&task_id) {
                        member.prompted = true;
                        member.prompted_at_ms = delivered_at;
                        member.started_after_prompt = false;
                    }
                    match outcome {
                        crate::core::launch::FollowUpDeliveryOutcome::Submitted => {}
                        crate::core::launch::FollowUpDeliveryOutcome::BlockedApproval
                        | crate::core::launch::FollowUpDeliveryOutcome::BlockedDialog => {
                            run.status = TeamStatus::Waiting;
                            run.awaiting_confirmation = false;
                            let notice = if outcome
                                == crate::core::launch::FollowUpDeliveryOutcome::BlockedApproval
                            {
                                "Agent is waiting for approval — open the terminal to respond"
                            } else {
                                "Agent has an open dialog — open the terminal to respond"
                            };
                            run.notice = Some(notice.to_string());
                            log::warn!("Team prompt blocked for {task_id}: {notice}");
                        }
                        crate::core::launch::FollowUpDeliveryOutcome::NotLive => {
                            run.status = TeamStatus::Waiting;
                            run.awaiting_confirmation = false;
                            run.notice =
                                Some("Session is not running — Retry to continue".to_string());
                        }
                        crate::core::launch::FollowUpDeliveryOutcome::Unconfirmed => {
                            run.status = TeamStatus::Waiting;
                            run.awaiting_confirmation = false;
                            run.notice = Some(
                                "Could not confirm prompt delivery — open the member terminal or Retry"
                                    .to_string(),
                            );
                            log::warn!("Team prompt delivery not confirmed for {task_id}");
                        }
                    }
                }
                team::save_runs(&this.team_runs);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn stop_team_run(&mut self, team_id: &str, cx: &mut Context<Self>) {
        let task_ids = {
            let Some(run) = self.team_runs.iter_mut().find(|r| r.id == team_id) else {
                return;
            };
            if !run.status.is_active() {
                return;
            }
            run.status = TeamStatus::Interrupted;
            run.awaiting_confirmation = false;
            run.pending_question = None;
            run.resume_pending = false;
            run.notice = Some("Stopped by user".to_string());
            for member in &mut run.members {
                member.approval_pending = false;
            }
            run.record_board("Breso", "system", "Team stopped by user", None, now_secs());
            run.members
                .iter()
                .map(|m| m.task_id.clone())
                .collect::<Vec<_>>()
        };
        for sid in task_ids {
            if let Some(sess) = self.sessions.get(&sid) {
                sess.terminate_process_async();
            }
        }
        team::save_runs(&self.team_runs);
        let msg = self.t("Team stopped", "团队已停止").to_string();
        self.set_toast(msg, false, cx);
        cx.notify();
    }

    pub(crate) fn tick_team_runs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.startup_resume_ids.is_empty() {
            let ids = std::mem::take(&mut self.startup_resume_ids);
            let mut resumed = 0usize;
            for tid in ids {
                let needs_resume = self.team_runs.iter().any(|r| {
                    r.id == tid && r.resume_pending && r.status == TeamStatus::Interrupted
                });
                if needs_resume {
                    self.retry_team_run_inner(&tid, false, window, cx);
                    resumed += 1;
                }
            }
            if resumed > 0 {
                let msg = if self.config.language.is_zh() {
                    format!("正在恢复 {resumed} 个重启前未完成的 Team")
                } else {
                    format!("Resuming {resumed} team(s) interrupted by restart")
                };
                self.set_toast(msg, false, cx);
            }
        }
        let mut dirty = false;
        let mut fp = String::new();
        let mut approval_reminders: Vec<(String, Vec<String>)> = Vec::new();
        for run in &self.team_runs {
            fp.push_str(&format!(
                "{}:{:?}:{}:{}:{};",
                run.id,
                run.status,
                run.notice.as_deref().unwrap_or(""),
                run.board.len(),
                run.awaiting_confirmation as u8
            ));
            for m in &run.members {
                let st = self
                    .session_info_by_id(&m.task_id)
                    .map(|i| format!("{:?}", i.status))
                    .unwrap_or_default();
                fp.push_str(&format!(
                    "{}:{}:{}:{}:{}:{};",
                    m.task_id,
                    m.prompted,
                    m.started_after_prompt,
                    m.handoff_written,
                    m.approval_pending,
                    st
                ));
            }
        }
        if fp != self.team_ui_fingerprint {
            self.team_ui_fingerprint = fp;
            dirty = true;
        }
        let active_is_team = self
            .active_session_id
            .as_deref()
            .is_some_and(|sid| self.team_runs.iter().any(|r| r.id == sid));
        let mut idx = 0;
        while idx < self.team_runs.len() {
            let run = self.team_runs[idx].clone();
            let before_attention = (run.status, run.notice.clone(), run.awaiting_confirmation);
            if !run.status.is_active() {
                idx += 1;
                continue;
            }
            if let Some(question) = run.pending_question.as_ref() {
                let notice = team::question_notice(question);
                if self.team_runs[idx].status != TeamStatus::Waiting
                    || self.team_runs[idx].awaiting_confirmation
                    || self.team_runs[idx].notice.as_deref() != Some(notice.as_str())
                {
                    self.team_runs[idx].status = TeamStatus::Waiting;
                    self.team_runs[idx].awaiting_confirmation = false;
                    self.team_runs[idx].notice = Some(notice);
                    dirty = true;
                }
                idx += 1;
                continue;
            }
            match run.kind {
                TeamKind::Workflow => {
                    let stage_idx = run.current_stage;
                    let Some(member) = run.stage_member(stage_idx).cloned() else {
                        self.team_runs[idx].status = TeamStatus::Failed;
                        self.team_runs[idx].notice =
                            Some("Workflow stage task is missing".to_string());
                        dirty = true;
                        idx += 1;
                        continue;
                    };
                    let Some(info) = self.session_info_by_id(&member.task_id) else {
                        self.team_runs[idx].status = TeamStatus::Failed;
                        self.team_runs[idx].notice =
                            Some("Workflow stage session is not available".to_string());
                        dirty = true;
                        idx += 1;
                        continue;
                    };
                    let digest = self.sessions.get(&member.task_id).map(|s| s.digest());
                    let attention_kind = digest.as_ref().and_then(|d| d.attention_kind);
                    let status_since_ms = digest.as_ref().map(|d| d.status_since_ms).unwrap_or(0);
                    if !member.prompted {
                        if matches!(info.status, SessionStatus::Stopped | SessionStatus::Exited) {
                            self.team_runs[idx].status = TeamStatus::Failed;
                            self.team_runs[idx].notice = Some(format!(
                                "{} stage exited before receiving its prompt",
                                team::stage_label(stage_idx)
                            ));
                            dirty = true;
                        }
                        idx += 1;
                        continue;
                    }
                    let (approval_now, approval_out) =
                        self.member_approval_state(&member, &info, digest.as_ref());
                    if member.approval_pending != approval_now
                        || member.approval_output_ms != approval_out
                    {
                        if let Some(m) = self.team_runs[idx].stage_member_mut(stage_idx) {
                            m.approval_pending = approval_now;
                            m.approval_output_ms = approval_out;
                        }
                        dirty = true;
                    }
                    if approval_now {
                        let notice = format!(
                            "{} needs approval to run a command",
                            team::stage_label(stage_idx)
                        );
                        if self.team_runs[idx].status != TeamStatus::Waiting
                            || self.team_runs[idx].notice.as_deref() != Some(notice.as_str())
                            || self.team_runs[idx].awaiting_confirmation
                        {
                            self.team_runs[idx].status = TeamStatus::Waiting;
                            self.team_runs[idx].awaiting_confirmation = false;
                            self.team_runs[idx].notice = Some(notice);
                            self.team_runs[idx].acknowledged = false;
                            dirty = true;
                        }
                        approval_reminders.retain(|(id, _)| id != &run.id);
                        approval_reminders.push((
                            run.id.clone(),
                            vec![team::stage_label(stage_idx).to_string()],
                        ));
                        idx += 1;
                        continue;
                    }
                    match info.status {
                        SessionStatus::Starting | SessionStatus::Running => {
                            let mut changed = self.team_runs[idx].status != TeamStatus::Running
                                || self.team_runs[idx].notice.is_some()
                                || self.team_runs[idx].awaiting_confirmation;
                            if !member.started_after_prompt {
                                if let Some(m) = self.team_runs[idx].stage_member_mut(stage_idx) {
                                    m.started_after_prompt = true;
                                }
                                changed = true;
                            }
                            if changed {
                                self.team_runs[idx].status = TeamStatus::Running;
                                self.team_runs[idx].notice = None;
                                self.team_runs[idx].awaiting_confirmation = false;
                                dirty = true;
                            }
                        }
                        SessionStatus::Idle => {
                            // Idle after prompt delivery is NOT active work: the TUI may still
                            // be sitting at its prompt with an unsubmitted draft. If it already
                            // worked after the prompt, Idle means the turn returned quietly
                            // without a done hook — ask for confirmation instead of hanging.
                            let keep_blocked = !member.started_after_prompt
                                && self.team_runs[idx]
                                    .notice
                                    .as_deref()
                                    .is_some_and(Self::is_blocked_delivery_notice);
                            if !keep_blocked {
                                let (notice, awaiting) = if member.started_after_prompt {
                                    (
                                        format!(
                                            "{} returned to idle — confirm to continue",
                                            team::stage_label(stage_idx)
                                        ),
                                        true,
                                    )
                                } else {
                                    (
                                        format!(
                                            "{} is idle — prompt may not be submitted. Open the stage and press Enter",
                                            team::stage_label(stage_idx)
                                        ),
                                        false,
                                    )
                                };
                                if self.team_runs[idx].status != TeamStatus::Waiting
                                    || self.team_runs[idx].awaiting_confirmation != awaiting
                                    || self.team_runs[idx].notice.as_deref()
                                        != Some(notice.as_str())
                                {
                                    self.team_runs[idx].status = TeamStatus::Waiting;
                                    self.team_runs[idx].awaiting_confirmation = awaiting;
                                    self.team_runs[idx].notice = Some(notice);
                                    dirty = true;
                                }
                            }
                        }
                        SessionStatus::Attention => {
                            let fresh_attention = team::attention_is_fresh(
                                member.started_after_prompt,
                                status_since_ms,
                                member.prompted_at_ms,
                            );
                            if fresh_attention && !member.started_after_prompt {
                                if let Some(m) = self.team_runs[idx].stage_member_mut(stage_idx) {
                                    m.started_after_prompt = true;
                                }
                                dirty = true;
                            }
                            if attention_kind == Some(AttentionKind::Approval) {
                                let notice =
                                    format!("{} needs approval", team::stage_label(stage_idx));
                                if self.team_runs[idx].status != TeamStatus::Waiting
                                    || self.team_runs[idx].notice.as_deref()
                                        != Some(notice.as_str())
                                    || self.team_runs[idx].awaiting_confirmation
                                {
                                    self.team_runs[idx].status = TeamStatus::Waiting;
                                    self.team_runs[idx].awaiting_confirmation = false;
                                    self.team_runs[idx].notice = Some(notice);
                                    dirty = true;
                                }
                            } else if !fresh_attention {
                                // Still the stale pre-prompt startup Attention state.
                            } else if attention_kind == Some(AttentionKind::TurnFinished) {
                                self.advance_workflow_stage(&run.id, &member.task_id, window, cx);
                                dirty = true;
                            } else {
                                // Heuristic silence is not confirmed completion: require user confirmation.
                                let notice = format!(
                                    "{} looks finished — confirm to continue",
                                    team::stage_label(stage_idx)
                                );
                                if self.team_runs[idx].status != TeamStatus::Waiting
                                    || !self.team_runs[idx].awaiting_confirmation
                                    || self.team_runs[idx].notice.as_deref()
                                        != Some(notice.as_str())
                                {
                                    self.team_runs[idx].status = TeamStatus::Waiting;
                                    self.team_runs[idx].awaiting_confirmation = true;
                                    self.team_runs[idx].notice = Some(notice);
                                    dirty = true;
                                }
                            }
                        }
                        SessionStatus::Stopped | SessionStatus::Exited => {
                            self.team_runs[idx].status = TeamStatus::Failed;
                            self.team_runs[idx].awaiting_confirmation = false;
                            self.team_runs[idx].notice = Some(format!(
                                "{} stage exited before completing",
                                team::stage_label(stage_idx)
                            ));
                            dirty = true;
                        }
                    }
                }
                TeamKind::Swarm => {
                    let Some(coord) = run.coordinator().cloned() else {
                        self.team_runs[idx].status = TeamStatus::Failed;
                        self.team_runs[idx].notice =
                            Some("Swarm has no Coordinator task".to_string());
                        dirty = true;
                        idx += 1;
                        continue;
                    };
                    let Some(coord_info) = self.session_info_by_id(&coord.task_id) else {
                        self.team_runs[idx].status = TeamStatus::Interrupted;
                        self.team_runs[idx].notice =
                            Some("Coordinator session is not loaded".to_string());
                        dirty = true;
                        idx += 1;
                        continue;
                    };
                    let coord_digest = self.sessions.get(&coord.task_id).map(|s| s.digest());
                    let coord_attention = coord_digest.as_ref().and_then(|d| d.attention_kind);
                    let coord_status_since_ms = coord_digest
                        .as_ref()
                        .map(|d| d.status_since_ms)
                        .unwrap_or(0);
                    if !coord.prompted {
                        if matches!(
                            coord_info.status,
                            SessionStatus::Stopped | SessionStatus::Exited
                        ) {
                            self.team_runs[idx].status = TeamStatus::Failed;
                            self.team_runs[idx].notice =
                                Some("Coordinator exited before receiving its prompt".to_string());
                            dirty = true;
                        }
                        idx += 1;
                        continue;
                    }
                    let any_member_running = run.worker_members().iter().any(|m| {
                        self.session_info_by_id(&m.task_id).is_some_and(|info| {
                            matches!(
                                info.status,
                                SessionStatus::Starting | SessionStatus::Running
                            )
                        })
                    });
                    let mut approvals: Vec<String> = Vec::new();
                    let mut approval_updates: Vec<(String, bool, u64)> = Vec::new();
                    for m in &run.members {
                        let (ap, out) = match self.session_info_by_id(&m.task_id) {
                            Some(info) => {
                                let digest = self.sessions.get(&m.task_id).map(|s| s.digest());
                                self.member_approval_state(m, &info, digest.as_ref())
                            }
                            None => (false, m.approval_output_ms),
                        };
                        if m.approval_pending != ap || m.approval_output_ms != out {
                            approval_updates.push((m.task_id.clone(), ap, out));
                            dirty = true;
                        }
                        if ap {
                            approvals.push(Self::team_member_notice_name(m));
                        }
                    }
                    if !approval_updates.is_empty() {
                        if let Some(run_mut) = self.team_runs.get_mut(idx) {
                            for (task_id, ap, out) in &approval_updates {
                                if let Some(m) = run_mut.member_by_task_mut(task_id) {
                                    m.approval_pending = *ap;
                                    m.approval_output_ms = *out;
                                }
                            }
                        }
                    }
                    // Track whether each Worker/Verifier actually started working after its
                    // prompt, and surface members that are still sitting Idle with an
                    // unsubmitted prompt instead of silently treating the Team as running.
                    let now_ms = crate::session_manager::now_epoch_ms();
                    let mut worker_started_updates: Vec<String> = Vec::new();
                    let mut idle_unsubmitted: Vec<String> = Vec::new();
                    for m in run.worker_members() {
                        let Some(info) = self.session_info_by_id(&m.task_id) else {
                            continue;
                        };
                        match info.status {
                            SessionStatus::Starting
                            | SessionStatus::Running
                            | SessionStatus::Attention => {
                                if m.prompted && !m.started_after_prompt {
                                    worker_started_updates.push(m.task_id.clone());
                                }
                            }
                            SessionStatus::Idle
                                if m.prompted
                                    && !m.started_after_prompt
                                    && m.prompted_at_ms > 0
                                    && now_ms.saturating_sub(m.prompted_at_ms) >= 3000 =>
                            {
                                idle_unsubmitted.push(Self::team_member_notice_name(m));
                            }
                            _ => {}
                        }
                    }
                    if !worker_started_updates.is_empty() {
                        if let Some(run_mut) = self.team_runs.get_mut(idx) {
                            for task_id in &worker_started_updates {
                                if let Some(m) = run_mut.member_by_task_mut(task_id) {
                                    m.started_after_prompt = true;
                                }
                            }
                        }
                        dirty = true;
                    }
                    if !approvals.is_empty() {
                        let notice = if approvals.len() == 1 {
                            format!("{} needs approval to run a command", approvals[0])
                        } else {
                            format!("{} need approval to run a command", approvals.join(", "))
                        };
                        if self.team_runs[idx].status != TeamStatus::Waiting
                            || self.team_runs[idx].notice.as_deref() != Some(notice.as_str())
                            || self.team_runs[idx].awaiting_confirmation
                        {
                            self.team_runs[idx].status = TeamStatus::Waiting;
                            self.team_runs[idx].awaiting_confirmation = false;
                            self.team_runs[idx].notice = Some(notice);
                            self.team_runs[idx].acknowledged = false;
                            dirty = true;
                        }
                        approval_reminders.retain(|(id, _)| id != &run.id);
                        approval_reminders.push((run.id.clone(), approvals));
                        idx += 1;
                        continue;
                    }
                    let coord_status = coord_info.status.clone();
                    let coord_turn_ready = coord_status == SessionStatus::Attention
                        || (coord_status == SessionStatus::Idle && coord.started_after_prompt);
                    match coord_status {
                        SessionStatus::Starting | SessionStatus::Running => {
                            let mut changed = self.team_runs[idx].status != TeamStatus::Running
                                || self.team_runs[idx].notice.is_some();
                            if !coord.started_after_prompt {
                                if let Some(m) = self.team_runs[idx].coordinator_mut() {
                                    m.started_after_prompt = true;
                                }
                                changed = true;
                            }
                            if !idle_unsubmitted.is_empty() {
                                let notice = format!(
                                    "{} idle — prompt was not submitted. Open the member or send a message",
                                    idle_unsubmitted.join(", ")
                                );
                                if self.team_runs[idx].status != TeamStatus::Waiting
                                    || self.team_runs[idx].notice.as_deref()
                                        != Some(notice.as_str())
                                {
                                    self.team_runs[idx].status = TeamStatus::Waiting;
                                    self.team_runs[idx].awaiting_confirmation = false;
                                    self.team_runs[idx].notice = Some(notice);
                                    dirty = true;
                                }
                            } else if changed {
                                self.team_runs[idx].status = TeamStatus::Running;
                                self.team_runs[idx].notice = None;
                                dirty = true;
                            }
                        }
                        SessionStatus::Stopped | SessionStatus::Exited => {
                            self.team_runs[idx].status = TeamStatus::Failed;
                            self.team_runs[idx].notice = Some("Coordinator exited".to_string());
                            dirty = true;
                        }
                        _ if coord_turn_ready => {
                            let (decision_kind, fresh_attention) =
                                if coord_status == SessionStatus::Idle {
                                    (None, true)
                                } else {
                                    (
                                        coord_attention,
                                        team::attention_is_fresh(
                                            coord.started_after_prompt,
                                            coord_status_since_ms,
                                            coord.prompted_at_ms,
                                        ),
                                    )
                                };
                            if fresh_attention && !coord.started_after_prompt {
                                if let Some(m) = self.team_runs[idx].coordinator_mut() {
                                    m.started_after_prompt = true;
                                }
                                dirty = true;
                            }
                            let outcome = team::classify_swarm_attention(
                                decision_kind,
                                fresh_attention,
                                any_member_running,
                                run.worker_members().len(),
                            );
                            if !idle_unsubmitted.is_empty()
                                && !matches!(
                                    outcome,
                                    team::SwarmAttentionOutcome::NeedsApproval
                                        | team::SwarmAttentionOutcome::IgnoreStale
                                )
                            {
                                let notice = format!(
                                    "{} idle — prompt was not submitted. Open the member or send a message",
                                    idle_unsubmitted.join(", ")
                                );
                                if self.team_runs[idx].status != TeamStatus::Waiting
                                    || self.team_runs[idx].notice.as_deref()
                                        != Some(notice.as_str())
                                {
                                    self.team_runs[idx].status = TeamStatus::Waiting;
                                    self.team_runs[idx].awaiting_confirmation = false;
                                    self.team_runs[idx].notice = Some(notice);
                                    dirty = true;
                                }
                            } else {
                                match outcome {
                                    team::SwarmAttentionOutcome::NeedsApproval => {
                                        let notice = "Coordinator needs approval to run a command"
                                            .to_string();
                                        if self.team_runs[idx].status != TeamStatus::Waiting
                                            || self.team_runs[idx].notice.as_deref()
                                                != Some(notice.as_str())
                                        {
                                            self.team_runs[idx].status = TeamStatus::Waiting;
                                            self.team_runs[idx].notice = Some(notice);
                                            dirty = true;
                                        }
                                    }
                                    team::SwarmAttentionOutcome::IgnoreStale => {}
                                    team::SwarmAttentionOutcome::WorkersStillRunning => {
                                        if self.team_runs[idx].status != TeamStatus::Running
                                            || self.team_runs[idx].notice.as_deref()
                                                != Some("Workers are still running")
                                        {
                                            self.team_runs[idx].status = TeamStatus::Running;
                                            self.team_runs[idx].notice =
                                                Some("Workers are still running".to_string());
                                            dirty = true;
                                        }
                                    }
                                    team::SwarmAttentionOutcome::NoWorkersNeedsAttention => {
                                        let msg = "Coordinator finished without creating workers — continue it or stop";
                                        if self.team_runs[idx].status != TeamStatus::Waiting
                                            || self.team_runs[idx].notice.as_deref() != Some(msg)
                                        {
                                            self.team_runs[idx].status = TeamStatus::Waiting;
                                            self.team_runs[idx].awaiting_confirmation = false;
                                            self.team_runs[idx].notice = Some(msg.to_string());
                                            self.team_runs[idx].record_board(
                                            "Breso",
                                            "system",
                                            "Coordinator ended its turn without creating any Worker/Verifier. Needs user attention.",
                                            None,
                                            now_secs(),
                                        );
                                            dirty = true;
                                        }
                                    }
                                    team::SwarmAttentionOutcome::Completed => {
                                        if self.team_runs[idx].status != TeamStatus::Completed {
                                            self.team_runs[idx].status = TeamStatus::Completed;
                                            self.team_runs[idx].awaiting_confirmation = false;
                                            self.team_runs[idx].acknowledged = false;
                                            let notice =
                                            "Swarm finished — review the Board and member results";
                                            self.team_runs[idx].notice = Some(notice.to_string());
                                            self.team_runs[idx].record_board(
                                            "Breso",
                                            "result",
                                            "Swarm finished. Review the Board and member results before merging branches.",
                                            None,
                                            now_secs(),
                                        );
                                            let summary_run = self.team_runs[idx].clone();
                                            let _ = team::write_swarm_summary(&summary_run);
                                            let msg = self
                                                .t(
                                                    "Swarm finished — open it to review the Board",
                                                    "Swarm 已结束：打开查看 Board 与结果",
                                                )
                                                .to_string();
                                            self.set_toast(msg, false, cx);
                                            dirty = true;
                                        }
                                    }
                                }
                            }
                        }
                        _ => {
                            // Coordinator prompt was not submitted yet: keep it Waiting with a
                            // clear warning rather than claiming the Swarm is Running. Preserve a
                            // more specific blocked-dialog notice until the user resolves it.
                            let keep_blocked = self.team_runs[idx]
                                .notice
                                .as_deref()
                                .is_some_and(Self::is_blocked_delivery_notice);
                            if !keep_blocked {
                                let notice =
                                    "Coordinator is idle — prompt may not be submitted. Open it and press Enter";
                                if self.team_runs[idx].status != TeamStatus::Waiting
                                    || self.team_runs[idx].notice.as_deref() != Some(notice)
                                {
                                    self.team_runs[idx].status = TeamStatus::Waiting;
                                    self.team_runs[idx].awaiting_confirmation = false;
                                    self.team_runs[idx].notice = Some(notice.to_string());
                                    dirty = true;
                                }
                            }
                        }
                    }
                }
            }
            if self.team_runs[idx].status == TeamStatus::Waiting {
                let now_attention = (
                    self.team_runs[idx].status,
                    self.team_runs[idx].notice.clone(),
                    self.team_runs[idx].awaiting_confirmation,
                );
                if now_attention != before_attention && self.team_runs[idx].acknowledged {
                    self.team_runs[idx].acknowledged = false;
                    dirty = true;
                }
            }
            idx += 1;
        }
        if dirty {
            team::save_runs(&self.team_runs);
        }
        // Keep approval reminders tied to currently-pending Team approvals and notify once per
        // approval episode (toast always; native OS banner when running in background).
        let pending_ids: std::collections::HashSet<String> = approval_reminders
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
        self.notified_team_waiting
            .retain(|id| pending_ids.contains(id));
        let lang = self.config.language;
        let notifications_enabled = self.config.desktop_notifications;
        for (run_id, names) in approval_reminders {
            if self.notified_team_waiting.contains(&run_id) {
                continue;
            }
            self.notified_team_waiting.insert(run_id.clone());
            let names_text = names.join(", ");
            let msg = if lang.is_zh() {
                format!("需要授权：{names_text} 要执行命令，请打开对应成员处理")
            } else {
                format!("Needs approval: {names_text} wants to run a command")
            };
            self.set_toast(msg, true, cx);
            let is_viewed =
                self.window_is_active && self.active_session_id.as_deref() == Some(run_id.as_str());
            if let crate::notifications::AttentionNotifyDecision::Notify =
                crate::notifications::evaluate_attention_notification(
                    notifications_enabled,
                    SessionStatus::Attention,
                    "team",
                    is_viewed,
                    false,
                )
            {
                let run_info = self.team_runs.iter().find(|r| r.id == run_id);
                let kind = run_info.map(|r| r.kind).unwrap_or(TeamKind::Swarm);
                let project_name = run_info
                    .and_then(|r| {
                        self.config
                            .projects
                            .iter()
                            .find(|p| p.id == r.project_id)
                            .map(|p| p.name.clone())
                    })
                    .unwrap_or_default();
                let agent_name = if kind == TeamKind::Workflow {
                    lang_text(lang, "Team Workflow", "Team Workflow")
                } else {
                    lang_text(lang, "Team Swarm", "Team Swarm")
                };
                let title = if project_name.is_empty() {
                    agent_name.to_string()
                } else {
                    format!("{project_name} · {agent_name}")
                };
                let body = if lang.is_zh() {
                    format!("{names_text} 需要授权执行命令")
                } else {
                    format!("{names_text} needs approval to run a command")
                };
                cx.show_system_notification(gpui::SystemNotification {
                    tag: run_id.clone().into(),
                    title: title.into(),
                    body: body.into(),
                    actions: Vec::new(),
                });
            }
        }
        if dirty || active_is_team {
            cx.notify();
        }
    }

    /// Writes the current stage handoff artifact and starts the next stage (or completes).
    fn advance_workflow_stage(
        &mut self,
        team_id: &str,
        stage_task_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(run) = self.team_runs.iter().find(|r| r.id == team_id).cloned() else {
            return;
        };
        let stage_idx = run.current_stage;
        let Some(stage_member) = run.stage_member(stage_idx).cloned() else {
            return;
        };
        if stage_member.task_id != stage_task_id || !run.status.is_active() {
            return;
        }
        let cwd = self
            .session_info_by_id(stage_task_id)
            .map(|i| i.cwd)
            .or_else(|| {
                self.config
                    .projects
                    .iter()
                    .find(|p| p.id == run.project_id)
                    .map(|p| p.path.clone())
            })
            .unwrap_or_default();
        let mut handoff = run
            .handoffs
            .iter()
            .find(|h| h.task_id.as_deref() == Some(stage_task_id))
            .cloned();
        if handoff.is_none() {
            let tail = self
                .sessions
                .get(stage_task_id)
                .map(|s| s.tail_plain_text(120))
                .unwrap_or_default();
            let h = team::write_handoff(
                &run,
                team::stage_label(stage_idx),
                Some(stage_task_id),
                &tail,
                &cwd,
                now_secs(),
            );
            handoff = Some(h.clone());
            if let Some(run_mut) = self.team_runs.iter_mut().find(|r| r.id == team_id) {
                if let Some(m) = run_mut.stage_member_mut(stage_idx) {
                    m.handoff_written = true;
                }
                run_mut.handoffs.push(h);
            }
        }
        let Some(handoff) = handoff else {
            return;
        };
        let next_idx = stage_idx + 1;
        if let Some(next_cfg) = run.stages.get(next_idx).cloned() {
            let short = team_short_title(&run.goal);
            let prompt = team::workflow_stage_prompt(
                &run.goal,
                next_idx,
                Some(&handoff.summary),
                Some(&handoff.artifact_path),
            );
            let extra_args = team::model_args(&next_cfg.agent_id, &next_cfg.model);
            let spawned = self.create_task_session(
                &run.project_id,
                &next_cfg.agent_id,
                crate::models::LaunchMode::Fresh,
                Some(format!("{short} · {}", team::stage_label(next_idx))),
                None,
                false,
                extra_args,
                false,
                window,
                cx,
            );
            match spawned {
                Some(new_sid) => {
                    if let Some(run_mut) = self.team_runs.iter_mut().find(|r| r.id == team_id) {
                        run_mut.members.push(TeamMember {
                            task_id: new_sid.clone(),
                            role: team::stage_label(next_idx).to_string(),
                            handle: team::stage_label(next_idx).to_string(),
                            agent_id: next_cfg.agent_id.clone(),
                            model: next_cfg.model.clone(),
                            stage: Some(next_idx),
                            prompted: false,
                            prompted_at_ms: 0,
                            started_after_prompt: false,
                            handoff_written: false,
                            worktree_branch: None,
                            approval_pending: false,
                            approval_output_ms: 0,
                            branch_merged: false,
                        });
                        run_mut.current_stage = next_idx;
                        run_mut.status = TeamStatus::Running;
                        run_mut.notice = None;
                        run_mut.awaiting_confirmation = false;
                        run_mut.acknowledged = false;
                    }
                    team::save_runs(&self.team_runs);
                    self.schedule_team_prompt_injection(team_id.to_string(), new_sid, prompt, cx);
                    cx.notify();
                }
                None => {
                    if let Some(run_mut) = self.team_runs.iter_mut().find(|r| r.id == team_id) {
                        run_mut.status = TeamStatus::Failed;
                        run_mut.current_stage = next_idx;
                        run_mut.awaiting_confirmation = false;
                        run_mut.notice = Some(format!(
                            "Failed to start {} stage",
                            team::stage_label(next_idx)
                        ));
                    }
                    team::save_runs(&self.team_runs);
                    cx.notify();
                }
            }
        } else {
            if let Some(run_mut) = self.team_runs.iter_mut().find(|r| r.id == team_id) {
                run_mut.status = TeamStatus::Completed;
                run_mut.awaiting_confirmation = false;
                run_mut.acknowledged = false;
                run_mut.notice =
                    Some("All workflow stages completed — review the result".to_string());
                run_mut.record_board(
                    "Breso",
                    "result",
                    format!(
                        "Workflow completed. Final handoff: {}",
                        truncate_chars(&handoff.summary, 280)
                    ),
                    Some(stage_task_id.to_string()),
                    now_secs(),
                );
            }
            team::save_runs(&self.team_runs);
            let msg = self
                .t(
                    "Workflow completed — review the result",
                    "Workflow 已完成：请查看结果",
                )
                .to_string();
            self.set_toast(msg, false, cx);
            cx.notify();
        }
    }

    pub(crate) fn confirm_workflow_stage(
        &mut self,
        team_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(run) = self.team_runs.iter().find(|r| r.id == team_id).cloned() else {
            return;
        };
        if !run.awaiting_confirmation {
            return;
        }
        let Some(member) = run.stage_member(run.current_stage).cloned() else {
            return;
        };
        if let Some(run_mut) = self.team_runs.iter_mut().find(|r| r.id == team_id) {
            run_mut.awaiting_confirmation = false;
            run_mut.notice = None;
        }
        self.advance_workflow_stage(team_id, &member.task_id, window, cx);
    }

    pub(crate) fn retry_team_run(
        &mut self,
        team_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.retry_team_run_inner(team_id, true, window, cx);
    }

    pub(crate) fn retry_team_run_inner(
        &mut self,
        team_id: &str,
        focus_ui: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(run) = self.team_runs.iter().find(|r| r.id == team_id).cloned() else {
            return;
        };
        if run.status.is_active() {
            return;
        }
        let was_interrupted = run.status == TeamStatus::Interrupted;
        let short = team_short_title(&run.goal);
        match run.kind {
            TeamKind::Workflow => {
                let stage_idx = run.current_stage;
                let Some(cfg) = run.stages.get(stage_idx).cloned() else {
                    return;
                };
                let prev = run.handoffs.last();
                let prompt = if let Some(question) = run.pending_question.as_ref() {
                    format!(
                        "You are resuming Breso Workflow {} ({} stage). A user decision is still pending: \"{}\". Choices: {}. Do NOT start, continue, or modify files until the user answers; wait for Breso to deliver the answer to this session.",
                        run.id,
                        team::stage_label(stage_idx),
                        question.question.replace('"', "'"),
                        question.choices.join(" / ")
                    )
                } else {
                    team::workflow_stage_prompt(
                        &run.goal,
                        stage_idx,
                        prev.map(|h| h.summary.as_str()),
                        prev.map(|h| h.artifact_path.as_str()),
                    )
                };
                let extra_args = team::model_args(&cfg.agent_id, &cfg.model);
                let Some(new_sid) = self.create_task_session(
                    &run.project_id,
                    &cfg.agent_id,
                    crate::models::LaunchMode::Fresh,
                    Some(format!("{short} · {}", team::stage_label(stage_idx))),
                    None,
                    false,
                    extra_args,
                    false,
                    window,
                    cx,
                ) else {
                    return;
                };
                if let Some(run_mut) = self.team_runs.iter_mut().find(|r| r.id == team_id) {
                    let old_tasks: Vec<String> = run_mut
                        .members
                        .iter()
                        .filter(|m| m.stage == Some(stage_idx))
                        .map(|m| m.task_id.clone())
                        .collect();
                    run_mut.archived_task_ids.extend(old_tasks);
                    run_mut.members.retain(|m| m.stage != Some(stage_idx));
                    run_mut.members.push(TeamMember {
                        task_id: new_sid.clone(),
                        role: team::stage_label(stage_idx).to_string(),
                        handle: team::stage_label(stage_idx).to_string(),
                        agent_id: cfg.agent_id.clone(),
                        model: cfg.model.clone(),
                        stage: Some(stage_idx),
                        prompted: false,
                        prompted_at_ms: 0,
                        started_after_prompt: false,
                        handoff_written: false,
                        worktree_branch: None,
                        approval_pending: false,
                        approval_output_ms: 0,
                        branch_merged: false,
                    });
                    run_mut.awaiting_confirmation = false;
                    run_mut.acknowledged = false;
                    run_mut.resume_pending = false;
                    let pending_notice = run_mut.pending_question.as_mut().map(|question| {
                        question.task_id = Some(new_sid.clone());
                        team::question_notice(question)
                    });
                    if let Some(notice) = pending_notice {
                        run_mut.status = TeamStatus::Waiting;
                        run_mut.notice = Some(notice);
                    } else {
                        run_mut.status = TeamStatus::Running;
                        run_mut.notice = None;
                    }
                    run_mut.record_board(
                        "Breso",
                        "system",
                        format!("Retried {} stage", team::stage_label(stage_idx)),
                        Some(new_sid.clone()),
                        now_secs(),
                    );
                }
                team::save_runs(&self.team_runs);
                if focus_ui {
                    self.open_team_detail(team_id, window, cx);
                }
                self.schedule_team_prompt_injection(team_id.to_string(), new_sid, prompt, cx);
            }
            TeamKind::Swarm => {
                if run.role_configs.is_empty() {
                    self.set_toast(
                        self.t(
                            "This Swarm has no role→harness mapping; start a new Swarm",
                            "该 Swarm 没有角色→Harness 映射，请新建 Swarm",
                        ),
                        true,
                        cx,
                    );
                    return;
                }
                let coord_agent = if run.coordinator_agent.is_empty() {
                    run.coordinator()
                        .map(|m| m.agent_id.clone())
                        .unwrap_or_else(|| self.swarm_lead_agent.clone())
                } else {
                    run.coordinator_agent.clone()
                };
                let coord_model = run.coordinator_model.clone();
                let mut recent = String::new();
                for post in run
                    .board
                    .iter()
                    .rev()
                    .take(12)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                {
                    recent.push_str(&format!(
                        "[{}] {}: {} | ",
                        post.kind,
                        post.author,
                        truncate_chars(&post.text, 220)
                    ));
                }
                let member_names: Vec<String> = run
                    .worker_members()
                    .iter()
                    .map(|m| format!("{} ({}, {})", m.handle, m.role, m.agent_id))
                    .collect();
                let role_guide = team::swarm_role_guide(&run.role_configs);
                let prompt = if let Some(question) = run.pending_question.as_ref() {
                    format!(
                        "You are resuming Breso Swarm {}. A user decision is still pending: \"{}\". Choices: {}. Do NOT start, continue, or delegate work until the user answers; wait for Breso to deliver the answer to this session.",
                        run.id,
                        question.question.replace('"', "'"),
                        question.choices.join(" / ")
                    )
                } else if run.status == TeamStatus::Interrupted {
                    format!(
                        "Resume this Breso Swarm after an app restart. Goal: {}. Previous member sessions are stopped; do NOT assume they are running. Verify with \"$BRESO_BIN\" list --json, review the Board and worktree branches, and for remaining work create replacement members with \"$BRESO_BIN\" new --project {} --team {} --worktree --role <Role> --handle @<name> --prompt \"<brief>\" --json (do not pass --agent or --model). Existing member metadata: {}. Recent Board: {}. {role_guide} Post updates with \"$BRESO_BIN\" team post --team {}. Do not duplicate completed work. Finish with a concise summary.",
                        run.goal.split_whitespace().collect::<Vec<_>>().join(" "),
                        run.project_id,
                        run.id,
                        if member_names.is_empty() { "none".to_string() } else { member_names.join(", ") },
                        if recent.is_empty() { "none".to_string() } else { recent },
                        run.id
                    )
                } else {
                    format!(
                        "Continue this Breso Swarm. Goal: {}. Existing members: {}. Recent Board: {}. {role_guide} Check member results with \"$BRESO_BIN\" list --json, follow up with \"$BRESO_BIN\" send or create remaining members with \"$BRESO_BIN\" new --project {} --team {} --worktree --role <Role> --handle @<name> --prompt \"<brief>\" --json (do not pass --agent or --model); post updates with \"$BRESO_BIN\" team post --team {}. Do not duplicate existing members. Finish with a concise summary.",
                        run.goal.split_whitespace().collect::<Vec<_>>().join(" "),
                        if member_names.is_empty() { "none".to_string() } else { member_names.join(", ") },
                        if recent.is_empty() { "none".to_string() } else { recent },
                        run.project_id,
                        run.id,
                        run.id
                    )
                };
                let extra_args = team::model_args(&coord_agent, &coord_model);
                let Some(new_sid) = self.create_task_session(
                    &run.project_id,
                    &coord_agent,
                    crate::models::LaunchMode::Fresh,
                    Some(format!("{short} · Coordinator")),
                    None,
                    false,
                    extra_args,
                    false,
                    window,
                    cx,
                ) else {
                    return;
                };
                if let Some(run_mut) = self.team_runs.iter_mut().find(|r| r.id == team_id) {
                    let old_tasks: Vec<String> = run_mut
                        .members
                        .iter()
                        .filter(|m| m.role.eq_ignore_ascii_case("Coordinator"))
                        .map(|m| m.task_id.clone())
                        .collect();
                    run_mut.archived_task_ids.extend(old_tasks);
                    run_mut
                        .members
                        .retain(|m| !m.role.eq_ignore_ascii_case("Coordinator"));
                    run_mut.members.insert(
                        0,
                        TeamMember {
                            task_id: new_sid.clone(),
                            role: "Coordinator".to_string(),
                            handle: "@coordinator".to_string(),
                            agent_id: coord_agent,
                            model: coord_model,
                            stage: None,
                            prompted: false,
                            prompted_at_ms: 0,
                            started_after_prompt: false,
                            handoff_written: false,
                            worktree_branch: None,
                            approval_pending: false,
                            approval_output_ms: 0,
                            branch_merged: false,
                        },
                    );
                    run_mut.awaiting_confirmation = false;
                    run_mut.acknowledged = false;
                    run_mut.resume_pending = false;
                    let pending_notice = run_mut.pending_question.as_mut().map(|question| {
                        question.task_id = Some(new_sid.clone());
                        team::question_notice(question)
                    });
                    if let Some(notice) = pending_notice {
                        run_mut.status = TeamStatus::Waiting;
                        run_mut.notice = Some(notice);
                    } else {
                        run_mut.status = TeamStatus::Running;
                        run_mut.notice = None;
                    }
                    let stopped_worker_count = run_mut.worker_members().len();
                    run_mut.record_board(
                        "Breso",
                        "system",
                        "Restarted Coordinator",
                        None,
                        now_secs(),
                    );
                    if was_interrupted && stopped_worker_count > 0 {
                        run_mut.record_board(
                            "Breso",
                            "system",
                            format!(
                                "Restart recovery: {stopped_worker_count} previous member session(s) are stopped. Check \"Breso list --json\" and create replacement members for remaining work."
                            ),
                            None,
                            now_secs(),
                        );
                    }
                }
                team::save_runs(&self.team_runs);
                if focus_ui {
                    self.open_team_detail(team_id, window, cx);
                }
                self.schedule_team_prompt_injection(team_id.to_string(), new_sid, prompt, cx);
            }
        }
    }

    pub(crate) fn answer_team_question(
        &mut self,
        team_id: &str,
        question_id: &str,
        answer: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(msg) = self.answer_team_question_inner(team_id, question_id, answer, window, cx)
        {
            self.set_toast(msg, true, cx);
        }
    }

    pub(crate) fn answer_team_question_inner(
        &mut self,
        team_id: &str,
        question_id: &str,
        answer: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(run) = self.team_runs.iter().find(|r| r.id == team_id).cloned() else {
            return Err("Team not found".to_string());
        };
        let Some(question) = run.pending_question.clone() else {
            return Err("Team has no pending decision question".to_string());
        };
        if question.id != question_id {
            return Err("Decision question is no longer current".to_string());
        }
        let clean = team::sanitize_board_text(answer);
        if clean.is_empty() {
            return Err("Answer is empty after sanitization".to_string());
        }
        if !question.choices.is_empty() && !question.choices.iter().any(|c| c == &clean) {
            return Err(format!(
                "Answer must match one of the pending choices: {}",
                question.choices.join(" / ")
            ));
        }
        let target = question
            .task_id
            .clone()
            .filter(|sid| self.sessions.get(sid).is_some())
            .or_else(|| match run.kind {
                TeamKind::Workflow => run
                    .stage_member(run.current_stage)
                    .map(|m| m.task_id.clone()),
                TeamKind::Swarm => run.coordinator().map(|c| c.task_id.clone()),
            });
        let Some(target) = target else {
            return Err(self
                .t(
                    "Target session is not running — Retry to continue",
                    "目标会话未运行：请点击 Retry 继续",
                )
                .to_string());
        };
        let Some(sess) = self.sessions.get(&target) else {
            return Err(self
                .t(
                    "Target session is not loaded — Retry to continue",
                    "目标会话未加载：请点击 Retry 继续",
                )
                .to_string());
        };
        if !sess.is_live() {
            return Err(self
                .t(
                    "Target session is stopped — Retry to continue",
                    "目标会话已停止：请点击 Retry 继续",
                )
                .to_string());
        }
        let info = sess.info_snapshot();
        let digest = sess.digest();
        if let Some(blocker) = crate::core::launch::prompt_blocker(
            &info.status,
            digest.attention_kind,
            &sess.tail_plain_text(40),
        ) {
            let msg = match blocker {
                crate::core::launch::PromptBlocker::Approval => self.t(
                    "Target session is waiting for approval — open its terminal to respond; answer not sent",
                    "目标会话正在等待授权：请打开其终端处理，回答未发送",
                ),
                crate::core::launch::PromptBlocker::Dialog => self.t(
                    "Target session has an open dialog — open its terminal to respond; answer not sent",
                    "目标会话当前有弹窗：请打开其终端处理，回答未发送",
                ),
            }
            .to_string();
            return Err(msg);
        }
        let now_ms = crate::session_manager::now_epoch_ms();
        if let Some(run_mut) = self.team_runs.iter_mut().find(|r| r.id == team_id) {
            run_mut.pending_question = None;
            run_mut.status = TeamStatus::Running;
            run_mut.notice = None;
            run_mut.awaiting_confirmation = false;
            run_mut.acknowledged = false;
            run_mut.record_board(
                "User",
                "decision",
                format!("{} → {}", question.question, clean),
                question.task_id.clone(),
                now_ms / 1000,
            );
            if let Some(member) = run_mut.member_by_task_mut(&target) {
                member.prompted_at_ms = now_ms;
                member.started_after_prompt = false;
                member.approval_pending = false;
            }
        }
        team::save_runs(&self.team_runs);
        let message = format!(
            "User answered your question in Breso Swarm {} \"{}\": {}. Continue the team work. If another decision is needed, use Breso team ask again.",
            team_id, question.question, clean
        );
        self.schedule_followup_prompt(target, message, Some(team_id.to_string()), cx);
        self.root_focus.focus(window, cx);
        cx.notify();
        Ok(())
    }

    pub(crate) fn open_team_swarm_summary(&mut self, team_id: &str, cx: &mut Context<Self>) {
        let Some(run) = self.team_runs.iter().find(|r| r.id == team_id).cloned() else {
            return;
        };
        match team::write_swarm_summary(&run) {
            Ok(path) => {
                crate::artifacts::open_path_in_system(&path.to_string_lossy());
            }
            Err(e) => {
                let msg = format!("Could not write summary: {e}");
                self.set_toast(msg, true, cx);
            }
        }
    }

    pub(crate) fn merge_team_member_branch(
        &mut self,
        team_id: &str,
        task_id: &str,
        cx: &mut Context<Self>,
    ) {
        if self.git_op_running {
            return;
        }
        let Some(run) = self.team_runs.iter().find(|r| r.id == team_id).cloned() else {
            return;
        };
        let Some(member) = run.members.iter().find(|m| m.task_id == task_id).cloned() else {
            return;
        };
        if member.branch_merged {
            return;
        }
        let Some(branch) = member
            .worktree_branch
            .clone()
            .filter(|b| !b.trim().is_empty())
        else {
            let msg = self
                .t(
                    "This member has no recorded worktree branch",
                    "该成员没有记录 Worktree 分支",
                )
                .to_string();
            self.set_toast(msg, true, cx);
            return;
        };
        let Some(project) = self
            .config
            .projects
            .iter()
            .find(|p| p.id == run.project_id)
            .cloned()
        else {
            return;
        };
        self.git_op_running = true;
        cx.notify();
        let team_id = team_id.to_string();
        let task_id = task_id.to_string();
        cx.spawn(async move |weak, cx| {
            let repo_root = project.path.clone();
            let branch_for_merge = branch.clone();
            let out = cx
                .background_executor()
                .spawn(async move {
                    crate::git_ops::git_merge_worktree_to_main(&repo_root, &branch_for_merge)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.git_op_running = false;
                let merged = out.success;
                let fail_detail = format!("{} {}", out.stderr.trim(), out.stdout.trim());
                this.last_git_op = Some(out);
                if merged {
                    if let Some(run) = this.team_runs.iter_mut().find(|r| r.id == team_id) {
                        if let Some(m) = run.members.iter_mut().find(|m| m.task_id == task_id) {
                            m.branch_merged = true;
                        }
                        run.record_board(
                            "Breso",
                            "system",
                            format!("Merged worktree branch {branch}"),
                            Some(task_id.clone()),
                            now_secs(),
                        );
                        let snapshot = run.clone();
                        let _ = team::write_swarm_summary(&snapshot);
                    }
                    team::save_runs(&this.team_runs);
                    this.refresh_git_changes_now(cx);
                    let msg = format!("Merged branch {branch}");
                    this.set_toast(msg, false, cx);
                } else {
                    let trimmed = fail_detail.trim();
                    let detail = if let Some(idx) = trimmed.find("Conflicting files:") {
                        let tail = trimmed[idx..].trim();
                        if tail.chars().count() <= 240 {
                            tail.to_string()
                        } else {
                            tail.chars().take(240).collect()
                        }
                    } else {
                        trimmed.chars().take(240).collect()
                    };
                    let msg = format!("Merge failed for {branch}: {detail}");
                    this.set_toast(msg, true, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn submit_team_board_message(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tid) = self.active_session_id.clone() else {
            return;
        };
        let Some(run) = self.team_runs.iter().find(|r| r.id == tid).cloned() else {
            return;
        };
        if run.kind != TeamKind::Swarm {
            return;
        }
        let clean = team::sanitize_board_text(&text);
        if clean.is_empty() {
            return;
        }
        let Some(coord) = run.coordinator().cloned() else {
            return;
        };
        let Some(sess) = self.sessions.get(&coord.task_id) else {
            let msg = self
                .t(
                    "Coordinator is not running — Retry to continue",
                    "Coordinator 当前未运行：点击 Retry 继续",
                )
                .to_string();
            self.set_toast(msg, true, cx);
            return;
        };
        if !sess.is_live() {
            let msg = self
                .t(
                    "Coordinator is stopped — Retry to continue",
                    "Coordinator 已停止：点击 Retry 继续",
                )
                .to_string();
            self.set_toast(msg, true, cx);
            return;
        }
        let info = sess.info_snapshot();
        let digest = sess.digest();
        if let Some(blocker) = crate::core::launch::prompt_blocker(
            &info.status,
            digest.attention_kind,
            &sess.tail_plain_text(40),
        ) {
            let msg = match blocker {
                crate::core::launch::PromptBlocker::Approval => self.t(
                    "Coordinator is waiting for approval — open its terminal to respond; message not sent",
                    "Coordinator 正在等待授权：请打开其终端处理，消息未发送",
                ),
                crate::core::launch::PromptBlocker::Dialog => self.t(
                    "Coordinator has an open dialog — open its terminal to respond; message not sent",
                    "Coordinator 当前有弹窗：请打开其终端处理，消息未发送",
                ),
            }
            .to_string();
            self.set_toast(msg, true, cx);
            return;
        }
        let now_ms = crate::session_manager::now_epoch_ms();
        let coord_task_id = coord.task_id.clone();
        if let Some(run_mut) = self.team_runs.iter_mut().find(|r| r.id == tid) {
            run_mut.record_board("User", "message", clean.clone(), None, now_ms / 1000);
            run_mut.status = TeamStatus::Running;
            run_mut.awaiting_confirmation = false;
            run_mut.acknowledged = false;
            run_mut.notice = None;
            if let Some(coord_mut) = run_mut.coordinator_mut() {
                coord_mut.prompted_at_ms = now_ms;
                coord_mut.started_after_prompt = false;
            }
        }
        self.team_board_input.update(cx, |i, cx| i.clear(cx));
        team::save_runs(&self.team_runs);
        // Submit with the robust paste-then-Enter helper so the Coordinator is actually woken
        // instead of being left Idle with the message sitting in its composer draft.
        self.schedule_followup_prompt(coord_task_id, clean, Some(tid.clone()), cx);
        self.root_focus.focus(window, cx);
        cx.notify();
    }

    fn team_activity_snippet(&self, sid: &str) -> Option<String> {
        let sess = self.sessions.get(sid)?;
        let tail = sess.tail_plain_text(6);
        let clean = team::sanitize_handoff(&tail);
        if clean.is_empty() {
            None
        } else {
            Some(truncate_chars(&clean, 180))
        }
    }

    fn render_team_status_chip(
        label: impl Into<String>,
        color: gpui::Rgba,
        chrome: ThemeChrome,
        mono: &str,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .px_2()
            .py(px(2.0))
            .rounded_full()
            .bg(chrome.surface_raised)
            .border_1()
            .border_color(chrome.border)
            .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(color))
            .child(
                div()
                    .font_family(mono.to_string())
                    .text_size(px(10.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(chrome.text_secondary)
                    .child(label.into()),
            )
    }

    fn render_team_open_button(
        sid: String,
        chrome: ThemeChrome,
        mono: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(px(6.0))
            .bg(chrome.cta_bg)
            .cursor_pointer()
            .font_family(mono.to_string())
            .text_size(px(10.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(chrome.cta_fg)
            .hover(|s| s.opacity(0.88))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.select_session(&sid, window, cx);
                    cx.stop_propagation();
                }),
            )
            .child("Open →")
    }

    fn render_team_small_button(
        label: impl Into<String>,
        primary: bool,
        chrome: ThemeChrome,
        mono: &str,
        listener: impl Fn(&mut Self, &MouseButtonEvent, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement
    where
        Self: 'static,
    {
        div()
            .px_2()
            .py_1()
            .rounded(px(6.0))
            .cursor_pointer()
            .bg(if primary {
                chrome.accent
            } else {
                chrome.surface_raised
            })
            .border_1()
            .border_color(if primary {
                chrome.accent
            } else {
                chrome.border
            })
            .font_family(mono.to_string())
            .text_size(px(10.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if primary {
                chrome.accent_fg
            } else {
                chrome.text_secondary
            })
            .hover(|s| s.opacity(0.88))
            .on_mouse_down(MouseButton::Left, cx.listener(listener))
            .child(label.into())
    }

    fn member_status(
        &self,
        member: &TeamMember,
        lang: UiLanguage,
        tokens: crate::ui::StatusTokens,
    ) -> (String, gpui::Rgba) {
        if member.approval_pending {
            return (
                lang_text(lang, "Needs approval", "待授权").to_string(),
                tokens.attention,
            );
        }
        if member.prompted && !member.started_after_prompt {
            if let Some(info) = self.session_info_by_id(&member.task_id) {
                if info.status == SessionStatus::Idle {
                    return (
                        lang_text(lang, "Idle · prompt not submitted", "空闲 · 提示未提交")
                            .to_string(),
                        tokens.attention,
                    );
                }
            }
        }
        match self.session_info_by_id(&member.task_id).map(|i| i.status) {
            Some(SessionStatus::Running) | Some(SessionStatus::Starting) => (
                session_status_label(&SessionStatus::Running, lang).to_string(),
                tokens.running,
            ),
            Some(SessionStatus::Attention) => (
                session_status_label(&SessionStatus::Attention, lang).to_string(),
                tokens.attention,
            ),
            Some(SessionStatus::Idle) => (
                session_status_label(&SessionStatus::Idle, lang).to_string(),
                tokens.idle,
            ),
            Some(SessionStatus::Stopped) | Some(SessionStatus::Exited) => (
                session_status_label(&SessionStatus::Stopped, lang).to_string(),
                tokens.stopped,
            ),
            None => (
                lang_text(lang, "Queued", "排队中").to_string(),
                tokens.stopped,
            ),
        }
    }

    fn render_participant_row(
        &self,
        member: &TeamMember,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.config.language;
        let mono = self.font_family.clone();
        let tokens = chrome.status_tokens();
        let (status_label, status_color) = self.member_status(member, lang, tokens);
        let agent_name = self.team_agent_name(&member.agent_id);
        let snippet = self.team_activity_snippet(&member.task_id);
        let display = member.display_name();
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .p_2p5()
            .rounded(px(8.0))
            .bg(chrome.surface_raised)
            .border_1()
            .border_color(chrome.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w(px(0.0))
                    .child(agent_logo(&member.agent_id, 15.0, chrome.text_secondary))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(chrome.text_primary)
                            .child(display),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .child(Self::render_team_status_chip(
                        status_label,
                        status_color,
                        chrome,
                        &mono,
                    ))
                    .child(
                        div()
                            .px_1p5()
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(chrome.surface)
                            .font_family(mono.clone())
                            .text_size(px(8.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(chrome.text_secondary)
                            .child(member.role.to_uppercase()),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(chrome.text_secondary)
                            .child(agent_name),
                    )
                    .when(!member.model.is_empty(), |d| {
                        d.child(
                            div()
                                .px_1p5()
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(chrome.surface)
                                .font_family(mono.clone())
                                .text_size(px(9.0))
                                .text_color(chrome.text_muted)
                                .child(member.model.clone()),
                        )
                    }),
            )
            .when_some(member.worktree_branch.clone(), |d, branch| {
                d.child(
                    div()
                        .font_family(mono.clone())
                        .text_size(px(9.0))
                        .text_color(chrome.text_muted)
                        .truncate()
                        .child(format!("⑂ {branch}")),
                )
            })
            .when_some(snippet, |d, line| {
                d.child(
                    div()
                        .font_family(mono.clone())
                        .text_size(px(9.5))
                        .text_color(chrome.text_muted)
                        .line_clamp(2)
                        .child(line),
                )
            })
            .child(div().flex().items_center().justify_end().pt(px(1.0)).child(
                Self::render_team_open_button(member.task_id.clone(), chrome, &mono, cx),
            ))
            .into_any_element()
    }

    /// Compact nested member row shown under its Team parent in the Sidebar.
    pub(crate) fn render_team_member_nested_row(
        &self,
        run: &TeamRun,
        member: &TeamMember,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.config.language;
        let tokens = chrome.status_tokens();
        let (_, status_color) = self.member_status(member, lang, tokens);
        let is_active = self.active_session_id.as_deref() == Some(member.task_id.as_str());
        let label = if run.kind == TeamKind::Workflow {
            member.role.clone()
        } else {
            member.display_name()
        };
        let sid = member.task_id.clone();
        div()
            .id(gpui::SharedString::from(format!(
                "team-member-row-{}",
                member.task_id
            )))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .gap_1p5()
            .pl(px(18.0))
            .pr_1p5()
            .py(px(3.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .bg(if is_active {
                chrome.surface_active
            } else {
                gpui::rgba(0x00000000)
            })
            .hover(|st| st.bg(chrome.surface_hover))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_session(&sid, window, cx);
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .min_w(px(0.0))
                    .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(status_color))
                    .child(agent_logo(&member.agent_id, 11.0, chrome.text_muted))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(if is_active {
                                chrome.text_primary
                            } else {
                                chrome.text_secondary
                            })
                            .truncate()
                            .child(label),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .font_family(self.font_family.clone())
                    .text_size(px(9.0))
                    .text_color(chrome.text_muted)
                    .child(member.model.clone()),
            )
            .into_any_element()
    }

    fn render_workflow_detail(
        &self,
        run: &TeamRun,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.config.language;
        let mono = self.font_family.clone();
        let tokens = chrome.status_tokens();
        let stage_count = run.stages.len().max(team::STAGE_COUNT);
        let current = run.current_stage.min(stage_count.saturating_sub(1));

        let mut stepper = div().flex().gap_2().w_full();
        for i in 0..stage_count {
            let cfg = run.stages.get(i).cloned().unwrap_or(StageConfig {
                agent_id: "-".to_string(),
                model: String::new(),
            });
            let member = run.stage_member(i).cloned();
            let task_sid = member.as_ref().map(|m| m.task_id.clone());
            let info = task_sid
                .as_ref()
                .and_then(|sid| self.session_info_by_id(sid));
            let stage_done = member.as_ref().is_some_and(|m| m.handoff_written)
                || i < run.current_stage
                || run.status == TeamStatus::Completed;
            let stage_active = i == run.current_stage && run.status.is_active();
            let (status_text, status_color) = if stage_done && !stage_active {
                (
                    lang_text(lang, "Done", "已完成").to_string(),
                    tokens.running,
                )
            } else if stage_active {
                if run.status == TeamStatus::Waiting {
                    (
                        team_status_label(TeamStatus::Waiting, lang).to_string(),
                        tokens.attention,
                    )
                } else if let Some(ref info) = info {
                    let unsubmitted = info.status == SessionStatus::Idle
                        && member
                            .as_ref()
                            .is_some_and(|m| m.prompted && !m.started_after_prompt);
                    if unsubmitted {
                        (
                            lang_text(lang, "Prompt not sent", "提示未提交").to_string(),
                            tokens.attention,
                        )
                    } else {
                        (
                            session_status_label(&info.status, lang).to_string(),
                            match info.status {
                                SessionStatus::Running | SessionStatus::Starting => tokens.running,
                                SessionStatus::Attention => tokens.attention,
                                SessionStatus::Idle => tokens.idle,
                                _ => tokens.stopped,
                            },
                        )
                    }
                } else {
                    (
                        lang_text(lang, "Starting", "启动中").to_string(),
                        tokens.running,
                    )
                }
            } else if run.status == TeamStatus::Failed && i == run.current_stage {
                (
                    team_status_label(TeamStatus::Failed, lang).to_string(),
                    palette::status_danger(),
                )
            } else if run.status == TeamStatus::Interrupted && i == run.current_stage {
                (
                    team_status_label(TeamStatus::Interrupted, lang).to_string(),
                    tokens.stopped,
                )
            } else {
                (
                    lang_text(lang, "Queued", "排队中").to_string(),
                    tokens.stopped,
                )
            };
            let agent_name = self.team_agent_name(&cfg.agent_id);
            let step_card = div()
                .flex_1()
                .min_w(px(160.0))
                .p_3()
                .rounded(px(10.0))
                .bg(if stage_active {
                    chrome.accent_soft
                } else {
                    chrome.surface
                })
                .border_1()
                .border_color(if stage_active {
                    chrome.accent_border
                } else {
                    chrome.border
                })
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(18.0))
                                .h(px(18.0))
                                .rounded_full()
                                .bg(if stage_done && !stage_active {
                                    tokens.running
                                } else if stage_active {
                                    chrome.accent
                                } else {
                                    chrome.surface_raised
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .font_family(mono.clone())
                                .text_size(px(9.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if stage_done && !stage_active {
                                    chrome.app_bg
                                } else if stage_active {
                                    chrome.accent_fg
                                } else {
                                    chrome.text_muted
                                })
                                .child(if stage_done && !stage_active {
                                    "✓".to_string()
                                } else {
                                    format!("{}", i + 1)
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(chrome.text_primary)
                                .child(team::stage_label(i)),
                        )
                        .child(Self::render_team_status_chip(
                            status_text,
                            status_color,
                            chrome,
                            &mono,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .min_w(px(0.0))
                        .child(agent_logo(&cfg.agent_id, 13.0, chrome.text_secondary))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(chrome.text_secondary)
                                .truncate()
                                .child(agent_name),
                        )
                        .when(!cfg.model.is_empty(), |d| {
                            d.child(
                                div()
                                    .px_1p5()
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(chrome.surface_raised)
                                    .font_family(mono.clone())
                                    .text_size(px(9.0))
                                    .text_color(chrome.text_muted)
                                    .truncate()
                                    .child(cfg.model.clone()),
                            )
                        }),
                );
            stepper = stepper.child(step_card);
        }

        let mut content = div().flex().flex_col().gap_3().w_full().max_w(px(1100.0));

        // Focus panel for the current stage: live activity + terminal jump + confirmation.
        if run.status == TeamStatus::Completed {
            let last_handoff = run.handoffs.last().cloned();
            content = content.child(
                div()
                    .p_3()
                    .rounded(px(10.0))
                    .bg(chrome.surface)
                    .border_1()
                    .border_color(chrome.border)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(8.0))
                                    .h(px(8.0))
                                    .rounded_full()
                                    .bg(tokens.running),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(chrome.text_primary)
                                    .child(lang_text(
                                        lang,
                                        "All stages completed",
                                        "所有阶段已完成",
                                    )),
                            ),
                    )
                    .when_some(last_handoff, |d, h| {
                        let path = h.artifact_path.clone();
                        d.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(chrome.text_secondary)
                                .line_clamp(3)
                                .child(h.summary),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .min_w(px(0.0))
                                        .truncate()
                                        .font_family(mono.clone())
                                        .text_size(px(9.0))
                                        .text_color(chrome.text_muted)
                                        .child(path.clone()),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px_2()
                                        .py(px(3.0))
                                        .rounded(px(5.0))
                                        .bg(chrome.cta_bg)
                                        .cursor_pointer()
                                        .font_family(mono.clone())
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(chrome.cta_fg)
                                        .hover(|s| s.opacity(0.88))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |_, _, _, cx| {
                                                crate::artifacts::open_path_in_system(&path);
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .child(lang_text(
                                            lang,
                                            "Open final handoff",
                                            "打开最终交接结果",
                                        )),
                                ),
                        )
                    }),
            );
        } else if let Some(member) = run.stage_member(current).cloned() {
            let cfg = run.stages.get(current).cloned().unwrap_or(StageConfig {
                agent_id: member.agent_id.clone(),
                model: member.model.clone(),
            });
            let agent_name = self.team_agent_name(&cfg.agent_id);
            let snippet = self.team_activity_snippet(&member.task_id);
            let mut panel = div()
                .p_3()
                .rounded(px(10.0))
                .bg(chrome.surface)
                .border_1()
                .border_color(chrome.border)
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(9.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(chrome.text_muted)
                                .child(lang_text(lang, "CURRENT STAGE", "当前阶段")),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(chrome.text_primary)
                                .child(team::stage_label(current)),
                        )
                        .child(div().flex_1())
                        .child(Self::render_team_open_button(
                            member.task_id.clone(),
                            chrome,
                            &mono,
                            cx,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(agent_logo(&cfg.agent_id, 14.0, chrome.text_secondary))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(chrome.text_secondary)
                                .child(agent_name.clone()),
                        )
                        .when(!cfg.model.is_empty(), |d| {
                            d.child(
                                div()
                                    .px_1p5()
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(chrome.surface_raised)
                                    .font_family(mono.clone())
                                    .text_size(px(9.0))
                                    .text_color(chrome.text_muted)
                                    .child(cfg.model.clone()),
                            )
                        }),
                );
            let activity_text = if let Some(line) = snippet {
                line
            } else if !member.prompted {
                format!(
                    "{} {}…",
                    lang_text(
                        lang,
                        "Starting and sending the brief to",
                        "正在启动并将任务简报发送给"
                    ),
                    agent_name
                )
            } else if run.status == TeamStatus::Waiting {
                lang_text(lang, "Waiting for your attention.", "等待你的处理。").to_string()
            } else {
                format!(
                    "{} {}…",
                    lang_text(lang, "Waiting for output from", "等待输出："),
                    agent_name
                )
            };
            panel = panel.child(
                div()
                    .p_2p5()
                    .rounded(px(8.0))
                    .bg(chrome.surface_raised)
                    .border_1()
                    .border_color(chrome.border)
                    .font_family(mono.clone())
                    .text_size(px(10.0))
                    .text_color(chrome.text_muted)
                    .line_clamp(3)
                    .child(activity_text),
            );
            if run.awaiting_confirmation {
                let tid = run.id.clone();
                panel = panel.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .p_2p5()
                        .rounded(px(8.0))
                        .bg(chrome.accent_soft)
                        .border_1()
                        .border_color(chrome.accent_border)
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(chrome.text_primary)
                                .child(lang_text(
                                    lang,
                                    "Stage may be finished — confirm to continue.",
                                    "阶段疑似完成，确认后继续。",
                                )),
                        )
                        .child(Self::render_team_small_button(
                            lang_text(lang, "Confirm complete", "确认完成"),
                            true,
                            chrome,
                            &mono,
                            move |this, _, window, cx| {
                                this.confirm_workflow_stage(&tid, window, cx);
                                cx.stop_propagation();
                            },
                            cx,
                        )),
                );
            }
            content = content.child(panel);
        }

        if !run.handoffs.is_empty() {
            content = content.child(
                div()
                    .pt_1()
                    .font_family(mono.clone())
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(chrome.text_muted)
                    .child(lang_text(lang, "HANDOFFS", "阶段交接记录")),
            );
            for h in run.handoffs.iter().rev() {
                let path = h.artifact_path.clone();
                content = content.child(
                    div()
                        .p_3()
                        .rounded(px(10.0))
                        .bg(chrome.surface)
                        .border_1()
                        .border_color(chrome.border)
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(chrome.surface_raised)
                                        .font_family(mono.clone())
                                        .text_size(px(9.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(chrome.text_secondary)
                                        .child(h.label.clone()),
                                )
                                .child(div().flex_1())
                                .child(
                                    div()
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded(px(5.0))
                                        .border_1()
                                        .border_color(chrome.border)
                                        .cursor_pointer()
                                        .font_family(mono.clone())
                                        .text_size(px(9.0))
                                        .text_color(chrome.text_secondary)
                                        .hover(|s| s.bg(chrome.surface_hover))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |_, _, _, cx| {
                                                crate::artifacts::open_path_in_system(&path);
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .child(lang_text(lang, "Open file", "打开文件")),
                                ),
                        )
                        .when(!h.summary.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(chrome.text_secondary)
                                    .line_clamp(4)
                                    .child(h.summary.clone()),
                            )
                        })
                        .when(!h.git_summary.is_empty(), |d| {
                            d.child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(9.5))
                                    .text_color(chrome.text_muted)
                                    .line_clamp(2)
                                    .child(format!("git · {}", h.git_summary)),
                            )
                        })
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(9.0))
                                .text_color(chrome.text_muted)
                                .truncate()
                                .child(h.artifact_path.clone()),
                        ),
                );
            }
        }

        div()
            .id("workflow-detail-scroll")
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .pr(px(2.0))
            .child(stepper)
            .child(content)
            .into_any_element()
    }

    fn render_swarm_detail(
        &self,
        run: &TeamRun,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.config.language;
        let mono = self.font_family.clone();

        // Shared Board: latest posts first so the active conversation is visible without scrolling.
        let mut board_scroll = div()
            .id("swarm-board-scroll")
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_2();
        if run.board.is_empty() {
            board_scroll = board_scroll.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .py_8()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(chrome.text_secondary)
                            .child(lang_text(lang, "No Board posts yet", "Board 暂无内容")),
                    ),
            );
        } else {
            for post in run.board.iter().rev().take(120) {
                let is_result = post.kind.eq_ignore_ascii_case("result");
                board_scroll = board_scroll.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .p_2p5()
                        .rounded(px(8.0))
                        .bg(if is_result {
                            chrome.accent_soft
                        } else {
                            chrome.surface_raised
                        })
                        .border_1()
                        .border_color(if is_result {
                            chrome.accent_border
                        } else {
                            chrome.border
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(chrome.surface)
                                        .font_family(mono.clone())
                                        .text_size(px(8.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if is_result {
                                            chrome.accent
                                        } else {
                                            chrome.text_secondary
                                        })
                                        .child(post.kind.to_uppercase()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(chrome.text_primary)
                                        .child(post.author.clone()),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(chrome.text_secondary)
                                .child(post.text.clone()),
                        ),
                );
            }
        }

        let board_panel = div()
            .flex_1()
            .min_w(px(230.0))
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .rounded(px(10.0))
            .bg(chrome.surface)
            .border_1()
            .border_color(chrome.border)
            .overflow_hidden()
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(chrome.border)
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(chrome.text_muted)
                            .child(lang_text(lang, "SHARED BOARD", "共享看板")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(chrome.text_muted)
                                    .child(lang_text(lang, "Latest first", "最新在上")),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(chrome.surface_raised)
                                    .font_family(mono.clone())
                                    .text_size(px(9.0))
                                    .text_color(chrome.text_muted)
                                    .child(format!("{}", run.board.len())),
                            ),
                    ),
            )
            .child(board_scroll)
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_2p5()
                    .border_t_1()
                    .border_color(chrome.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(self.team_board_input.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_3()
                            .py_1p5()
                            .rounded(px(6.0))
                            .bg(chrome.accent)
                            .cursor_pointer()
                            .font_family(mono.clone())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(chrome.accent_fg)
                            .hover(|s| s.opacity(0.88))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    let text = this.team_board_input.read(cx).text().to_string();
                                    this.submit_team_board_message(text, window, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(lang_text(lang, "Send", "发送")),
                    ),
            );

        let mut members_scroll = div()
            .id("swarm-members-scroll")
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_y_scroll()
            .p_2p5()
            .flex()
            .flex_col()
            .gap_2();
        if run.members.is_empty() {
            members_scroll = members_scroll.child(
                div()
                    .text_size(px(11.0))
                    .text_color(chrome.text_muted)
                    .child(lang_text(lang, "No members yet.", "暂无成员。")),
            );
        } else {
            for member in &run.members {
                members_scroll =
                    members_scroll.child(self.render_participant_row(member, chrome, cx));
            }
        }

        let members_panel = div()
            .w(px(280.0))
            .flex_shrink_0()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .rounded(px(10.0))
            .bg(chrome.surface)
            .border_1()
            .border_color(chrome.border)
            .overflow_hidden()
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(chrome.border)
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(chrome.text_muted)
                            .child(lang_text(lang, "MEMBERS", "成员")),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(chrome.surface_raised)
                            .font_family(mono.clone())
                            .text_size(px(9.0))
                            .text_color(chrome.text_muted)
                            .child(format!("{}", run.members.len())),
                    ),
            )
            .child(members_scroll);

        let mut wrap = div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .flex_1()
            .min_h(px(0.0));
        if run.status == TeamStatus::Completed {
            wrap = wrap.child(self.render_swarm_closeout(run, chrome, cx));
        }
        wrap.child(
            div()
                .flex()
                .flex_row()
                .gap_3()
                .w_full()
                .flex_1()
                .min_h(px(0.0))
                .child(board_panel)
                .child(members_panel),
        )
        .into_any_element()
    }

    fn render_swarm_closeout(
        &self,
        run: &TeamRun,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.config.language;
        let mono = self.font_family.clone();
        let tokens = chrome.status_tokens();
        let mut branch_actions = div().flex().items_center().gap_2().flex_wrap();
        let mut branch_count = 0usize;
        for member in run
            .members
            .iter()
            .filter(|m| !m.role.eq_ignore_ascii_case("Coordinator"))
        {
            let Some(branch) = member
                .worktree_branch
                .clone()
                .filter(|b| !b.trim().is_empty())
            else {
                continue;
            };
            branch_count += 1;
            if member.branch_merged {
                branch_actions = branch_actions.child(
                    div()
                        .px_2()
                        .py_1()
                        .rounded(px(5.0))
                        .bg(chrome.accent_soft)
                        .border_1()
                        .border_color(chrome.accent_border)
                        .font_family(mono.clone())
                        .text_size(px(9.0))
                        .text_color(chrome.accent)
                        .child(format!(
                            "{} {} ✓",
                            lang_text(lang, "Merged", "已合并"),
                            branch
                        )),
                );
            } else {
                let team_id = run.id.clone();
                let task_id = member.task_id.clone();
                let label = format!(
                    "{} {} · {}",
                    lang_text(lang, "Merge", "合并"),
                    member.display_name(),
                    branch
                );
                branch_actions = branch_actions.child(
                    div()
                        .px_2()
                        .py_1()
                        .rounded(px(5.0))
                        .bg(chrome.surface_raised)
                        .border_1()
                        .border_color(chrome.border)
                        .cursor_pointer()
                        .hover(|st| st.bg(chrome.surface_hover))
                        .font_family(mono.clone())
                        .text_size(px(9.0))
                        .text_color(chrome.text_primary)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.merge_team_member_branch(&team_id, &task_id, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(label),
                );
            }
        }
        let tid_summary = run.id.clone();
        let summary_button = div()
            .px_2()
            .py_1()
            .rounded(px(5.0))
            .bg(chrome.accent)
            .cursor_pointer()
            .hover(|st| st.opacity(0.88))
            .font_family(mono.clone())
            .text_size(px(9.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(chrome.accent_fg)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.open_team_swarm_summary(&tid_summary, cx);
                    cx.stop_propagation();
                }),
            )
            .child(lang_text(lang, "Open Summary", "打开汇总"));
        let mut header_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .w_full()
            .child(
                div().flex().items_center().gap_2().child(
                    div()
                        .font_family(mono.clone())
                        .text_size(px(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.attention)
                        .child(lang_text(lang, "SWARM CLOSEOUT", "SWARM 收口")),
                ),
            )
            .child(summary_button);
        if branch_count == 0 {
            header_row = header_row.child(
                div()
                    .text_size(px(9.5))
                    .text_color(chrome.text_muted)
                    .child(lang_text(lang, "No branches recorded.", "暂无分支记录。")),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .flex_shrink_0()
            .p_2p5()
            .rounded(px(10.0))
            .bg(chrome.surface)
            .border_1()
            .border_color(chrome.border)
            .child(header_row)
            .when(branch_count > 0, |d| d.child(branch_actions))
            .into_any_element()
    }

    fn render_team_question_panel(
        &self,
        run: &TeamRun,
        question: &TeamQuestion,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.config.language;
        let mono = self.font_family.clone();
        let tokens = chrome.status_tokens();
        let mut choices_row = div().flex().items_center().gap_2().flex_wrap().pt_1();
        for choice in &question.choices {
            let team_id = run.id.clone();
            let question_id = question.id.clone();
            let choice_value = choice.clone();
            choices_row = choices_row.child(
                div()
                    .px_3()
                    .py_1p5()
                    .rounded(px(6.0))
                    .bg(chrome.accent)
                    .cursor_pointer()
                    .hover(|st| st.opacity(0.88))
                    .font_family(mono.clone())
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(chrome.accent_fg)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.answer_team_question(
                                &team_id,
                                &question_id,
                                &choice_value,
                                window,
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    )
                    .child(choice.clone()),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .w_full()
            .p_3()
            .rounded(px(8.0))
            .bg(tokens.attention_soft)
            .border_1()
            .border_color(tokens.attention.alpha(0.65))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.attention)
                            .child(lang_text(lang, "DECISION NEEDED", "需要你决定")),
                    )
                    .when(!question.author.trim().is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(9.5))
                                .text_color(chrome.text_muted)
                                .child(question.author.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(chrome.text_primary)
                    .child(question.question.clone()),
            )
            .child(choices_row)
            .into_any_element()
    }

    pub(crate) fn render_team_detail(
        &self,
        run: &TeamRun,
        _stage_width: f32,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lang = self.config.language;
        let mono = self.font_family.clone();
        let tokens = chrome.status_tokens();
        let run_color = match run.status {
            TeamStatus::Running => tokens.running,
            TeamStatus::Waiting => tokens.attention,
            TeamStatus::Completed => tokens.running,
            TeamStatus::Failed => palette::status_danger(),
            TeamStatus::Interrupted => tokens.stopped,
        };
        let (kind_color, kind_bg) = team_kind_colors(run.kind);
        let project_name = self
            .config
            .projects
            .iter()
            .find(|p| p.id == run.project_id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| lang_text(lang, "Missing project", "项目不存在").to_string());
        let tid_stop = run.id.clone();
        let tid_retry = run.id.clone();
        let tid_ack = run.id.clone();
        let notice = run.notice.clone().unwrap_or_default();

        let question_panel = run
            .pending_question
            .as_ref()
            .map(|question| self.render_team_question_panel(run, question, chrome, cx));
        let mut header_actions = div().flex().items_center().gap_2();
        if run.kind == TeamKind::Swarm {
            let tid_summary = run.id.clone();
            header_actions = header_actions.child(Self::render_team_small_button(
                lang_text(lang, "Summary", "汇总"),
                false,
                chrome,
                &mono,
                move |this, _, _, cx| {
                    this.open_team_swarm_summary(&tid_summary, cx);
                    cx.stop_propagation();
                },
                cx,
            ));
        }
        if run.status == TeamStatus::Completed && !run.acknowledged {
            header_actions = header_actions.child(Self::render_team_small_button(
                lang_text(lang, "Mark reviewed", "标记已查看"),
                true,
                chrome,
                &mono,
                move |this, _, _, cx| {
                    this.dismiss_session_attention(&tid_ack, cx);
                    cx.stop_propagation();
                },
                cx,
            ));
        }
        if !run.status.is_active() && run.status != TeamStatus::Completed {
            header_actions = header_actions.child(Self::render_team_small_button(
                lang_text(lang, "Retry", "重试"),
                true,
                chrome,
                &mono,
                move |this, _, window, cx| {
                    this.retry_team_run(&tid_retry, window, cx);
                    cx.stop_propagation();
                },
                cx,
            ));
        }
        if run.status.is_active() {
            header_actions = header_actions.child(Self::render_team_small_button(
                lang_text(lang, "Stop", "停止"),
                false,
                chrome,
                &mono,
                move |this, _, _, cx| {
                    this.stop_team_run(&tid_stop, cx);
                    cx.stop_propagation();
                },
                cx,
            ));
        }

        let brief_path = team::team_artifact_dir(&run.id)
            .join("brief.md")
            .to_string_lossy()
            .to_string();
        let brief_open = brief_path.clone();

        let header = div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .px_1p5()
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(kind_bg)
                            .font_family(mono.clone())
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(kind_color)
                            .child(run.kind.label().to_uppercase()),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(chrome.surface)
                            .font_family(mono.clone())
                            .text_size(px(9.5))
                            .text_color(chrome.text_secondary)
                            .child(project_name),
                    )
                    .child(Self::render_team_status_chip(
                        team_status_label(run.status, lang),
                        run_color,
                        chrome,
                        &mono,
                    ))
                    .child(div().flex_1())
                    .child(header_actions),
            )
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(chrome.text_primary)
                    .line_clamp(2)
                    .child(run.goal.clone()),
            )
            .when(!notice.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .rounded(px(8.0))
                        .bg(chrome.surface)
                        .border_1()
                        .border_color(run_color)
                        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(run_color))
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(10.0))
                                .text_color(chrome.text_primary)
                                .child(notice),
                        ),
                )
            })
            .when_some(question_panel, |d, panel| d.child(panel))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .px_1p5()
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(chrome.surface)
                            .font_family(mono.clone())
                            .text_size(px(9.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(chrome.text_muted)
                            .child("BRIEF"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .font_family(mono.clone())
                            .text_size(px(9.5))
                            .text_color(chrome.text_muted)
                            .truncate()
                            .child(brief_path),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_2()
                            .py_1()
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(chrome.border)
                            .cursor_pointer()
                            .font_family(mono.clone())
                            .text_size(px(9.5))
                            .text_color(chrome.text_secondary)
                            .hover(|s| s.bg(chrome.surface_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |_, _, _, cx| {
                                    crate::artifacts::open_path_in_system(&brief_open);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(lang_text(lang, "Open Brief", "打开 Brief")),
                    ),
            );

        let body = match run.kind {
            TeamKind::Workflow => self.render_workflow_detail(run, chrome, cx),
            TeamKind::Swarm => self.render_swarm_detail(run, chrome, cx),
        };

        div()
            .id("team-detail-root")
            .flex_1()
            .w_full()
            .h_full()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .font_family(mono)
            .child(
                div()
                    .flex_shrink_0()
                    .w_full()
                    .px_5()
                    .pt_4()
                    .pb_3()
                    .border_b_1()
                    .border_color(chrome.border)
                    .child(header),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .px_5()
                    .pt_3()
                    .pb_4()
                    .flex()
                    .child(body),
            )
    }

    /// Combines locally discovered models (from CLI caches/configs & permanent official aliases)
    /// with any models the user has already configured in Breso for `agent_id`.
    pub(crate) fn available_models_for_agent(&self, agent_id: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push_clean = |m: &str| {
            let trimmed = m.trim();
            if !trimmed.is_empty() && !out.iter().any(|x| x == trimmed) {
                out.push(trimmed.to_string());
            }
        };
        for opt in crate::team::model_options(agent_id) {
            push_clean(opt);
        }
        if let Some(list) = self.env.discovered_models.get(agent_id) {
            for m in list {
                push_clean(m);
            }
        }
        for prof in &self.config.auto_route_profiles {
            if prof.agent_id == agent_id {
                push_clean(&prof.model);
            }
        }
        for stage in &self.config.workflow_defaults.stages {
            if stage.agent_id == agent_id {
                push_clean(&stage.model);
            }
        }
        if self.config.swarm_defaults.coordinator_agent == agent_id {
            push_clean(&self.config.swarm_defaults.coordinator_model);
        }
        for rc in &self.config.swarm_defaults.role_configs {
            if rc.agent_id == agent_id {
                push_clean(&rc.model);
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn render_model_dropdown_popover(
        &self,
        scroll_id: &'static str,
        agent_id: &str,
        current_model: &str,
        open_upward: bool,
        custom_input: Option<gpui::Entity<crate::ui::text_input::TextInput>>,
        on_pick: impl Fn(&mut Self, &str, &mut Window, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chrome = self.chrome();
        let lang = self.config.language;
        let mono = self.font_family.clone();
        let options = self.available_models_for_agent(agent_id);
        let current_trimmed = current_model.trim();
        let is_default = current_trimmed.is_empty();

        let mut list = div()
            .id(scroll_id)
            .max_h(px(200.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(1.0));

        let pick_default = on_pick.clone();
        list = list.child(
            div()
                .h(px(26.0))
                .px_2()
                .rounded(px(5.0))
                .bg(if is_default {
                    chrome.accent_soft
                } else {
                    gpui::rgba(0x00000000)
                })
                .cursor_pointer()
                .hover(|s| s.bg(chrome.surface_hover))
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        pick_default(this, "", window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(if is_default {
                            chrome.accent
                        } else {
                            chrome.text_primary
                        })
                        .truncate()
                        .child(lang_text(
                            lang,
                            "Default (CLI current model)",
                            "默认（CLI 当前模型）",
                        )),
                )
                .when(is_default, |d| {
                    d.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(chrome.accent)
                            .child("✓"),
                    )
                }),
        );

        for opt in options {
            let selected = opt == current_trimmed;
            let opt_pick = opt.clone();
            let pick_opt = on_pick.clone();
            list = list.child(
                div()
                    .h(px(26.0))
                    .px_2()
                    .rounded(px(5.0))
                    .bg(if selected {
                        chrome.accent_soft
                    } else {
                        gpui::rgba(0x00000000)
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(chrome.surface_hover))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            pick_opt(this, &opt_pick, window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_size(px(10.5))
                            .text_color(if selected {
                                chrome.accent
                            } else {
                                chrome.text_primary
                            })
                            .truncate()
                            .child(opt),
                    )
                    .when(selected, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(chrome.accent)
                                .child("✓"),
                        )
                    }),
            );
        }

        let mut menu = div()
            .absolute()
            .when(open_upward, |d| d.bottom(px(30.0)))
            .when(!open_upward, |d| d.top(px(30.0)))
            .right(px(0.0))
            .w(px(252.0))
            .occlude()
            .p_1()
            .rounded(px(8.0))
            .bg(chrome.surface_raised)
            .border_1()
            .border_color(chrome.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
            .child(list);

        if let Some(inp) = custom_input {
            menu = menu.child(
                div()
                    .pt_1()
                    .border_t_1()
                    .border_color(chrome.border)
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .px_1p5()
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(chrome.surface)
                            .border_1()
                            .border_color(chrome.border)
                            .child(inp),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_2()
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .bg(chrome.accent_soft)
                            .border_1()
                            .border_color(chrome.accent_border)
                            .cursor_pointer()
                            .text_size(px(10.0))
                            .text_color(chrome.accent)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _w, cx| {
                                    this.workflow_model_picker = None;
                                    this.swarm_model_picker = false;
                                    this.swarm_role_model_picker = None;
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child(lang_text(lang, "OK", "确定")),
                    ),
            );
        }

        gpui::deferred(menu).with_priority(2).into_any_element()
    }

    fn team_mode_chip(label: &'static str, selected: bool, chrome: ThemeChrome) -> gpui::Div {
        div()
            .px_2()
            .py_1()
            .rounded(px(5.0))
            .bg(if selected {
                chrome.accent_soft
            } else {
                chrome.surface
            })
            .border_1()
            .border_color(if selected {
                chrome.accent_border
            } else {
                chrome.border
            })
            .cursor_pointer()
            .hover(|s| s.bg(chrome.surface_hover))
            .text_size(px(10.0))
            .text_color(if selected {
                chrome.accent
            } else {
                chrome.text_secondary
            })
            .child(label)
    }

    fn team_default_actions_row(
        &self,
        kind: TeamKind,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.config.language;
        let save_label = lang_text(lang, "Save as default", "保存为默认");
        let reset_label = lang_text(lang, "Reset default to Auto", "重置默认回 Auto");
        let hint = lang_text(
            lang,
            "Defaults apply to new tasks only",
            "默认配置仅用于新建任务",
        );
        let save_btn = div()
            .px_2()
            .py_1()
            .rounded(px(5.0))
            .bg(chrome.accent_soft)
            .border_1()
            .border_color(chrome.accent_border)
            .cursor_pointer()
            .hover(|s| s.opacity(0.88))
            .text_size(px(10.0))
            .text_color(chrome.accent)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    match kind {
                        TeamKind::Workflow => this.save_workflow_defaults(cx),
                        TeamKind::Swarm => this.save_swarm_defaults(cx),
                    }
                    cx.stop_propagation();
                }),
            )
            .child(save_label);
        let reset_btn = div()
            .px_2()
            .py_1()
            .rounded(px(5.0))
            .bg(chrome.surface)
            .border_1()
            .border_color(chrome.border)
            .cursor_pointer()
            .hover(|s| s.bg(chrome.surface_hover))
            .text_size(px(10.0))
            .text_color(chrome.text_secondary)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    match kind {
                        TeamKind::Workflow => this.reset_workflow_default_to_auto(cx),
                        TeamKind::Swarm => this.reset_swarm_default_to_auto(cx),
                    }
                    cx.stop_propagation();
                }),
            )
            .child(reset_label);
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .pt_1()
            .w_full()
            .child(
                div()
                    .text_size(px(9.5))
                    .text_color(chrome.text_muted)
                    .child(hint),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(save_btn)
                    .child(reset_btn),
            )
            .into_any_element()
    }

    fn render_auto_route_row(
        &self,
        label: &str,
        outcome: &crate::routing::AutoRouteOutcome,
        chrome: ThemeChrome,
        mono: &str,
        lang: UiLanguage,
    ) -> AnyElement {
        let default_model = lang_text(lang, "default model", "默认模型");
        let mut content = div().flex().flex_col().gap(px(1.0)).flex_1().min_w(px(0.0));
        match outcome {
            crate::routing::AutoRouteOutcome::Selected(choice) => {
                let agent = self.team_agent_name(&choice.agent_id);
                let model = choice.model_or_default(default_model);
                content = content.child(
                    div()
                        .font_family(mono.to_string())
                        .text_size(px(10.5))
                        .text_color(chrome.text_primary)
                        .child(format!("{agent} · {model}")),
                );
                let rationale = format!("{} — {}", choice.note, choice.summary);
                content = content.child(
                    div()
                        .text_size(px(9.5))
                        .text_color(chrome.text_muted)
                        .truncate()
                        .child(rationale),
                );
            }
            crate::routing::AutoRouteOutcome::LowConfidence {
                problem,
                candidates,
            } => {
                let names = candidates
                    .iter()
                    .take(2)
                    .map(|candidate| {
                        format!(
                            "{} · {}",
                            self.team_agent_name(&candidate.agent_id),
                            candidate.model_or_default(default_model)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" / ");
                content = content
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(palette::status_attention())
                            .child(format!(
                                "{} {problem}{}{names}",
                                lang_text(lang, "Needs Manual:", "需人工选择："),
                                if names.is_empty() { "" } else { " — " }
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(9.0))
                            .text_color(chrome.text_muted)
                            .child(lang_text(
                                lang,
                                "Auto routing is not confident; switch to Manual or adjust auto_route_profiles.",
                                "自动匹配置信度不足：请切到 Manual 或调整 auto_route_profiles。",
                            )),
                    );
            }
            crate::routing::AutoRouteOutcome::Unavailable { problem } => {
                content = content
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(palette::status_attention())
                            .child(format!(
                                "{} {problem}",
                                lang_text(lang, "Needs Manual:", "需人工选择：")
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(9.0))
                            .text_color(chrome.text_muted)
                            .child(lang_text(
                                lang,
                                "No installed harness has a profile; switch to Manual or add auto_route_profiles.",
                                "已安装 Harness 没有可用能力档案：请切到 Manual 或添加 auto_route_profiles。",
                            )),
                    );
            }
        }
        div()
            .flex()
            .items_start()
            .gap_2()
            .w_full()
            .child(
                div()
                    .w(px(76.0))
                    .flex_shrink_0()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(chrome.text_muted)
                    .child(label.to_string()),
            )
            .child(content)
            .into_any_element()
    }

    fn team_field_label(text: impl Into<String>, chrome: ThemeChrome) -> gpui::Div {
        div()
            .w(px(54.0))
            .flex_shrink_0()
            .text_size(px(10.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(chrome.text_muted)
            .child(text.into())
    }

    fn team_agent_picker_button(
        &self,
        agent_id: &str,
        open: bool,
        chrome: ThemeChrome,
    ) -> gpui::Div {
        let name = if agent_id.trim().is_empty() {
            self.t("Select harness...", "选择 Harness…").to_string()
        } else {
            self.team_agent_name(agent_id)
        };
        div()
            .w(px(140.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .gap_1p5()
            .px_2()
            .py_1p5()
            .rounded(px(6.0))
            .bg(chrome.surface)
            .border_1()
            .border_color(if open {
                chrome.accent_border
            } else {
                chrome.border
            })
            .cursor_pointer()
            .hover(|s| s.bg(chrome.surface_hover))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .min_w(px(0.0))
                    .child(agent_logo(agent_id, 13.0, chrome.text_secondary))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(chrome.text_primary)
                            .truncate()
                            .child(name),
                    ),
            )
            .child(
                div()
                    .text_size(px(9.0))
                    .text_color(chrome.text_muted)
                    .child(if open { "▴" } else { "▾" }),
            )
    }

    fn render_agent_dropdown_popover(
        &self,
        scroll_id: &'static str,
        available: &[String],
        current: &str,
        open_upward: bool,
        on_pick: impl Fn(&mut Self, &str, &mut Window, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chrome = self.chrome();
        let mut list = div()
            .id(scroll_id)
            .max_h(px(200.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(1.0));
        for id in available {
            let id_pick = id.clone();
            let is_current = id == current;
            let pick = on_pick.clone();
            let label = self.team_agent_name(id);
            list = list.child(
                div()
                    .h(px(26.0))
                    .px_2()
                    .rounded(px(5.0))
                    .bg(if is_current {
                        chrome.accent_soft
                    } else {
                        gpui::rgba(0x00000000)
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(chrome.surface_hover))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            pick(this, &id_pick, window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .min_w(px(0.0))
                            .child(agent_logo(
                                id,
                                13.0,
                                if is_current {
                                    chrome.accent
                                } else {
                                    chrome.text_secondary
                                },
                            ))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(if is_current {
                                        chrome.accent
                                    } else {
                                        chrome.text_primary
                                    })
                                    .truncate()
                                    .child(label),
                            ),
                    )
                    .when(is_current, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(chrome.accent)
                                .child("✓"),
                        )
                    }),
            );
        }

        let menu = div()
            .absolute()
            .when(open_upward, |d| d.bottom(px(30.0)))
            .when(!open_upward, |d| d.top(px(30.0)))
            .left(px(0.0))
            .w(px(176.0))
            .occlude()
            .p_1()
            .rounded(px(8.0))
            .bg(chrome.surface_raised)
            .border_1()
            .border_color(chrome.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
            .child(list);

        gpui::deferred(menu).with_priority(2).into_any_element()
    }

    /// Inline Workflow / Swarm setup shown inside the unified New Task modal.
    pub(crate) fn render_new_task_team_config(
        &self,
        kind: TeamKind,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.config.language;
        let mono = self.font_family.clone();
        let available = self.team_available_agent_ids();
        let mut col = div().flex().flex_col().gap_2().w_full();

        match kind {
            TeamKind::Workflow => {
                let manual_mode = !self.workflow_auto_route;
                let mode_row = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .child(Self::team_field_label(
                        lang_text(lang, "Mode", "模式"),
                        chrome,
                    ))
                    .child(
                        Self::team_mode_chip(lang_text(lang, "Auto", "自动"), !manual_mode, chrome)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.workflow_auto_route = true;
                                    this.workflow_picker_stage = None;
                                    this.workflow_model_picker = None;
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            ),
                    )
                    .child(
                        Self::team_mode_chip("Manual", manual_mode, chrome).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.workflow_auto_route = false;
                                this.workflow_picker_stage = None;
                                this.workflow_model_picker = None;
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        ),
                    );
                col = col.child(mode_row);
                if !manual_mode {
                    let outcomes = crate::routing::resolve_workflow_auto(
                        &available,
                        &self.config.auto_route_profiles,
                    );
                    for (i, outcome) in outcomes.iter().enumerate() {
                        col = col.child(self.render_auto_route_row(
                            team::stage_label(i),
                            outcome,
                            chrome,
                            &mono,
                            lang,
                        ));
                    }
                    col = col.child(
                        div()
                            .text_size(px(10.0))
                            .text_color(chrome.text_muted)
                            .child(lang_text(
                                lang,
                                "Deterministic routing · ties require Manual.",
                                "按能力档案确定性路由；同分需手动选择。",
                            )),
                    );
                } else {
                    let stage_count = team::STAGE_COUNT;
                    for i in 0..stage_count {
                        let agent_id = self
                            .workflow_stage_agents
                            .get(i)
                            .cloned()
                            .unwrap_or_else(|| "claude".to_string());
                        let agent_open = self.workflow_picker_stage == Some(i);
                        let model_open = self.workflow_model_picker == Some(i);
                        let mut row = div().flex().items_center().gap_2().w_full().child(
                            Self::team_field_label(
                                format!("{}. {}", i + 1, team::stage_label(i)),
                                chrome,
                            ),
                        );
                        let mut wf_agent_wrap = div().relative().flex_shrink_0().child(
                            self.team_agent_picker_button(&agent_id, agent_open, chrome)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.workflow_picker_stage =
                                            if this.workflow_picker_stage == Some(i) {
                                                None
                                            } else {
                                                Some(i)
                                            };
                                        this.workflow_model_picker = None;
                                        this.swarm_agent_picker = false;
                                        this.swarm_model_picker = false;
                                        this.swarm_role_picker = None;
                                        this.swarm_role_model_picker = None;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }),
                                ),
                        );
                        if agent_open {
                            let available_clone = available.clone();
                            wf_agent_wrap =
                                wf_agent_wrap.child(self.render_agent_dropdown_popover(
                                    "wf-agent-dropdown-scroll",
                                    &available_clone,
                                    &agent_id,
                                    i >= 2,
                                    move |this, picked, _, cx| {
                                        let changed = this
                                            .workflow_stage_agents
                                            .get(i)
                                            .is_none_or(|cur| cur != picked);
                                        if let Some(slot) = this.workflow_stage_agents.get_mut(i) {
                                            *slot = picked.to_string();
                                        }
                                        if changed {
                                            if let Some(inp) = this.workflow_model_inputs.get(i) {
                                                inp.update(cx, |inp, cx| inp.clear(cx));
                                            }
                                        }
                                        this.workflow_picker_stage = None;
                                        cx.notify();
                                    },
                                    cx,
                                ));
                        }
                        row = row.child(wf_agent_wrap);
                        let wf_model_val = self
                            .workflow_model_inputs
                            .get(i)
                            .map(|inp| inp.read(cx).text().trim().to_string())
                            .unwrap_or_default();
                        let wf_model_lbl = if wf_model_val.is_empty() {
                            lang_text(lang, "Default model", "默认模型").to_string()
                        } else {
                            wf_model_val.clone()
                        };
                        let mut wf_model_wrap = div().relative().flex_1().min_w(px(0.0)).child(
                            div()
                                .h(px(26.0))
                                .px_2p5()
                                .rounded(px(6.0))
                                .bg(chrome.surface)
                                .border_1()
                                .border_color(if model_open {
                                    chrome.accent_border
                                } else {
                                    chrome.border
                                })
                                .cursor_pointer()
                                .hover(|s| s.bg(chrome.surface_hover))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_1()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.workflow_model_picker =
                                            if this.workflow_model_picker == Some(i) {
                                                None
                                            } else {
                                                Some(i)
                                            };
                                        this.workflow_picker_stage = None;
                                        this.swarm_agent_picker = false;
                                        this.swarm_model_picker = false;
                                        this.swarm_role_picker = None;
                                        this.swarm_role_model_picker = None;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(if wf_model_val.is_empty() {
                                            chrome.text_muted
                                        } else {
                                            chrome.text_primary
                                        })
                                        .truncate()
                                        .child(wf_model_lbl),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(9.5))
                                        .text_color(chrome.text_muted)
                                        .child(if model_open { "▴" } else { "▾" }),
                                ),
                        );
                        if model_open {
                            let input = self.workflow_model_inputs.get(i).cloned();
                            wf_model_wrap =
                                wf_model_wrap.child(self.render_model_dropdown_popover(
                                    "wf-model-dropdown-scroll",
                                    &agent_id,
                                    &wf_model_val,
                                    i >= 2,
                                    input,
                                    move |this, picked, _, cx| {
                                        if let Some(inp) = this.workflow_model_inputs.get(i) {
                                            inp.update(cx, |inp, cx| {
                                                inp.set_text(picked.to_string(), cx)
                                            });
                                        }
                                        this.workflow_model_picker = None;
                                        cx.notify();
                                    },
                                    cx,
                                ));
                        }
                        row = row.child(wf_model_wrap);
                        if !wf_model_val.is_empty() {
                            if let Some(inp_clear) = self.workflow_model_inputs.get(i).cloned() {
                                row = row.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_2()
                                        .py_1p5()
                                        .rounded(px(6.0))
                                        .bg(chrome.surface)
                                        .border_1()
                                        .border_color(chrome.border)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(chrome.surface_hover))
                                        .text_size(px(10.0))
                                        .text_color(chrome.text_secondary)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                inp_clear.update(cx, |inp, cx| inp.clear(cx));
                                                this.workflow_model_picker = None;
                                                cx.notify();
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .child("✕"),
                                );
                            }
                        }
                        col = col.child(row);
                    }
                }
                col = col.child(self.team_default_actions_row(TeamKind::Workflow, chrome, cx));
            }
            TeamKind::Swarm => {
                let mode = self.swarm_mode;
                let mode_row = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .child(Self::team_field_label(
                        lang_text(lang, "Mode", "模式"),
                        chrome,
                    ))
                    .child(
                        Self::team_mode_chip(
                            lang_text(lang, "Auto", "自动"),
                            mode == SwarmSetupMode::Auto,
                            chrome,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.swarm_mode = SwarmSetupMode::Auto;
                                this.swarm_agent_picker = false;
                                this.swarm_model_picker = false;
                                this.swarm_role_picker = None;
                                this.swarm_role_model_picker = None;
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        ),
                    )
                    .child(
                        Self::team_mode_chip(
                            lang_text(lang, "Coordinator only", "仅配置 Coordinator"),
                            mode == SwarmSetupMode::CoordinatorOnly,
                            chrome,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.swarm_mode = SwarmSetupMode::CoordinatorOnly;
                                this.swarm_agent_picker = false;
                                this.swarm_model_picker = false;
                                this.swarm_role_picker = None;
                                this.swarm_role_model_picker = None;
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        ),
                    )
                    .child(
                        Self::team_mode_chip("Manual", mode == SwarmSetupMode::Manual, chrome)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.swarm_mode = SwarmSetupMode::Manual;
                                    this.swarm_agent_picker = false;
                                    this.swarm_model_picker = false;
                                    this.swarm_role_picker = None;
                                    this.swarm_role_model_picker = None;
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            ),
                    );
                col = col.child(mode_row);
                if mode == SwarmSetupMode::Auto {
                    let plan = crate::routing::resolve_swarm_auto(
                        &available,
                        &self.config.auto_route_profiles,
                    );
                    col = col.child(self.render_auto_route_row(
                        "Coordinator",
                        &plan.coordinator,
                        chrome,
                        &mono,
                        lang,
                    ));
                    for (role, outcome) in &plan.roles {
                        col = col.child(self.render_auto_route_row(
                            role.label(),
                            outcome,
                            chrome,
                            &mono,
                            lang,
                        ));
                    }
                    col = col.child(
                        div()
                            .text_size(px(10.0))
                            .text_color(chrome.text_muted)
                            .child(lang_text(
                                lang,
                                "Deterministic routing · ties require Manual.",
                                "确定性路由；同分需手动选择。",
                            )),
                    );
                } else {
                    let coordinator = self.swarm_lead_agent.clone();
                    let agent_open = self.swarm_agent_picker;
                    let model_open = self.swarm_model_picker;
                    let mut coord_agent_wrap = div().relative().flex_shrink_0().child(
                        self.team_agent_picker_button(&coordinator, agent_open, chrome)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.swarm_agent_picker = !this.swarm_agent_picker;
                                    this.workflow_picker_stage = None;
                                    this.workflow_model_picker = None;
                                    this.swarm_role_picker = None;
                                    this.swarm_role_model_picker = None;
                                    this.swarm_model_picker = false;
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            ),
                    );
                    if agent_open {
                        let available_clone = available.clone();
                        coord_agent_wrap =
                            coord_agent_wrap.child(self.render_agent_dropdown_popover(
                                "swarm-lead-agent-dropdown-scroll",
                                &available_clone,
                                &coordinator,
                                false,
                                move |this, picked, _, cx| {
                                    let changed = this.swarm_lead_agent != picked;
                                    this.swarm_lead_agent = picked.to_string();
                                    if changed {
                                        this.swarm_model_input.update(cx, |inp, cx| inp.clear(cx));
                                    }
                                    this.swarm_agent_picker = false;
                                    cx.notify();
                                },
                                cx,
                            ));
                    }
                    let mut row = div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .w_full()
                        .child(Self::team_field_label(
                            lang_text(lang, "Lead", "主 Agent"),
                            chrome,
                        ))
                        .child(coord_agent_wrap);
                    let coord_model_val = self.swarm_model_input.read(cx).text().trim().to_string();
                    let coord_model_lbl = if coord_model_val.is_empty() {
                        lang_text(lang, "Default model", "默认模型").to_string()
                    } else {
                        coord_model_val.clone()
                    };
                    let mut coord_model_wrap = div().relative().flex_1().min_w(px(0.0)).child(
                        div()
                            .h(px(26.0))
                            .px_2p5()
                            .rounded(px(6.0))
                            .bg(chrome.surface)
                            .border_1()
                            .border_color(if model_open {
                                chrome.accent_border
                            } else {
                                chrome.border
                            })
                            .cursor_pointer()
                            .hover(|s| s.bg(chrome.surface_hover))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.swarm_model_picker = !this.swarm_model_picker;
                                    this.workflow_picker_stage = None;
                                    this.workflow_model_picker = None;
                                    this.swarm_agent_picker = false;
                                    this.swarm_role_picker = None;
                                    this.swarm_role_model_picker = None;
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(if coord_model_val.is_empty() {
                                        chrome.text_muted
                                    } else {
                                        chrome.text_primary
                                    })
                                    .truncate()
                                    .child(coord_model_lbl),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(9.5))
                                    .text_color(chrome.text_muted)
                                    .child(if model_open { "▴" } else { "▾" }),
                            ),
                    );
                    if model_open {
                        coord_model_wrap =
                            coord_model_wrap.child(self.render_model_dropdown_popover(
                                "swarm-lead-model-dropdown-scroll",
                                &coordinator,
                                &coord_model_val,
                                false,
                                Some(self.swarm_model_input.clone()),
                                move |this, picked, _, cx| {
                                    this.swarm_model_input
                                        .update(cx, |inp, cx| inp.set_text(picked.to_string(), cx));
                                    this.swarm_model_picker = false;
                                    cx.notify();
                                },
                                cx,
                            ));
                    }
                    row = row.child(coord_model_wrap);
                    if !coord_model_val.is_empty() {
                        row = row.child(
                            div()
                                .flex_shrink_0()
                                .px_2()
                                .py_1p5()
                                .rounded(px(6.0))
                                .bg(chrome.surface)
                                .border_1()
                                .border_color(chrome.border)
                                .cursor_pointer()
                                .hover(|s| s.bg(chrome.surface_hover))
                                .text_size(px(10.0))
                                .text_color(chrome.text_secondary)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.swarm_model_input.update(cx, |inp, cx| inp.clear(cx));
                                        this.swarm_model_picker = false;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }),
                                )
                                .child("✕"),
                        );
                    }
                    col = col.child(row);
                    if mode == SwarmSetupMode::CoordinatorOnly {
                        let outcomes = crate::routing::resolve_swarm_auto_roles(
                            &available,
                            &self.config.auto_route_profiles,
                        );
                        col = col.child(
                            div()
                                .pt_1()
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(chrome.text_muted)
                                .child(lang_text(
                                    lang,
                                    "MEMBER ROLES · AUTO-ROUTED BY BRESO",
                                    "成员角色 · 由 Breso 自动路由",
                                )),
                        );
                        for (role, outcome) in &outcomes {
                            col = col.child(self.render_auto_route_row(
                                role.label(),
                                outcome,
                                chrome,
                                &mono,
                                lang,
                            ));
                        }
                    } else {
                        col = col.child(
                            div()
                                .pt_1()
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(chrome.text_muted)
                                .child(lang_text(
                                    lang,
                                    "ROLE → HARNESS / MODEL (ASSIGNED BY YOU)",
                                    "角色 → HARNESS / 模型（由你指定）",
                                )),
                        );
                        for (idx, role) in team::SWARM_ROLES.iter().enumerate() {
                            let agent_id =
                                self.swarm_role_agents.get(idx).cloned().unwrap_or_default();
                            let role_open = self.swarm_role_picker == Some(idx);
                            let role_model_open = self.swarm_role_model_picker == Some(idx);
                            let mut role_agent_wrap = div().relative().flex_shrink_0().child(
                                self.team_agent_picker_button(&agent_id, role_open, chrome)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.swarm_role_picker =
                                                if this.swarm_role_picker == Some(idx) {
                                                    None
                                                } else {
                                                    Some(idx)
                                                };
                                            this.swarm_role_model_picker = None;
                                            this.workflow_picker_stage = None;
                                            this.workflow_model_picker = None;
                                            this.swarm_agent_picker = false;
                                            this.swarm_model_picker = false;
                                            cx.notify();
                                            cx.stop_propagation();
                                        }),
                                    ),
                            );
                            if role_open {
                                let available_clone = available.clone();
                                role_agent_wrap =
                                    role_agent_wrap.child(self.render_agent_dropdown_popover(
                                        "swarm-role-agent-dropdown-scroll",
                                        &available_clone,
                                        &agent_id,
                                        idx >= 4,
                                        move |this, picked, _, cx| {
                                            let changed = this
                                                .swarm_role_agents
                                                .get(idx)
                                                .is_none_or(|cur| cur != picked);
                                            if let Some(slot) = this.swarm_role_agents.get_mut(idx)
                                            {
                                                *slot = picked.to_string();
                                            }
                                            if changed {
                                                if let Some(inp) = this.swarm_role_models.get(idx) {
                                                    inp.update(cx, |inp, cx| inp.clear(cx));
                                                }
                                            }
                                            this.swarm_role_picker = None;
                                            cx.notify();
                                        },
                                        cx,
                                    ));
                            }
                            let mut role_row = div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .w_full()
                                .child(
                                    div()
                                        .w(px(76.0))
                                        .flex_shrink_0()
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(chrome.text_muted)
                                        .child(role.label()),
                                )
                                .child(role_agent_wrap);
                            let role_model_val = self
                                .swarm_role_models
                                .get(idx)
                                .map(|inp| inp.read(cx).text().trim().to_string())
                                .unwrap_or_default();
                            let role_model_lbl = if role_model_val.is_empty() {
                                lang_text(lang, "Default model", "默认模型").to_string()
                            } else {
                                role_model_val.clone()
                            };
                            let mut role_model_wrap =
                                div().relative().flex_1().min_w(px(0.0)).child(
                                    div()
                                        .h(px(26.0))
                                        .px_2p5()
                                        .rounded(px(6.0))
                                        .bg(chrome.surface)
                                        .border_1()
                                        .border_color(if role_model_open {
                                            chrome.accent_border
                                        } else {
                                            chrome.border
                                        })
                                        .cursor_pointer()
                                        .hover(|s| s.bg(chrome.surface_hover))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.swarm_role_model_picker =
                                                    if this.swarm_role_model_picker == Some(idx) {
                                                        None
                                                    } else {
                                                        Some(idx)
                                                    };
                                                this.swarm_role_picker = None;
                                                this.workflow_picker_stage = None;
                                                this.workflow_model_picker = None;
                                                this.swarm_agent_picker = false;
                                                this.swarm_model_picker = false;
                                                cx.notify();
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(if role_model_val.is_empty() {
                                                    chrome.text_muted
                                                } else {
                                                    chrome.text_primary
                                                })
                                                .truncate()
                                                .child(role_model_lbl),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(9.5))
                                                .text_color(chrome.text_muted)
                                                .child(if role_model_open { "▴" } else { "▾" }),
                                        ),
                                );
                            if role_model_open {
                                let pick_agent = agent_id.clone();
                                let role_inp = self.swarm_role_models.get(idx).cloned();
                                role_model_wrap =
                                    role_model_wrap.child(self.render_model_dropdown_popover(
                                        "swarm-role-model-dropdown-scroll",
                                        &pick_agent,
                                        &role_model_val,
                                        idx >= 4,
                                        role_inp,
                                        move |this, picked, _, cx| {
                                            if let Some(inp) = this.swarm_role_models.get(idx) {
                                                inp.update(cx, |inp, cx| {
                                                    inp.set_text(picked.to_string(), cx)
                                                });
                                            }
                                            this.swarm_role_model_picker = None;
                                            cx.notify();
                                        },
                                        cx,
                                    ));
                            }
                            role_row = role_row.child(role_model_wrap);
                            if !role_model_val.is_empty() {
                                if let Some(inp_clear) = self.swarm_role_models.get(idx).cloned() {
                                    role_row = role_row.child(
                                        div()
                                            .flex_shrink_0()
                                            .px_2()
                                            .py_1p5()
                                            .rounded(px(6.0))
                                            .bg(chrome.surface)
                                            .border_1()
                                            .border_color(chrome.border)
                                            .cursor_pointer()
                                            .hover(|s| s.bg(chrome.surface_hover))
                                            .text_size(px(10.0))
                                            .text_color(chrome.text_secondary)
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    inp_clear.update(cx, |inp, cx| inp.clear(cx));
                                                    this.swarm_role_model_picker = None;
                                                    cx.notify();
                                                    cx.stop_propagation();
                                                }),
                                            )
                                            .child("✕"),
                                    );
                                }
                            }
                            col = col.child(role_row);
                        }
                        col = col.child(
                            div()
                                .text_size(px(10.0))
                                .text_color(chrome.text_muted)
                                .child(lang_text(
                                    lang,
                                    "Mapping enforced by Breso.",
                                    "映射由 Breso 强制执行。",
                                )),
                        );
                    }
                }
                col = col.child(self.team_default_actions_row(TeamKind::Swarm, chrome, cx));
            }
        }
        col.into_any_element()
    }
}

// Local alias so the button helper reads cleanly without importing gpui::MouseButtonEvent at top.
type MouseButtonEvent = gpui::MouseDownEvent;
