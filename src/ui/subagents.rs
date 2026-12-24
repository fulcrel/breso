use crate::core::launch::{
    follow_up_submission_confirmed, prompt_blocker, FollowUpDeliveryOutcome, PromptBlocker,
    PromptDispatcher, PromptGate,
};
use crate::core::post_turn::{
    self, PostTurnSubagentConfig, SubagentBatch, SubagentRunEntry, SubagentRunStatus,
    TaskSubagentSet, MAX_SUBAGENTS_PER_TASK,
};
use crate::models::{LaunchMode, ProxyMode, SessionStatus, UiLanguage};
use crate::session_manager::{now_epoch_ms, InputOrigin};
use crate::ui::icons::{icon, IconKind};
use crate::ui::workspace::{ActiveModal, BresoWorkspace};
use crate::ui::ThemeChrome;
use gpui::{
    div, prelude::*, px, AnyElement, Context, FontWeight, IntoElement, MouseButton, Pixels, Window,
};
use std::io::{Read, Write};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

impl BresoWorkspace {
    pub(crate) fn subagent_set(&self, main_task_id: &str) -> Option<&TaskSubagentSet> {
        self.subagent_sets
            .iter()
            .find(|s| s.main_task_id == main_task_id)
    }

    pub(crate) fn ensure_subagent_set_mut(&mut self, main_task_id: &str) -> &mut TaskSubagentSet {
        if let Some(idx) = self
            .subagent_sets
            .iter()
            .position(|s| s.main_task_id == main_task_id)
        {
            return &mut self.subagent_sets[idx];
        }
        self.subagent_sets.push(TaskSubagentSet {
            main_task_id: main_task_id.to_string(),
            ..Default::default()
        });
        let last = self.subagent_sets.len() - 1;
        &mut self.subagent_sets[last]
    }

    pub(crate) fn task_supports_subagents(&self, task_id: &str, agent_id: &str) -> bool {
        if agent_id == "shell"
            || self
                .team_runs
                .iter()
                .any(|r| r.id == task_id || r.members.iter().any(|m| m.task_id == task_id))
        {
            return false;
        }
        // Post-turn subagents read desktop-local brief/feedback files, so SSH tasks (and tasks
        // moved into an SSH project) are excluded.
        if let Some(info) = self.session_info_by_id(task_id) {
            if info.target.is_ssh()
                || self
                    .config
                    .projects
                    .iter()
                    .find(|p| p.id == info.project_id)
                    .is_some_and(|p| p.target.is_ssh())
            {
                return false;
            }
        }
        true
    }

    /// `(enabled_count, is_running, paused)` for the topbar Subagents button.
    pub(crate) fn subagent_count_for(&self, main_task_id: &str) -> (usize, bool, bool) {
        match self.subagent_set(main_task_id) {
            Some(set) => (
                set.enabled_subagents().len(),
                set.active_batch_running(),
                set.paused,
            ),
            None => (0, false, false),
        }
    }

    fn resolve_subagent_binary(&self, agent_id: &str) -> Option<String> {
        let preset = self.config.agents.iter().find(|a| a.id == agent_id)?;
        let detected = self
            .env
            .detected_agents
            .iter()
            .find(|d| d.id == agent_id)
            .and_then(|d| d.resolved_path.clone());
        if let Some(path) = detected {
            return Some(path);
        }
        let path_env = std::env::var("PATH").unwrap_or_default();
        crate::platform::resolve_binary_in_path(&preset.command, &path_env)
            .or_else(|| (!preset.command.trim().is_empty()).then(|| preset.command.clone()))
    }

    fn subagent_cancel_key(main_task_id: &str, batch_id: &str, config_id: &str) -> String {
        format!("{main_task_id}:{batch_id}:{config_id}")
    }

    pub(crate) fn open_subagents_modal(&mut self, main_task_id: &str, cx: &mut Context<Self>) {
        let Some(main_agent) = self.session_info_by_id(main_task_id).map(|s| s.agent_id) else {
            return;
        };
        if !self.task_supports_subagents(main_task_id, &main_agent) {
            return;
        }
        let available = self.team_available_agent_ids();
        if self.subagent_draft_agent.is_empty()
            || !available
                .iter()
                .any(|id| id.eq_ignore_ascii_case(&self.subagent_draft_agent))
        {
            self.subagent_draft_agent = available
                .iter()
                .find(|id| *id != &main_agent)
                .or_else(|| available.first())
                .cloned()
                .unwrap_or_else(|| "claude".to_string());
        }
        self.subagent_agent_picker = false;
        self.open_context_menu = None;
        self.proxy_menu_open = false;
        self.external_menu_open = false;
        self.modal = ActiveModal::Subagents {
            main_task_id: main_task_id.to_string(),
        };
        cx.notify();
    }

    fn main_supports_auto_subagents(&self, main_task_id: &str) -> bool {
        let Some(sess) = self.sessions.get(main_task_id) else {
            return false;
        };
        let agent_id = sess.info_snapshot().agent_id;
        self.config
            .agents
            .iter()
            .find(|a| a.id == agent_id)
            .is_some_and(|a| post_turn::supports_deterministic_turn_end(&a.hook_kind))
    }

    pub(crate) fn add_post_turn_subagent(&mut self, main_task_id: &str, cx: &mut Context<Self>) {
        let name = self.subagent_name_input.read(cx).text().trim().to_string();
        let model = self.subagent_model_input.read(cx).text().trim().to_string();
        let prompt = self
            .subagent_prompt_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        let agent_id = self.subagent_draft_agent.trim().to_string();
        let available = self.team_available_agent_ids();
        if agent_id.is_empty()
            || agent_id == "shell"
            || !available
                .iter()
                .any(|id| id.eq_ignore_ascii_case(&agent_id))
        {
            self.set_toast(
                self.t("Select an installed agent harness", "请选择已安装的 Agent"),
                true,
                cx,
            );
            return;
        }
        if !model.is_empty() && crate::team::model_args(&agent_id, &model).is_empty() {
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
        let existing_count = self
            .subagent_set(main_task_id)
            .map(|s| s.subagents.len())
            .unwrap_or(0);
        if existing_count >= MAX_SUBAGENTS_PER_TASK {
            self.set_toast(
                self.t("Maximum 8 subagents per task", "每个任务最多 8 个 Subagent"),
                true,
                cx,
            );
            return;
        }
        let clean_name = if name.is_empty() {
            format!("{} Check", self.team_agent_name(&agent_id))
        } else {
            name
        };
        let cfg = PostTurnSubagentConfig {
            id: format!("sa-{}", &uuid::Uuid::new_v4().to_string()[..8]),
            name: clean_name,
            agent_id,
            model,
            prompt,
            enabled: true,
        };
        self.ensure_subagent_set_mut(main_task_id)
            .subagents
            .push(cfg);
        post_turn::save_sets(&self.subagent_sets);
        self.subagent_name_input.update(cx, |i, cx| i.clear(cx));
        self.subagent_model_input.update(cx, |i, cx| i.clear(cx));
        self.subagent_prompt_input.update(cx, |i, cx| i.clear(cx));
        self.subagent_agent_picker = false;
        cx.notify();
    }

    pub(crate) fn toggle_post_turn_subagent_paused(
        &mut self,
        main_task_id: &str,
        cx: &mut Context<Self>,
    ) {
        let set = self.ensure_subagent_set_mut(main_task_id);
        set.paused = !set.paused;
        post_turn::save_sets(&self.subagent_sets);
        cx.notify();
    }

    pub(crate) fn toggle_post_turn_subagent_enabled(
        &mut self,
        main_task_id: &str,
        config_id: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(set) = self
            .subagent_sets
            .iter_mut()
            .find(|s| s.main_task_id == main_task_id)
        {
            if let Some(cfg) = set.subagents.iter_mut().find(|c| c.id == config_id) {
                cfg.enabled = !cfg.enabled;
                post_turn::save_sets(&self.subagent_sets);
                cx.notify();
            }
        }
    }

    pub(crate) fn remove_post_turn_subagent(
        &mut self,
        main_task_id: &str,
        config_id: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(set) = self
            .subagent_sets
            .iter_mut()
            .find(|s| s.main_task_id == main_task_id)
        {
            set.subagents.retain(|c| c.id != config_id);
            set.bound_sessions.remove(config_id);
            post_turn::save_sets(&self.subagent_sets);
            cx.notify();
        }
    }

    pub(crate) fn cancel_subagent_batch(&mut self, main_task_id: &str, cx: &mut Context<Self>) {
        let mut to_interrupt_keep: Vec<String> = Vec::new();
        let mut to_detach: Vec<(String, String)> = Vec::new();
        let mut cancel_keys: Vec<String> = Vec::new();
        if let Some(set) = self
            .subagent_sets
            .iter_mut()
            .find(|s| s.main_task_id == main_task_id)
        {
            if let Some(batch) = set.last_batch.as_mut() {
                let batch_id = batch.batch_id.clone();
                for entry in &mut batch.entries {
                    if entry.status == SubagentRunStatus::Running {
                        entry.status = SubagentRunStatus::Failed;
                        entry.summary = "Cancelled by user".to_string();
                        if entry.headless && !entry.session_id.is_empty() {
                            to_interrupt_keep.push(entry.session_id.clone());
                        } else if entry.headless {
                            cancel_keys.push(Self::subagent_cancel_key(
                                main_task_id,
                                &batch_id,
                                &entry.config_id,
                            ));
                        } else {
                            to_detach.push((entry.config_id.clone(), entry.session_id.clone()));
                        }
                    }
                }
                batch.feedback_delivered = true;
                batch.feedback_notice = Some("Batch cancelled".to_string());
            }
            for key in cancel_keys {
                if let Some(flag) = self.subagent_cancel_flags.remove(&key) {
                    flag.store(true, Ordering::Release);
                }
            }
            for sid in to_interrupt_keep {
                // Terminal-backed headless run: send Ctrl+C straight into the visible terminal
                // and keep the slot bound so the next run restarts the same nested row.
                if let Some(sess) = self.sessions.get(&sid) {
                    let _ = sess.write_input(b"\x03", InputOrigin::Automation);
                }
            }
            for (cfg_id, sid) in to_detach {
                // Interrupt the cancelled interactive subagent and drop it from reuse so the next batch
                // starts clean and can never submit a stale pasted draft.
                if let Some(sess) = self.sessions.get(&sid) {
                    let _ = sess.write_input(b"\x03", InputOrigin::Automation);
                }
                if set.bound_sessions.get(&cfg_id) == Some(&sid) {
                    set.bound_sessions.remove(&cfg_id);
                }
            }
            post_turn::save_sets(&self.subagent_sets);
            cx.notify();
        }
    }

    pub(crate) fn mark_subagent_entry_done(
        &mut self,
        main_task_id: &str,
        config_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(sess_id) = self
            .subagent_set(main_task_id)
            .and_then(|s| s.last_batch.as_ref())
            .and_then(|b| b.entries.iter().find(|e| e.config_id == config_id))
            .map(|e| e.session_id.clone())
        else {
            return;
        };
        let tail = self
            .sessions
            .get(&sess_id)
            .map(|s| s.tail_plain_text(80))
            .unwrap_or_default();
        if let Some(set) = self
            .subagent_sets
            .iter_mut()
            .find(|s| s.main_task_id == main_task_id)
        {
            if let Some(batch) = set.last_batch.as_mut() {
                if let Some(entry) = batch.entries.iter_mut().find(|e| e.config_id == config_id) {
                    entry.status = SubagentRunStatus::Done;
                    entry.summary = post_turn::sanitize_bounded_text(&tail, 1_400);
                }
            }
        }
        post_turn::save_sets(&self.subagent_sets);
        cx.notify();
    }

    pub(crate) fn start_subagent_batch(
        &mut self,
        main_task_id: &str,
        manual: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(main_sess) = self.sessions.get(main_task_id) else {
            if manual {
                self.set_toast(
                    self.t(
                        "Wake the task before running subagents",
                        "请先唤醒该任务后再运行 Subagents",
                    ),
                    true,
                    cx,
                );
            }
            return;
        };
        let main_info = main_sess.info_snapshot();
        if !self.task_supports_subagents(main_task_id, &main_info.agent_id) {
            return;
        }
        let user_input_seq = main_sess.user_input_seq();
        let main_tail = main_sess.tail_plain_text(120);
        let enabled = self
            .subagent_set(main_task_id)
            .map(TaskSubagentSet::enabled_subagents)
            .unwrap_or_default();
        if enabled.is_empty() {
            if manual {
                self.set_toast(
                    self.t(
                        "Add and enable at least one subagent first",
                        "请先添加并启用至少一个 Subagent",
                    ),
                    true,
                    cx,
                );
            }
            return;
        }
        if self
            .subagent_set(main_task_id)
            .is_some_and(TaskSubagentSet::active_batch_running)
        {
            if manual {
                self.set_toast(
                    self.t(
                        "A subagent batch is already running",
                        "当前已有 Subagent 批次在运行",
                    ),
                    true,
                    cx,
                );
            }
            return;
        }

        let batch_id = format!("b-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let git_short = if !main_info.target.is_ssh() {
            crate::platform::background_command("git")
                .args(["-C", &main_info.cwd, "status", "--short"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let brief = post_turn::build_subagent_brief(
            &main_info.title,
            &main_info.cwd,
            &main_tail,
            &git_short,
        );
        let brief_path = match post_turn::write_brief_file(
            main_task_id,
            &format!("{batch_id}-brief.md"),
            &brief,
        ) {
            Ok(p) => p,
            Err(err) => {
                self.set_toast(format!("Failed writing subagent brief: {err}"), true, cx);
                return;
            }
        };

        let now_ms = now_epoch_ms();
        let mut entries = Vec::new();
        let mut to_inject: Vec<(String, String, String)> = Vec::new();
        let mut to_spawn_headless: Vec<(
            String,
            post_turn::HeadlessExecSpec,
            String,
            String,
            String,
        )> = Vec::new();
        let available = self.team_available_agent_ids();
        let subagent_dir = post_turn::subagent_dir_for_task(main_task_id);

        for cfg in enabled {
            if !available
                .iter()
                .any(|id| id.eq_ignore_ascii_case(&cfg.agent_id))
            {
                entries.push(SubagentRunEntry {
                    config_id: cfg.id,
                    name: cfg.name,
                    agent_id: cfg.agent_id.clone(),
                    model: cfg.model,
                    session_id: String::new(),
                    status: SubagentRunStatus::Failed,
                    started_at_ms: now_ms,
                    summary: format!("Harness '{}' is not installed or hidden", cfg.agent_id),
                    prompted: false,
                    started_after_prompt: false,
                    headless: false,
                    output_path: String::new(),
                    log_path: String::new(),
                    exit_path: String::new(),
                });
                continue;
            }

            let expected_cwd = main_info
                .worktree_path
                .clone()
                .filter(|p| std::path::Path::new(p).is_dir())
                .unwrap_or_else(|| main_info.cwd.clone());

            let prompt = post_turn::build_subagent_prompt(&cfg, &brief_path);
            let output_path_buf = subagent_dir.join(format!("{batch_id}-{}.md", cfg.id));
            let log_path_buf = subagent_dir.join(format!("{batch_id}-{}.log", cfg.id));
            let exit_path_buf = subagent_dir.join(format!("{batch_id}-{}.exit", cfg.id));
            let prompt_path_buf = subagent_dir.join(format!("{batch_id}-{}-prompt.txt", cfg.id));
            let output_path = output_path_buf.to_string_lossy().into_owned();
            let log_path = log_path_buf.to_string_lossy().into_owned();
            let exit_path = exit_path_buf.to_string_lossy().into_owned();

            // Prefer native non-interactive headless execution (codex exec -o / claude -p / agy -p):
            // on Unix run it directly inside a real reusable nested terminal so the user watches
            // live output while Breso collects the clean Markdown result + exact exit code.
            if let Some(binary_path) = self.resolve_subagent_binary(&cfg.agent_id) {
                if let Some(spec) = post_turn::build_headless_spec(
                    &cfg.agent_id,
                    &binary_path,
                    &cfg.model,
                    &expected_cwd,
                    &subagent_dir,
                    &prompt,
                    &output_path_buf,
                ) {
                    #[cfg(unix)]
                    {
                        if post_turn::write_brief_file(
                            main_task_id,
                            &format!("{batch_id}-{}-prompt.txt", cfg.id),
                            &prompt,
                        )
                        .is_ok()
                        {
                            let term_cmd = post_turn::build_unix_terminal_command(
                                &spec,
                                &expected_cwd,
                                &prompt_path_buf,
                                &output_path_buf,
                                &exit_path_buf,
                            );
                            let existing_sid = self
                                .subagent_set(main_task_id)
                                .and_then(|s| s.bound_sessions.get(&cfg.id))
                                .filter(|sid| self.sessions.get(sid).is_some())
                                .cloned();
                            let title = format!("Subagent · {}", cfg.name);
                            let launched_sid = if let Some(sid) = existing_sid {
                                self.restart_subagent_terminal(
                                    &sid,
                                    &main_info.project_id,
                                    &cfg.agent_id,
                                    &title,
                                    &expected_cwd,
                                    &term_cmd,
                                    &main_info.proxy_mode,
                                    main_info.local_proxy_port,
                                    cx,
                                )
                            } else {
                                self.create_task_session_with_cwd(
                                    &main_info.project_id,
                                    &cfg.agent_id,
                                    LaunchMode::Fresh,
                                    Some(title),
                                    Some(term_cmd),
                                    Some(expected_cwd.clone()),
                                    Vec::new(),
                                    false,
                                    window,
                                    cx,
                                )
                            };
                            if let Some(sid) = launched_sid {
                                self.ensure_subagent_set_mut(main_task_id)
                                    .bound_sessions
                                    .insert(cfg.id.clone(), sid.clone());
                                entries.push(SubagentRunEntry {
                                    config_id: cfg.id,
                                    name: cfg.name,
                                    agent_id: cfg.agent_id,
                                    model: cfg.model,
                                    session_id: sid,
                                    status: SubagentRunStatus::Running,
                                    started_at_ms: now_ms,
                                    summary: String::new(),
                                    prompted: true,
                                    started_after_prompt: true,
                                    headless: true,
                                    output_path,
                                    log_path,
                                    exit_path,
                                });
                                continue;
                            }
                        }
                    }

                    to_spawn_headless.push((
                        cfg.id.clone(),
                        spec,
                        expected_cwd.clone(),
                        output_path.clone(),
                        log_path.clone(),
                    ));
                    entries.push(SubagentRunEntry {
                        config_id: cfg.id,
                        name: cfg.name,
                        agent_id: cfg.agent_id,
                        model: cfg.model,
                        session_id: String::new(),
                        status: SubagentRunStatus::Running,
                        started_at_ms: now_ms,
                        summary: String::new(),
                        prompted: true,
                        started_after_prompt: true,
                        headless: true,
                        output_path,
                        log_path,
                        exit_path: String::new(),
                    });
                    continue;
                }
            }

            let reusable_sid = self
                .subagent_set(main_task_id)
                .and_then(|s| s.bound_sessions.get(&cfg.id))
                .filter(|sid| {
                    self.sessions
                        .get(sid)
                        .is_some_and(|s| s.is_live() && s.info_snapshot().cwd == expected_cwd)
                })
                .cloned();

            let sid = if let Some(existing_sid) = reusable_sid {
                existing_sid
            } else {
                let extra_args = crate::team::model_args(&cfg.agent_id, &cfg.model);
                let title = format!("Subagent · {}", cfg.name);
                match self.create_task_session_with_cwd(
                    &main_info.project_id,
                    &cfg.agent_id,
                    LaunchMode::Fresh,
                    Some(title),
                    None,
                    Some(expected_cwd.clone()),
                    extra_args,
                    false,
                    window,
                    cx,
                ) {
                    Some(new_sid) => {
                        self.ensure_subagent_set_mut(main_task_id)
                            .bound_sessions
                            .insert(cfg.id.clone(), new_sid.clone());
                        new_sid
                    }
                    None => {
                        entries.push(SubagentRunEntry {
                            config_id: cfg.id,
                            name: cfg.name,
                            agent_id: cfg.agent_id,
                            model: cfg.model,
                            session_id: String::new(),
                            status: SubagentRunStatus::Failed,
                            started_at_ms: now_ms,
                            summary: "Failed to launch subagent session".to_string(),
                            prompted: false,
                            started_after_prompt: false,
                            headless: false,
                            output_path: String::new(),
                            log_path: String::new(),
                            exit_path: String::new(),
                        });
                        continue;
                    }
                }
            };

            to_inject.push((cfg.id.clone(), sid.clone(), prompt));
            entries.push(SubagentRunEntry {
                config_id: cfg.id,
                name: cfg.name,
                agent_id: cfg.agent_id,
                model: cfg.model,
                session_id: sid,
                status: SubagentRunStatus::Running,
                started_at_ms: now_ms,
                summary: String::new(),
                prompted: false,
                started_after_prompt: false,
                headless: false,
                output_path: String::new(),
                log_path: String::new(),
                exit_path: String::new(),
            });
        }

        let set = self.ensure_subagent_set_mut(main_task_id);
        if !manual {
            set.last_auto_checked_input_seq = Some(user_input_seq);
        }
        let launch_batch_id = batch_id.clone();
        set.last_batch = Some(SubagentBatch {
            batch_id,
            user_input_seq,
            manual,
            started_at_ms: now_ms,
            brief_path,
            feedback_path: String::new(),
            entries,
            feedback_delivered: false,
            feedback_notice: None,
        });
        post_turn::save_sets(&self.subagent_sets);

        let proxy_mode = main_info.proxy_mode.clone();
        let local_proxy_port = main_info.local_proxy_port;
        let no_proxy_rules = self.config.no_proxy_rules.clone();
        for (config_id, spec, cwd, output_path, log_path) in to_spawn_headless {
            self.spawn_headless_subagent(
                main_task_id.to_string(),
                launch_batch_id.clone(),
                config_id,
                spec,
                cwd,
                output_path,
                log_path,
                proxy_mode.clone(),
                local_proxy_port,
                no_proxy_rules.clone(),
                cx,
            );
        }
        for (config_id, sid, prompt) in to_inject {
            self.inject_subagent_prompt(
                main_task_id.to_string(),
                launch_batch_id.clone(),
                config_id,
                sid,
                prompt,
                cx,
            );
        }
        cx.notify();
    }

    #[cfg(unix)]
    #[allow(clippy::too_many_arguments)]
    fn restart_subagent_terminal(
        &self,
        session_id: &str,
        project_id: &str,
        agent_id: &str,
        title: &str,
        cwd: &str,
        initial_command: &str,
        proxy_mode: &ProxyMode,
        local_proxy_port: Option<u16>,
        cx: &Context<Self>,
    ) -> Option<String> {
        let agent = self
            .config
            .agents
            .iter()
            .find(|a| a.id == agent_id)?
            .clone();
        let (cols, rows) = self.terminal_view.read(cx).grid_dims();
        let ca_cert_path = crate::proxy_router::resolve_route_policy(
            proxy_mode,
            &self.config,
            &self.env.system_proxy,
        )
        .ok()
        .and_then(|(_, ca)| ca);
        let req = crate::session_manager::SpawnSessionRequest {
            session_id: session_id.to_string(),
            project_id: project_id.to_string(),
            cwd: cwd.to_string(),
            target: crate::models::WorkspaceTarget::Local,
            worktree_path: None,
            worktree_branch: None,
            pinned_cwd: Some(cwd.to_string()),
            shell: self.effective_shell(),
            agent,
            override_args: None,
            title: title.to_string(),
            custom_title: true,
            initial_command: Some(initial_command.to_string()),
            proxy_mode: proxy_mode.clone(),
            local_proxy_port,
            no_proxy_rules: self.config.no_proxy_rules.clone(),
            ca_cert_path,
            cols,
            rows,
            all_agents: self.config.agents.clone(),
            hook_endpoint: None,
            recreate_tmux: false,
        };
        self.sessions
            .spawn_or_restart(req, false)
            .ok()
            .map(|s| s.info_snapshot().id)
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_headless_subagent(
        &mut self,
        main_task_id: String,
        batch_id: String,
        config_id: String,
        spec: post_turn::HeadlessExecSpec,
        cwd: String,
        output_path: String,
        log_path: String,
        proxy_mode: ProxyMode,
        local_proxy_port: Option<u16>,
        no_proxy_rules: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let cancel_key = Self::subagent_cancel_key(&main_task_id, &batch_id, &config_id);
        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.subagent_cancel_flags
            .insert(cancel_key.clone(), Arc::clone(&cancel_flag));

        let ca_cert_path = crate::proxy_router::resolve_route_policy(
            &proxy_mode,
            &self.config,
            &self.env.system_proxy,
        )
        .ok()
        .and_then(|(_, ca)| ca);

        cx.spawn(async move |weak, cx| {
            let cancel_bg = Arc::clone(&cancel_flag);
            let output_bg = output_path.clone();
            let log_bg = log_path.clone();
            let (status, summary) = cx
                .background_executor()
                .spawn(async move {
                    run_headless_subagent_blocking(
                        spec,
                        &cwd,
                        &output_bg,
                        &log_bg,
                        proxy_mode,
                        local_proxy_port,
                        &no_proxy_rules,
                        ca_cert_path.as_deref(),
                        cancel_bg,
                    )
                })
                .await;

            let mut deliver_main = false;
            let _ = weak.update(cx, |this, cx| {
                this.subagent_cancel_flags.remove(&cancel_key);
                if let Some(set) = this
                    .subagent_sets
                    .iter_mut()
                    .find(|s| s.main_task_id == main_task_id)
                {
                    if let Some(batch) = set.last_batch.as_mut().filter(|b| b.batch_id == batch_id)
                    {
                        if let Some(entry) = batch.entries.iter_mut().find(|e| {
                            e.config_id == config_id && e.status == SubagentRunStatus::Running
                        }) {
                            entry.status = status;
                            entry.summary = post_turn::sanitize_bounded_text(
                                &summary,
                                post_turn::MAX_SUMMARY_PREVIEW_CHARS,
                            );
                        }
                        if batch.all_settled()
                            && !batch.feedback_delivered
                            && batch.feedback_path.is_empty()
                            && batch.feedback_notice.is_none()
                        {
                            let md = post_turn::build_feedback_markdown(batch);
                            match post_turn::write_brief_file(
                                &main_task_id,
                                &format!("{}-feedback.md", batch.batch_id),
                                &md,
                            ) {
                                Ok(path) => {
                                    batch.feedback_path = path;
                                    deliver_main = true;
                                }
                                Err(e) => {
                                    batch.feedback_notice =
                                        Some(format!("Failed writing feedback brief: {e}"));
                                }
                            }
                        }
                    }
                }
                post_turn::save_sets(&this.subagent_sets);
                if deliver_main {
                    this.deliver_subagent_feedback_to_main(&main_task_id, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn inject_subagent_prompt(
        &mut self,
        main_task_id: String,
        batch_id: String,
        config_id: String,
        task_id: String,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        let sessions = Arc::clone(&self.sessions);
        let lane = self
            .followup_lanes
            .entry(task_id.clone())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone();
        cx.spawn(async move |weak, cx| {
            let _lane_guard = lane.lock().await;
            let mut dispatcher = PromptDispatcher::new(now_epoch_ms(), 20_000);
            let mut outcome = FollowUpDeliveryOutcome::Unconfirmed;
            let clean = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
            let prefix: String = clean.chars().take(24).collect();

            let mut ready = false;
            for _ in 0..80 {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let Some(sess) = sessions.get(&task_id) else {
                    outcome = FollowUpDeliveryOutcome::NotLive;
                    break;
                };
                if !sess.is_live() {
                    outcome = FollowUpDeliveryOutcome::NotLive;
                    break;
                }
                let info = sess.info_snapshot();
                let digest = sess.digest();
                match dispatcher.on_observe(&info, &digest, now_epoch_ms()) {
                    PromptGate::Send => {
                        ready = true;
                        break;
                    }
                    PromptGate::Timeout | PromptGate::AlreadySent => break,
                    PromptGate::Wait => {}
                }
            }

            if ready {
                let still_active = weak
                    .update(cx, |this, _cx| {
                        this.subagent_set(&main_task_id)
                            .and_then(|s| s.last_batch.as_ref())
                            .filter(|b| b.batch_id == batch_id)
                            .and_then(|b| b.entries.iter().find(|e| e.config_id == config_id))
                            .is_some_and(|e| e.status == SubagentRunStatus::Running)
                    })
                    .unwrap_or(false);
                if !still_active {
                    return;
                }
                let Some(sess) = sessions.get(&task_id) else {
                    return;
                };
                let info = sess.info_snapshot();
                let digest = sess.digest();
                let tail = sess.tail_plain_text(40);
                let run_id_before = sess.run_id();
                if let Some(blocker) = prompt_blocker(&info.status, digest.attention_kind, &tail) {
                    outcome = FollowUpDeliveryOutcome::blocker(blocker);
                } else {
                    let prior_status = info.status;
                    let prior_since = digest.status_since_ms;
                    if let Err(e) = sess.write_input(clean.as_bytes(), InputOrigin::Automation) {
                        outcome = FollowUpDeliveryOutcome::NotLive;
                        let _ = e;
                    } else {
                        for _ in 0..6 {
                            cx.background_executor()
                                .timer(Duration::from_millis(450))
                                .await;
                            let entry_still_running = weak
                                .update(cx, |this, _cx| {
                                    this.subagent_set(&main_task_id)
                                        .and_then(|s| s.last_batch.as_ref())
                                        .filter(|b| b.batch_id == batch_id)
                                        .and_then(|b| {
                                            b.entries.iter().find(|e| e.config_id == config_id)
                                        })
                                        .is_some_and(|e| e.status == SubagentRunStatus::Running)
                                })
                                .unwrap_or(false);
                            if !entry_still_running {
                                return;
                            }
                            let Some(sess) = sessions.get(&task_id) else {
                                break;
                            };
                            if sess.run_id() != run_id_before {
                                outcome = FollowUpDeliveryOutcome::NotLive;
                                break;
                            }
                            let info = sess.info_snapshot();
                            let digest = sess.digest();
                            let tail = sess.tail_plain_text(40);
                            if let Some(blocker) =
                                prompt_blocker(&info.status, digest.attention_kind, &tail)
                            {
                                outcome = FollowUpDeliveryOutcome::blocker(blocker);
                                break;
                            }
                            let _ = sess.write_input(b"\r", InputOrigin::Automation);
                            cx.background_executor()
                                .timer(Duration::from_millis(450))
                                .await;
                            let Some(sess) = sessions.get(&task_id) else {
                                break;
                            };
                            let info = sess.info_snapshot();
                            let digest = sess.digest();
                            if follow_up_submission_confirmed(
                                &prior_status,
                                prior_since,
                                &info.status,
                                digest.status_since_ms,
                            ) {
                                outcome = FollowUpDeliveryOutcome::Submitted;
                                break;
                            }
                            if !sess.tail_plain_text(160).contains(&prefix) {
                                break;
                            }
                        }
                    }
                }
            }

            let _ = weak.update(cx, |this, cx| {
                if let Some(set) = this
                    .subagent_sets
                    .iter_mut()
                    .find(|s| s.main_task_id == main_task_id)
                {
                    if let Some(batch) = set.last_batch.as_mut().filter(|b| b.batch_id == batch_id)
                    {
                        if let Some(entry) = batch.entries.iter_mut().find(|e| {
                            e.config_id == config_id && e.status == SubagentRunStatus::Running
                        }) {
                            entry.prompted = true;
                            if outcome != FollowUpDeliveryOutcome::Submitted {
                                entry.status = SubagentRunStatus::Failed;
                                entry.summary = match outcome {
                                    FollowUpDeliveryOutcome::BlockedApproval => {
                                        "Blocked: subagent waiting for approval".to_string()
                                    }
                                    FollowUpDeliveryOutcome::BlockedDialog => {
                                        "Blocked: subagent has an open dialog".to_string()
                                    }
                                    FollowUpDeliveryOutcome::NotLive => {
                                        "Subagent session is not running".to_string()
                                    }
                                    _ => "Could not confirm prompt submission — open terminal"
                                        .to_string(),
                                };
                            }
                        }
                    }
                }
                post_turn::save_sets(&this.subagent_sets);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn deliver_subagent_feedback_to_main(
        &mut self,
        main_task_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some((batch_id, feedback_prompt, main_sid)) = self
            .subagent_set(main_task_id)
            .and_then(|s| s.last_batch.as_ref())
            .filter(|b| !b.feedback_path.is_empty())
            .map(|b| {
                (
                    b.batch_id.clone(),
                    post_turn::build_main_feedback_prompt(b),
                    main_task_id.to_string(),
                )
            })
        else {
            return;
        };
        let Some(sess) = self.sessions.get(&main_sid) else {
            return;
        };
        if !self.task_supports_subagents(&main_sid, &sess.info_snapshot().agent_id) {
            return;
        }
        if !sess.is_live() {
            if let Some(set) = self
                .subagent_sets
                .iter_mut()
                .find(|s| s.main_task_id == main_task_id)
            {
                if let Some(batch) = set.last_batch.as_mut() {
                    batch.feedback_notice =
                        Some("Main session is stopped — open it to send feedback".to_string());
                }
            }
            cx.notify();
            return;
        }
        let info = sess.info_snapshot();
        let digest = sess.digest();
        let tail = sess.tail_plain_text(40);
        if let Some(blocker) = prompt_blocker(&info.status, digest.attention_kind, &tail) {
            let msg = match blocker {
                PromptBlocker::Approval => {
                    "Main agent is waiting for approval — feedback held until cleared"
                }
                PromptBlocker::Dialog => {
                    "Main agent has an open dialog — feedback held until cleared"
                }
            };
            if let Some(set) = self
                .subagent_sets
                .iter_mut()
                .find(|s| s.main_task_id == main_task_id)
            {
                if let Some(batch) = set.last_batch.as_mut() {
                    batch.feedback_notice = Some(msg.to_string());
                }
            }
            self.set_toast(msg, true, cx);
            cx.notify();
            return;
        }

        let sessions = Arc::clone(&self.sessions);
        let lane = self
            .followup_lanes
            .entry(main_sid.clone())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone();
        let main_key = main_task_id.to_string();
        cx.spawn(async move |weak, cx| {
            let _guard = lane.lock().await;
            let batch_still_current = weak
                .update(cx, |this, _cx| {
                    this.subagent_set(&main_key)
                        .and_then(|s| s.last_batch.as_ref())
                        .is_some_and(|b| b.batch_id == batch_id)
                })
                .unwrap_or(false);
            if !batch_still_current {
                return;
            }
            let Some(sess) = sessions.get(&main_sid) else {
                return;
            };
            let run_id_before = sess.run_id();
            let info = sess.info_snapshot();
            let digest = sess.digest();
            let mut notice: Option<String> = None;
            let mut delivered = false;
            if let Some(blocker) = prompt_blocker(
                &info.status,
                digest.attention_kind,
                &sess.tail_plain_text(40),
            ) {
                notice = Some(match blocker {
                    PromptBlocker::Approval => {
                        "Main agent is waiting for approval — press Send feedback later".to_string()
                    }
                    PromptBlocker::Dialog => {
                        "Main agent has an open dialog — press Send feedback later".to_string()
                    }
                });
            } else if let Err(e) =
                sess.write_input(feedback_prompt.as_bytes(), InputOrigin::Automation)
            {
                notice = Some(format!("Failed sending feedback to main agent: {e}"));
            } else {
                cx.background_executor()
                    .timer(Duration::from_millis(450))
                    .await;
                let batch_still_current = weak
                    .update(cx, |this, _cx| {
                        this.subagent_set(&main_key)
                            .and_then(|s| s.last_batch.as_ref())
                            .is_some_and(|b| b.batch_id == batch_id)
                    })
                    .unwrap_or(false);
                if !batch_still_current {
                    return;
                }
                if let Some(sess) = sessions.get(&main_sid) {
                    if sess.run_id() != run_id_before {
                        notice = Some(
                            "Main agent restarted before feedback Enter — press Send feedback again"
                                .to_string(),
                        );
                    } else {
                        let info = sess.info_snapshot();
                        let digest = sess.digest();
                        if let Some(blocker) = prompt_blocker(
                            &info.status,
                            digest.attention_kind,
                            &sess.tail_plain_text(40),
                        ) {
                            notice = Some(match blocker {
                                PromptBlocker::Approval => {
                                    "Main agent is waiting for approval — press Send feedback later"
                                        .to_string()
                                }
                                PromptBlocker::Dialog => {
                                    "Main agent has an open dialog — press Send feedback later"
                                        .to_string()
                                }
                            });
                        } else if let Err(e) = sess.write_input(b"\r", InputOrigin::Automation) {
                            notice = Some(format!("Failed submitting feedback Enter: {e}"));
                        } else {
                            delivered = true;
                        }
                    }
                } else {
                    notice = Some("Main agent session exited before feedback submit".to_string());
                }
            }
            let _ = weak.update(cx, |this, cx| {
                if let Some(set) = this
                    .subagent_sets
                    .iter_mut()
                    .find(|s| s.main_task_id == main_key)
                {
                    if let Some(batch) = set.last_batch.as_mut().filter(|b| b.batch_id == batch_id)
                    {
                        batch.feedback_delivered = delivered;
                        batch.feedback_notice = notice.clone();
                    }
                }
                post_turn::save_sets(&this.subagent_sets);
                if let Some(msg) = notice {
                    this.set_toast(msg, true, cx);
                } else if delivered {
                    this.set_toast(
                        this.t(
                            "Post-turn subagent feedback queued for main agent",
                            "已将 Subagent 汇总反馈放入主 Agent 输入队列",
                        ),
                        false,
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn tick_post_turn_subagents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.subagent_sets.is_empty() {
            return;
        }
        let now_ms = now_epoch_ms();
        let mut to_auto_start: Vec<String> = Vec::new();
        let mut to_deliver: Vec<String> = Vec::new();
        let mut dirty = false;

        let ids: Vec<String> = self
            .subagent_sets
            .iter()
            .map(|s| s.main_task_id.clone())
            .collect();

        for main_id in &ids {
            let supports_auto = self.main_supports_auto_subagents(main_id);
            let main_state = self.sessions.get(main_id).map(|s| {
                let info = s.info_snapshot();
                let digest = s.digest();
                let seq = s.user_input_seq();
                (info.status, digest.attention_kind, seq, seq > 0)
            });
            let Some(set) = self
                .subagent_sets
                .iter_mut()
                .find(|s| s.main_task_id == *main_id)
            else {
                continue;
            };

            if let Some(batch) = set.last_batch.as_mut() {
                for entry in &mut batch.entries {
                    if entry.status != SubagentRunStatus::Running {
                        continue;
                    }
                    if entry.headless {
                        // Terminal-backed headless run: complete strictly on the exact `.exit` marker
                        // file (or session termination) — NO hard timeout, NO screen scraping.
                        if !entry.exit_path.is_empty() {
                            if let Ok(raw_rc) = std::fs::read_to_string(&entry.exit_path) {
                                let rc = raw_rc.trim().parse::<i32>().unwrap_or(1);
                                let mut out = if !entry.output_path.is_empty() {
                                    post_turn::read_headless_output(
                                        Some(std::path::Path::new(&entry.output_path)),
                                        b"",
                                        b"",
                                        rc == 0,
                                    )
                                } else {
                                    String::new()
                                };
                                if out.is_empty() && rc != 0 {
                                    if let Some(sess) = self.sessions.get(&entry.session_id) {
                                        out = post_turn::sanitize_bounded_text(
                                            &sess.tail_plain_text(80),
                                            post_turn::MAX_SUMMARY_PREVIEW_CHARS,
                                        );
                                    }
                                }
                                if rc == 0 && !out.is_empty() {
                                    entry.status = SubagentRunStatus::Done;
                                    entry.summary = post_turn::sanitize_bounded_text(
                                        &out,
                                        post_turn::MAX_SUMMARY_PREVIEW_CHARS,
                                    );
                                } else {
                                    entry.status = SubagentRunStatus::Failed;
                                    entry.summary = if out.is_empty() {
                                        format!("Subagent exited with code {rc}")
                                    } else {
                                        post_turn::sanitize_bounded_text(
                                            &format!("Subagent failed (exit code {rc}):\n{out}"),
                                            post_turn::MAX_SUMMARY_PREVIEW_CHARS,
                                        )
                                    };
                                }
                                dirty = true;
                            } else if let Some(sess) = self.sessions.get(&entry.session_id) {
                                let info = sess.info_snapshot();
                                if !sess.is_live()
                                    || matches!(
                                        info.status,
                                        SessionStatus::Stopped | SessionStatus::Exited
                                    )
                                {
                                    entry.status = SubagentRunStatus::Failed;
                                    let tail = post_turn::sanitize_bounded_text(
                                        &sess.tail_plain_text(80),
                                        post_turn::MAX_SUMMARY_PREVIEW_CHARS,
                                    );
                                    entry.summary = if tail.is_empty() {
                                        "Session exited before finishing".to_string()
                                    } else {
                                        tail
                                    };
                                    dirty = true;
                                }
                            }
                        }
                        continue;
                    }
                    if !entry.prompted {
                        continue;
                    }
                    let elapsed_ms = now_ms.saturating_sub(entry.started_at_ms);
                    if let Some(sess) = self.sessions.get(&entry.session_id) {
                        let info = sess.info_snapshot();
                        let digest = sess.digest();
                        if info.status == SessionStatus::Running {
                            entry.started_after_prompt = true;
                        } else if info.status == SessionStatus::Attention
                            && digest.attention_kind
                                == Some(crate::models::AttentionKind::TurnFinished)
                            && (entry.started_after_prompt || elapsed_ms >= 4_000)
                        {
                            entry.status = SubagentRunStatus::Done;
                            entry.summary = post_turn::sanitize_bounded_text(
                                &sess.tail_plain_text(160),
                                post_turn::MAX_SUMMARY_PREVIEW_CHARS,
                            );
                            dirty = true;
                        } else if !sess.is_live()
                            || matches!(info.status, SessionStatus::Stopped | SessionStatus::Exited)
                        {
                            entry.status = SubagentRunStatus::Failed;
                            let tail = post_turn::sanitize_bounded_text(
                                &sess.tail_plain_text(160),
                                post_turn::MAX_SUMMARY_PREVIEW_CHARS,
                            );
                            entry.summary = if tail.is_empty() {
                                "Session exited before finishing".to_string()
                            } else {
                                tail
                            };
                            dirty = true;
                        }
                    } else {
                        entry.status = SubagentRunStatus::Failed;
                        entry.summary = "Subagent session unavailable".to_string();
                        dirty = true;
                    }
                }

                if batch.all_settled()
                    && !batch.feedback_delivered
                    && batch.feedback_path.is_empty()
                    && batch.feedback_notice.is_none()
                {
                    let md = post_turn::build_feedback_markdown(batch);
                    match post_turn::write_brief_file(
                        main_id,
                        &format!("{}-feedback.md", batch.batch_id),
                        &md,
                    ) {
                        Ok(path) => {
                            batch.feedback_path = path;
                            dirty = true;
                            to_deliver.push(main_id.clone());
                        }
                        Err(e) => {
                            batch.feedback_notice =
                                Some(format!("Failed writing feedback brief: {e}"));
                            dirty = true;
                        }
                    }
                }
            } else if let Some((ref status, kind, seq, had_user)) = main_state {
                if post_turn::should_auto_trigger_batch(
                    set,
                    supports_auto,
                    status,
                    kind,
                    seq,
                    had_user,
                ) {
                    to_auto_start.push(main_id.clone());
                }
            }

            if set.last_batch.is_some() && !set.active_batch_running() {
                if let Some((ref status, kind, seq, had_user)) = main_state {
                    if post_turn::should_auto_trigger_batch(
                        set,
                        supports_auto,
                        status,
                        kind,
                        seq,
                        had_user,
                    ) {
                        to_auto_start.push(main_id.clone());
                    }
                }
            }
        }

        if dirty {
            post_turn::save_sets(&self.subagent_sets);
            cx.notify();
        }
        for main_id in to_deliver {
            self.deliver_subagent_feedback_to_main(&main_id, cx);
        }
        for main_id in to_auto_start {
            self.start_subagent_batch(&main_id, false, window, cx);
        }
    }

    pub(crate) fn render_subagents_modal(
        &self,
        main_task_id: &str,
        max_w: Pixels,
        max_h: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let chrome: ThemeChrome = self.chrome();
        let lang: UiLanguage = self.config.language;
        let tokens = chrome.status_tokens();
        let supports_auto = self.main_supports_auto_subagents(main_task_id);
        let set_opt = self.subagent_set(main_task_id);
        let paused = set_opt.is_some_and(|s| s.paused);
        let subagents = set_opt.map(|s| s.subagents.clone()).unwrap_or_default();
        let last_batch = set_opt.and_then(|s| s.last_batch.clone());
        let batch_running = last_batch.as_ref().is_some_and(SubagentBatch::is_running);
        let available = self.team_available_agent_ids();

        let tid_pause = main_task_id.to_string();
        let tid_run = main_task_id.to_string();
        let tid_add = main_task_id.to_string();
        let tid_cancel = main_task_id.to_string();
        let tid_send = main_task_id.to_string();

        let mut list = div().flex().flex_col().gap_1p5();
        if subagents.is_empty() {
            list = list.child(
                div()
                    .p_3()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(chrome.border)
                    .text_size(px(11.5))
                    .text_color(chrome.text_muted)
                    .child(lang.t(
                        "No post-turn subagents yet. Add one below to check plans, assumptions, or code after each main turn.",
                        "尚未配置后置 Subagent。在下方添加后，会在主 Agent 每轮完成时运行并汇总反馈。",
                    )),
            );
        } else {
            for cfg in &subagents {
                let tid_t = main_task_id.to_string();
                let tid_r = main_task_id.to_string();
                let cid_t = cfg.id.clone();
                let cid_r = cfg.id.clone();
                let entry = last_batch
                    .as_ref()
                    .and_then(|b| b.entries.iter().find(|e| e.config_id == cfg.id));
                let agent_name = self.team_agent_name(&cfg.agent_id);
                let model_lbl = if cfg.model.trim().is_empty() {
                    lang.t("default", "默认").to_string()
                } else {
                    cfg.model.clone()
                };
                let prompt_preview = if cfg.prompt.trim().is_empty() {
                    post_turn::default_readonly_prompt().to_string()
                } else {
                    cfg.prompt.trim().to_string()
                };

                let mut row = div()
                    .p_2p5()
                    .rounded(px(8.0))
                    .bg(chrome.surface)
                    .border_1()
                    .border_color(chrome.border)
                    .flex()
                    .flex_col()
                    .gap_1();

                let mut head = div().flex().items_center().justify_between().gap_2().child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .px_1p5()
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(if cfg.enabled {
                                    chrome.accent_border
                                } else {
                                    chrome.border
                                })
                                .bg(if cfg.enabled {
                                    chrome.accent_soft
                                } else {
                                    gpui::rgba(0x00000000)
                                })
                                .cursor_pointer()
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if cfg.enabled {
                                    chrome.accent
                                } else {
                                    chrome.text_muted
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.toggle_post_turn_subagent_enabled(&tid_t, &cid_t, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(if cfg.enabled {
                                    lang.t("On", "启用")
                                } else {
                                    lang.t("Off", "停用")
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(chrome.text_primary)
                                .truncate()
                                .child(cfg.name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(chrome.text_muted)
                                .child(format!("{agent_name} · {model_lbl}")),
                        ),
                );

                let mut actions = div().flex().items_center().gap_1p5().flex_shrink_0();
                if let Some(ent) = entry {
                    let st_color = match ent.status {
                        SubagentRunStatus::Running => tokens.starting,
                        SubagentRunStatus::Done => tokens.running,
                        SubagentRunStatus::Failed | SubagentRunStatus::TimedOut => tokens.attention,
                    };
                    let st_label = if ent.status == SubagentRunStatus::Running {
                        let elapsed = post_turn::format_elapsed_short(
                            now_epoch_ms().saturating_sub(ent.started_at_ms),
                        );
                        format!("{} · {elapsed}", ent.status.label())
                    } else {
                        ent.status.label().to_string()
                    };
                    actions = actions.child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(st_color)
                            .child(st_label),
                    );
                    if !ent.session_id.is_empty() {
                        let open_sid = ent.session_id.clone();
                        actions = actions.child(
                            div()
                                .px_1p5()
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(chrome.border)
                                .cursor_pointer()
                                .text_size(px(9.5))
                                .text_color(chrome.text_secondary)
                                .hover(|s| s.bg(chrome.surface_hover))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        this.close_modal(window, cx);
                                        this.select_session(&open_sid, window, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(lang.t("Open", "打开")),
                        );
                    }
                    if !ent.output_path.is_empty() && ent.status.is_terminal() {
                        let out_path = ent.output_path.clone();
                        actions = actions.child(
                            div()
                                .px_1p5()
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(chrome.border)
                                .cursor_pointer()
                                .text_size(px(9.5))
                                .text_color(chrome.text_secondary)
                                .hover(|s| s.bg(chrome.surface_hover))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _w, cx| {
                                        this.open_file_preview(&out_path, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(lang.t("Preview", "预览")),
                        );
                    }
                    if ent.status == SubagentRunStatus::Running && !ent.headless {
                        let tid_d = main_task_id.to_string();
                        let cid_d = cfg.id.clone();
                        actions = actions.child(
                            div()
                                .px_1p5()
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(tokens.attention_border)
                                .cursor_pointer()
                                .text_size(px(9.5))
                                .text_color(tokens.attention)
                                .hover(|s| s.bg(tokens.attention_soft))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.mark_subagent_entry_done(&tid_d, &cid_d, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(lang.t("Mark done", "标记完成")),
                        );
                    }
                }
                actions = actions.child(
                    div()
                        .px_1p5()
                        .py(px(1.5))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .text_size(px(10.0))
                        .text_color(chrome.text_muted)
                        .hover(|s| s.bg(chrome.surface_hover))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.remove_post_turn_subagent(&tid_r, &cid_r, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child("✕"),
                );
                head = head.child(actions);

                row = row.child(head).child(
                    div()
                        .text_size(px(10.5))
                        .text_color(chrome.text_muted)
                        .truncate()
                        .child(prompt_preview),
                );
                if let Some(ent) = entry.filter(|e| !e.summary.is_empty() && e.status.is_terminal())
                {
                    let first_line = ent.summary.lines().next().unwrap_or("").trim().to_string();
                    if !first_line.is_empty() {
                        row = row.child(
                            div()
                                .text_size(px(10.0))
                                .text_color(chrome.text_secondary)
                                .truncate()
                                .child(first_line),
                        );
                    }
                }
                list = list.child(row);
            }
        }

        let mut add_box = div()
            .p_3()
            .rounded(px(8.0))
            .bg(chrome.surface)
            .border_1()
            .border_color(chrome.border)
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(chrome.text_primary)
                    .child(lang.t("Add Subagent", "添加 Subagent")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(chrome.border)
                            .child(self.subagent_name_input.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_2()
                            .py_1p5()
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(chrome.border)
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(chrome.text_primary)
                            .hover(|s| s.bg(chrome.surface_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.subagent_agent_picker = !this.subagent_agent_picker;
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child(format!(
                                "{} ▾",
                                self.team_agent_name(&self.subagent_draft_agent)
                            )),
                    )
                    .child(
                        div()
                            .w(px(120.0))
                            .px_2()
                            .py_1()
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(chrome.border)
                            .child(self.subagent_model_input.clone()),
                    ),
            );

        if self.subagent_agent_picker {
            let mut chips = div().flex().flex_wrap().gap_1();
            for aid in &available {
                let selected = aid.eq_ignore_ascii_case(&self.subagent_draft_agent);
                let aid_pick = aid.clone();
                chips = chips.child(
                    div()
                        .px_2()
                        .py(px(3.0))
                        .rounded(px(5.0))
                        .border_1()
                        .border_color(if selected {
                            chrome.accent_border
                        } else {
                            chrome.border
                        })
                        .bg(if selected {
                            chrome.accent_soft
                        } else {
                            gpui::rgba(0x00000000)
                        })
                        .cursor_pointer()
                        .text_size(px(10.5))
                        .text_color(if selected {
                            chrome.accent
                        } else {
                            chrome.text_secondary
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.subagent_draft_agent = aid_pick.clone();
                                this.subagent_agent_picker = false;
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        )
                        .child(self.team_agent_name(aid)),
                );
            }
            add_box = add_box.child(chips);
        }

        add_box = add_box.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px_2()
                        .py_1()
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(chrome.border)
                        .child(self.subagent_prompt_input.clone()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px_3()
                        .py_1p5()
                        .rounded(px(6.0))
                        .bg(chrome.accent)
                        .cursor_pointer()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(chrome.accent_fg)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.add_post_turn_subagent(&tid_add, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(lang.t("Add", "添加")),
                ),
        );

        let mut footer = div().flex().items_center().justify_between().gap_2().child(
            div()
                .text_size(px(10.0))
                .text_color(chrome.text_muted)
                .child(if supports_auto {
                    lang.t(
                        "Auto-triggers once per user turn; feedback returns in one bundle.",
                        "每轮用户指令最多自动触发 1 次；结果汇总后一次回传主 Agent。",
                    )
                } else {
                    lang.t(
                        "Heuristic CLI: auto-trigger disabled — use Run now.",
                        "当前 CLI 仅支持启发式状态：自动触发已禁用，请点击立即运行。",
                    )
                }),
        );

        let mut btns = div().flex().items_center().gap_1p5().flex_shrink_0();
        if let Some(ref b) = last_batch {
            if b.all_settled() && !b.feedback_path.is_empty() {
                let fb_preview = b.feedback_path.clone();
                btns = btns
                    .child(
                        div()
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(chrome.border)
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(chrome.text_secondary)
                            .hover(|s| s.bg(chrome.surface_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.open_file_preview(&fb_preview, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(lang.t("Preview report", "预览汇总")),
                    )
                    .child(
                        div()
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(chrome.border)
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(chrome.text_secondary)
                            .hover(|s| s.bg(chrome.surface_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.deliver_subagent_feedback_to_main(&tid_send, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(lang.t("Send feedback", "回传反馈")),
                    );
            }
        }
        if batch_running {
            btns = btns.child(
                div()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(tokens.attention_border)
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .text_color(tokens.attention)
                    .hover(|s| s.bg(tokens.attention_soft))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.cancel_subagent_batch(&tid_cancel, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(lang.t("Cancel batch", "取消本轮")),
            );
        }
        btns = btns.child(
            div()
                .px_3()
                .py_1p5()
                .rounded(px(6.0))
                .bg(chrome.cta_bg)
                .cursor_pointer()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(chrome.cta_fg)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.start_subagent_batch(&tid_run, true, window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(lang.t("Run now", "立即运行")),
        );
        footer = footer.child(btns);

        let notice = last_batch.as_ref().and_then(|b| b.feedback_notice.clone());

        div()
            .id("subagents-modal")
            .w(px(620.0))
            .max_w(max_w)
            .max_h(max_h)
            .overflow_y_scroll()
            .p_4()
            .rounded(px(12.0))
            .bg(chrome.surface_raised)
            .border_1()
            .border_color(chrome.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconKind::Users, 14.0, chrome.accent))
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(chrome.text_primary)
                                    .child(lang.t("Post-Turn Subagents", "后置 Subagents")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_color(if !paused {
                                        chrome.accent_border
                                    } else {
                                        chrome.border
                                    })
                                    .bg(if !paused {
                                        chrome.accent_soft
                                    } else {
                                        chrome.surface
                                    })
                                    .cursor_pointer()
                                    .text_size(px(10.5))
                                    .text_color(if !paused {
                                        chrome.accent
                                    } else {
                                        chrome.text_muted
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.toggle_post_turn_subagent_paused(&tid_pause, cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(if !paused {
                                        lang.t("Auto after turn", "每轮自动")
                                    } else {
                                        lang.t("Manual only", "仅手动")
                                    }),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py_1()
                                    .rounded(px(5.0))
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(chrome.text_muted)
                                    .hover(|s| s.bg(chrome.surface_hover))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.close_modal(window, cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child("✕"),
                            ),
                    ),
            )
            .when_some(notice, |d, n| {
                d.child(
                    div()
                        .px_2p5()
                        .py_1p5()
                        .rounded(px(6.0))
                        .bg(tokens.attention_soft)
                        .border_1()
                        .border_color(tokens.attention_border)
                        .text_size(px(10.5))
                        .text_color(tokens.attention)
                        .child(n),
                )
            })
            .child(list)
            .child(add_box)
            .child(footer)
    }

    /// Summary for the compact collapsed sidebar disclosure pill: `(total, running, has_issue, paused)`.
    pub(crate) fn subagent_pill_summary(
        &self,
        main_task_id: &str,
    ) -> Option<(usize, usize, bool, bool)> {
        let set = self.subagent_set(main_task_id)?;
        let total = set.subagents.len();
        if total == 0 {
            return None;
        }
        let mut running = 0usize;
        let mut has_issue = false;
        if let Some(batch) = set.last_batch.as_ref() {
            for entry in &batch.entries {
                match entry.status {
                    SubagentRunStatus::Running => running += 1,
                    SubagentRunStatus::Failed | SubagentRunStatus::TimedOut => has_issue = true,
                    SubagentRunStatus::Done => {}
                }
            }
        }
        Some((total, running, has_issue, set.paused))
    }

    /// Compact nested Post-Turn Subagent rows shown directly beneath a main task in the Sidebar
    /// ONLY when explicitly expanded via its `▸ N` disclosure pill.
    pub(crate) fn render_subagent_nested_rows(
        &self,
        main_task_id: &str,
        chrome: ThemeChrome,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !self.expanded_subagent_tasks.contains(main_task_id) {
            return Vec::new();
        }
        let lang = self.config.language;
        let tokens = chrome.status_tokens();
        let Some(set) = self.subagent_set(main_task_id) else {
            return Vec::new();
        };
        let subagents = set.subagents.as_slice();
        if subagents.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<AnyElement> = Vec::new();
        let last_batch = set.last_batch.as_ref();
        let paused = set.paused;

        for cfg in subagents {
            let entry = last_batch.and_then(|b| b.entries.iter().find(|e| e.config_id == cfg.id));
            let bound_sid = entry
                .map(|e| e.session_id.clone())
                .filter(|id| !id.is_empty())
                .or_else(|| set.bound_sessions.get(&cfg.id).cloned())
                .filter(|id| self.sessions.get(id).is_some());
            let is_active = bound_sid
                .as_deref()
                .is_some_and(|sid| self.active_session_id.as_deref() == Some(sid));
            let (dot_color, status_lbl) = if !cfg.enabled || paused {
                (tokens.stopped, if paused { "paused" } else { "off" })
            } else if let Some(ent) = entry {
                let col = match ent.status {
                    SubagentRunStatus::Running => tokens.starting,
                    SubagentRunStatus::Done => tokens.running,
                    SubagentRunStatus::Failed | SubagentRunStatus::TimedOut => tokens.attention,
                };
                (col, ent.status.label())
            } else {
                (chrome.text_muted, "")
            };
            let preview_md_path = entry
                .filter(|e| !e.output_path.is_empty() && e.status.is_terminal())
                .map(|e| e.output_path.clone());
            let open_sid = bound_sid.clone();
            let modal_tid = main_task_id.to_string();
            let agent_badge = self.team_agent_name(&cfg.agent_id);
            let row = div()
                .id(gpui::SharedString::from(format!(
                    "subagent-row-{}-{}",
                    main_task_id, cfg.id
                )))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .gap_1p5()
                .pl(px(18.0))
                .pr_1p5()
                .py(px(2.5))
                .rounded(px(6.0))
                .cursor_pointer()
                .bg(if is_active {
                    chrome.surface_active
                } else {
                    gpui::rgba(0x00000000)
                })
                .hover(|st| st.bg(chrome.surface_hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    // Always open the real live terminal when present so nested rows honestly show
                    // live output; fall back to Markdown preview only when no live session exists.
                    if let Some(ref sid) = open_sid {
                        this.select_session(sid, window, cx);
                    } else if let Some(ref md) = preview_md_path {
                        this.open_file_preview(md, cx);
                    } else {
                        this.open_subagents_modal(&modal_tid, cx);
                    }
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .w(px(5.5))
                                .h(px(5.5))
                                .rounded(px(99.0))
                                .flex_shrink_0()
                                .bg(dot_color),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(if is_active {
                                    chrome.text_primary
                                } else {
                                    chrome.text_secondary
                                })
                                .truncate()
                                .child(cfg.name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(9.0))
                                .text_color(chrome.text_muted)
                                .flex_shrink_0()
                                .child(agent_badge),
                        ),
                )
                .when(!status_lbl.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(9.0))
                            .text_color(dot_color)
                            .flex_shrink_0()
                            .child(status_lbl),
                    )
                })
                .into_any_element();
            out.push(row);
        }

        // Inline `+ Subagent` trigger directly beneath the active task / subagent list.
        let add_tid = main_task_id.to_string();
        let add_lbl = if subagents.is_empty() {
            lang.t("+ Subagent", "+ 添加子 Agent")
        } else {
            lang.t("Manage subagents", "管理子 Agent")
        };
        out.push(
            div()
                .id(gpui::SharedString::from(format!(
                    "subagent-add-{main_task_id}"
                )))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_1()
                .pl(px(18.0))
                .pr_1p5()
                .py(px(2.0))
                .rounded(px(5.0))
                .cursor_pointer()
                .text_size(px(10.0))
                .text_color(chrome.text_muted)
                .hover(|st| st.bg(chrome.surface_hover).text_color(chrome.text_primary))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _w, cx| {
                        this.open_subagents_modal(&add_tid, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(icon(IconKind::Users, 10.0, chrome.text_muted))
                .child(add_lbl)
                .into_any_element(),
        );

        out
    }
}

#[allow(clippy::too_many_arguments)]
fn run_headless_subagent_blocking(
    spec: post_turn::HeadlessExecSpec,
    cwd: &str,
    output_path: &str,
    log_path: &str,
    proxy_mode: ProxyMode,
    local_proxy_port: Option<u16>,
    no_proxy_rules: &[String],
    ca_cert_path: Option<&str>,
    cancel_flag: Arc<AtomicBool>,
) -> (SubagentRunStatus, String) {
    let mut cmd = crate::platform::background_command(&spec.program);
    cmd.args(&spec.args)
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if spec.stdin_prompt.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }

    // Ensure the binary's parent dir is on PATH so `#!/usr/bin/env node` CLIs work when launched from Finder/Dock.
    if let Some(parent) = std::path::Path::new(&spec.program)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
    {
        let sep = if cfg!(windows) { ";" } else { ":" };
        let cur = std::env::var("PATH").unwrap_or_default();
        let p_str = parent.to_string_lossy();
        if !cur.split(sep).any(|seg| seg == p_str.as_ref()) {
            let merged = if cur.is_empty() {
                p_str.into_owned()
            } else {
                format!("{p_str}{sep}{cur}")
            };
            cmd.env("PATH", merged);
        }
    }

    // Mirror main task's active proxy route without allocating a new listener port.
    if let Some(port) = local_proxy_port {
        let u = format!("http://127.0.0.1:{port}");
        let np = no_proxy_rules.join(",");
        for k in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            cmd.env(k, &u);
        }
        cmd.env("NO_PROXY", &np);
        cmd.env("no_proxy", &np);
    } else if matches!(proxy_mode, ProxyMode::Direct) {
        for k in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            cmd.env_remove(k);
        }
    }
    if let Some(ca) = ca_cert_path.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.env("NODE_EXTRA_CA_CERTS", ca);
        cmd.env("SSL_CERT_FILE", ca);
        cmd.env("REQUESTS_CA_BUNDLE", ca);
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Put the CLI and any child tools it spawns in their own process group so Cancel kills cleanly.
        cmd.process_group(0);
    }

    let mut child: Child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return (
                SubagentRunStatus::Failed,
                format!("Failed spawning '{}': {e}", spec.program),
            );
        }
    };
    let mut guard = crate::platform::ProcessGuard::attach(Some(child.id()));

    if let Some(prompt) = spec.stdin_prompt {
        if let Some(mut stdin) = child.stdin.take() {
            std::thread::spawn(move || {
                let _ = stdin.write_all(prompt.as_bytes());
                let _ = stdin.flush();
            });
        }
    }

    let stdout_handle = child.stdout.take().map(|mut s| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = s.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|mut s| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = s.read_to_end(&mut buf);
            buf
        })
    });

    // Wait until the subprocess genuinely exits or the user clicks Cancel — NO arbitrary wall-clock timeout.
    let mut cancelled = false;
    let exit_status = loop {
        if cancel_flag.load(Ordering::Acquire) {
            cancelled = true;
            guard.terminate();
            let _ = child.kill();
            break child.wait().ok();
        }
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => std::thread::sleep(Duration::from_millis(150)),
            Err(_) => break None,
        }
    };

    // Process already exited cleanly; drop guard after wait.
    let _ = guard;
    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    let combined_log = format!(
        "=== stdout ===\n{}\n=== stderr ===\n{}\n",
        String::from_utf8_lossy(&stdout),
        String::from_utf8_lossy(&stderr)
    );
    let _ = crate::platform::write_private_file(
        std::path::Path::new(log_path),
        combined_log.as_bytes(),
    );

    if cancelled {
        return (SubagentRunStatus::Failed, "Cancelled by user".to_string());
    }

    let exit_ok = exit_status.is_some_and(|s| s.success());
    let output =
        post_turn::read_headless_output(spec.result_file.as_deref(), &stdout, &stderr, exit_ok);

    if !output.is_empty() {
        let _ = crate::platform::write_private_file(
            std::path::Path::new(output_path),
            output.as_bytes(),
        );
    }

    if exit_ok && !output.is_empty() {
        (SubagentRunStatus::Done, output)
    } else if exit_ok {
        (
            SubagentRunStatus::Failed,
            "Subagent exited cleanly with empty output".to_string(),
        )
    } else {
        let code = exit_status
            .and_then(|s| s.code())
            .map(|c| format!("exit code {c}"))
            .unwrap_or_else(|| "terminated".to_string());
        let msg = if output.is_empty() {
            format!("Subagent failed ({code})")
        } else {
            format!("Subagent failed ({code}):\n{output}")
        };
        (SubagentRunStatus::Failed, msg)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    fn write_exec_script(dir: &std::path::Path, name: &str, body: &str) -> String {
        let p = dir.join(name);
        fs::write(&p, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
        let mut perms = fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&p, perms).unwrap();
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn headless_runner_prefers_result_file_redacts_secrets_and_preserves_full_markdown() {
        let dir = std::env::temp_dir().join(format!("breso-sa-e2e-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let result_path = dir.join("result.md");
        let log_path = dir.join("run.log");
        let script = write_exec_script(
            &dir,
            "fake_codex.sh",
            r#"
out="$1"
prompt="$(cat)"
{
  echo "HEAD-CHECK"
  echo "prompt=$prompt"
  echo "API_KEY=sk-ant-api03-AbCdEf1234567890"
  echo '```rust'
  echo 'fn ok() {}'
  echo '```'
  printf '%*s\n' 3600 '' | tr ' ' 'a'
  echo "TAIL-CHECK"
} > "$out"
echo "noisy stdout banner"
"#,
        );
        let spec = post_turn::HeadlessExecSpec {
            program: script,
            args: vec![result_path.to_string_lossy().into_owned()],
            stdin_prompt: Some("review please".to_string()),
            result_file: Some(result_path.clone()),
        };
        let (st, summary) = run_headless_subagent_blocking(
            spec,
            &dir.to_string_lossy(),
            &result_path.to_string_lossy(),
            &log_path.to_string_lossy(),
            ProxyMode::InheritShell,
            None,
            &[],
            None,
            Arc::new(AtomicBool::new(false)),
        );
        assert_eq!(st, SubagentRunStatus::Done);
        assert!(summary.contains("HEAD-CHECK"));
        assert!(summary.contains("prompt=review please"));
        assert!(summary.contains("TAIL-CHECK"));
        assert!(summary.contains("[redacted line]"));
        assert!(!summary.contains("sk-ant-api03"));
        assert!(!summary.contains("noisy stdout banner"));
        assert!(summary.len() > 3_600);
        assert!(fs::read_to_string(&log_path)
            .unwrap()
            .contains("noisy stdout banner"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn headless_runner_captures_stdout_reports_failures_and_handles_cancel() {
        let dir = std::env::temp_dir().join(format!("breso-sa-ctrl-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let out_path = dir.join("out.md");
        let log_path = dir.join("out.log");

        // 1) Stdout fallback (claude/agy shape)
        let ok_script = write_exec_script(&dir, "ok.sh", "cat >/dev/null; echo 'ALL GOOD'");
        let (st, msg) = run_headless_subagent_blocking(
            post_turn::HeadlessExecSpec {
                program: ok_script,
                args: vec![],
                stdin_prompt: Some("hi".to_string()),
                result_file: None,
            },
            &dir.to_string_lossy(),
            &out_path.to_string_lossy(),
            &log_path.to_string_lossy(),
            ProxyMode::InheritShell,
            None,
            &[],
            None,
            Arc::new(AtomicBool::new(false)),
        );
        assert_eq!(st, SubagentRunStatus::Done);
        assert_eq!(msg, "ALL GOOD");
        assert_eq!(fs::read_to_string(&out_path).unwrap(), "ALL GOOD");

        // 2) Exit 0 with empty output must be Failed, never silent Done
        let empty_script = write_exec_script(&dir, "empty.sh", "true");
        let (st_empty, _) = run_headless_subagent_blocking(
            post_turn::HeadlessExecSpec {
                program: empty_script,
                args: vec![],
                stdin_prompt: None,
                result_file: None,
            },
            &dir.to_string_lossy(),
            &out_path.to_string_lossy(),
            &log_path.to_string_lossy(),
            ProxyMode::InheritShell,
            None,
            &[],
            None,
            Arc::new(AtomicBool::new(false)),
        );
        assert_eq!(st_empty, SubagentRunStatus::Failed);

        // 3) Non-zero exit captures stderr
        let err_script = write_exec_script(&dir, "fail.sh", "echo 'boom detail' >&2; exit 42");
        let (st_err, msg_err) = run_headless_subagent_blocking(
            post_turn::HeadlessExecSpec {
                program: err_script,
                args: vec![],
                stdin_prompt: None,
                result_file: None,
            },
            &dir.to_string_lossy(),
            &out_path.to_string_lossy(),
            &log_path.to_string_lossy(),
            ProxyMode::InheritShell,
            None,
            &[],
            None,
            Arc::new(AtomicBool::new(false)),
        );
        assert_eq!(st_err, SubagentRunStatus::Failed);
        assert!(msg_err.contains("exit code 42"));
        assert!(msg_err.contains("boom detail"));

        // 4) Real Cancel terminates a long-running subprocess promptly
        let slow_script = write_exec_script(&dir, "slow.sh", "sleep 60");
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let flag_bg = Arc::clone(&cancel_flag);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            flag_bg.store(true, Ordering::Release);
        });
        let started = Instant::now();
        let (st_cancel, msg_cancel) = run_headless_subagent_blocking(
            post_turn::HeadlessExecSpec {
                program: slow_script,
                args: vec![],
                stdin_prompt: None,
                result_file: None,
            },
            &dir.to_string_lossy(),
            &out_path.to_string_lossy(),
            &log_path.to_string_lossy(),
            ProxyMode::InheritShell,
            None,
            &[],
            None,
            cancel_flag,
        );
        assert_eq!(st_cancel, SubagentRunStatus::Failed);
        assert_eq!(msg_cancel, "Cancelled by user");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "cancel took too long: {:?}",
            started.elapsed()
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
