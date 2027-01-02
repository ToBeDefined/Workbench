use crate::error::AppError;
use crate::policy::ActorContext;
use crate::ports::{
    BackgroundJobPort, EventsHistoryQuery, ForkTaskInput, GateResolveInput, GitOpsPort,
    MobileVerifyExecRequest, MobileVerifyPort, MobileVerifyRequest, SystemOpsPort, TaskGatePort,
    WorkflowPort, WorkflowRollbackRequest, WorktreeCleanupInput,
};
use crate::security_policy::{
    authorize_gate_resolution, check_writable_setting_key, event_visible_to_flags,
    is_readable_setting_key, reject_remote_driver_overrides, reject_remote_mobile_build_override,
    reject_remote_pool_reset_cmd, reject_remote_workflow_mutate_overrides,
    reject_remote_workflow_spec_overrides, validate_gate_resolution_input,
};
use crate::services::TemplateAppService;
use serde_json::{Value, json};
use std::sync::Arc;
use workstation_domain::WorkflowSpec;
use workstation_protocol::{
    ApplyGraphRequest, EventEnvelope, TemplateInput, TemplateListQuery, WorkflowMutateRequest,
    WorkflowValidateRequest,
};

fn autonomy_rank(profile: &str) -> u8 {
    match profile {
        "A0" => 0,
        "A1" => 1,
        "A2" => 2,
        "A3" => 3,
        _ => 2,
    }
}

pub struct WorkflowAppService {
    port: Arc<dyn WorkflowPort>,
    templates: Arc<TemplateAppService>,
}

impl WorkflowAppService {
    pub fn new(port: Arc<dyn WorkflowPort>, templates: Arc<TemplateAppService>) -> Self {
        Self { port, templates }
    }

    pub async fn nodes(&self, task_id: &str) -> Result<Value, AppError> {
        self.port.get_nodes_snapshot(task_id).await
    }

    pub async fn get_graph(&self, task_id: &str) -> Result<Value, AppError> {
        self.port.get_graph(task_id).await
    }

    pub async fn mutate(
        &self,
        mut req: WorkflowMutateRequest,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        reject_remote_workflow_mutate_overrides(actor, &req)?;
        if actor.is_remote() {
            req.actor = Some(actor.actor_id.clone());
        }
        self.port.mutate_workflow(req).await
    }

    pub async fn list_templates(&self, query: TemplateListQuery) -> Result<Value, AppError> {
        self.port.list_templates(query).await
    }

    pub async fn get_template(&self, id: &str) -> Result<Value, AppError> {
        self.port
            .get_template(id)
            .await?
            .ok_or_else(|| AppError::not_found(format!("模板不存在: {}", id)))
    }

    pub async fn create_template(
        &self,
        input: TemplateInput,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        if let Some(sp) = input.spec.as_ref() {
            reject_remote_workflow_spec_overrides(actor, sp)?;
        }
        self.templates.create_template(input).await
    }

    pub async fn save_draft(
        &self,
        input: TemplateInput,
        requested_actor: Option<&str>,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        if let Some(sp) = input.spec.as_ref() {
            reject_remote_workflow_spec_overrides(actor, sp)?;
        }
        let effective = actor.with_requested_actor(requested_actor);
        self.templates.save_draft(input, &effective).await
    }

    pub async fn publish_template(
        &self,
        input: TemplateInput,
        requested_actor: Option<&str>,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        if let Some(sp) = input.spec.as_ref() {
            reject_remote_workflow_spec_overrides(actor, sp)?;
        }
        let effective = actor.with_requested_actor(requested_actor);
        self.templates.publish_template(input, &effective).await
    }

    pub async fn list_template_versions(
        &self,
        template_id: &str,
        limit: i64,
        offset: i64,
    ) -> Result<Value, AppError> {
        self.port
            .list_template_versions(template_id, limit, offset)
            .await
    }

    pub async fn get_template_version(
        &self,
        template_id: &str,
        version: i64,
    ) -> Result<Value, AppError> {
        self.port
            .get_template_version(template_id, version)
            .await?
            .ok_or_else(|| AppError::not_found(format!("模板版本 v{} 不存在", version)))
    }

    pub async fn rollback_template(
        &self,
        input: TemplateInput,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        if actor.is_remote()
            && let (Some(tid), Some(ver)) = (input.resolved_id(), input.version)
            && let Some(v) = self.port.get_template_version(&tid, ver).await?
        {
            let spec: WorkflowSpec =
                serde_json::from_value(v.get("spec").cloned().unwrap_or(Value::Null)).map_err(
                    |e| AppError::internal(format!("stored template version parse failed: {}", e)),
                )?;
            reject_remote_workflow_spec_overrides(actor, &spec)?;
        }
        self.templates.rollback_template(input).await
    }

    pub async fn duplicate_template(
        &self,
        id: &str,
        name: Option<String>,
        version: Option<i64>,
    ) -> Result<Value, AppError> {
        self.port.duplicate_template(id, name, version).await
    }

    pub async fn archive_template(&self, id: &str, archived: bool) -> Result<Value, AppError> {
        self.port.archive_template(id, archived).await
    }

    pub async fn validate(
        &self,
        req: WorkflowValidateRequest,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.validate_workflow(req, actor).await
    }

    pub async fn history(&self, task_id: &str, limit: i64) -> Result<Value, AppError> {
        self.port.list_history(task_id, limit).await
    }

    pub async fn apply_spec(
        &self,
        mut req: ApplyGraphRequest,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        reject_remote_workflow_spec_overrides(actor, &req.spec)?;
        if actor.is_remote() {
            req.actor = Some(actor.actor_id.clone());
        }
        self.port.apply_workflow_spec(req).await
    }

    pub async fn rollback(
        &self,
        req: WorkflowRollbackRequest,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.rollback_workflow(req, actor).await
    }
}

pub struct TaskGateAppService {
    port: Arc<dyn TaskGatePort>,
}

impl TaskGateAppService {
    pub fn new(port: Arc<dyn TaskGatePort>) -> Self {
        Self { port }
    }

    pub async fn task_list(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        let include_gates = actor.has_scope("gate:read");
        self.port.list_tasks(params, include_gates).await
    }

    pub async fn task_search(
        &self,
        query: String,
        limit: Option<i64>,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        let include_gates = actor.has_scope("gate:read");
        let include_evidence = actor.has_scope("evidence:read");
        self.port
            .search_tasks_and_events(query, limit, include_gates, include_evidence)
            .await
    }

    pub async fn thread_list(
        &self,
        task_id: Option<String>,
        limit: i64,
    ) -> Result<Value, AppError> {
        self.port.list_threads(task_id, limit).await
    }

    pub async fn task_get(&self, task_id: &str, actor: &ActorContext) -> Result<Value, AppError> {
        let include_gates = actor.has_scope("gate:read");
        self.port.get_mission(task_id, include_gates).await
    }

    pub async fn turn_interrupt(&self, task_id: &str) -> Result<Value, AppError> {
        self.port.interrupt_turn(task_id).await
    }

    pub async fn task_cancel(&self, task_id: &str) -> Result<Value, AppError> {
        self.port.cancel_task(task_id).await
    }

    pub async fn task_pause(&self, task_id: &str) -> Result<Value, AppError> {
        self.port.pause_task(task_id).await
    }

    pub async fn task_resume(&self, task_id: &str) -> Result<Value, AppError> {
        self.port.resume_task(task_id).await
    }

    pub async fn task_retry(&self, task_id: &str) -> Result<Value, AppError> {
        self.port.retry_task(task_id).await
    }

    pub async fn task_checkpoints(&self, task_id: &str, limit: i64) -> Result<Value, AppError> {
        self.port.list_checkpoints(task_id, limit).await
    }

    pub async fn task_rewind(&self, task_id: &str, checkpoint_id: &str) -> Result<Value, AppError> {
        self.port.rewind_task(task_id, checkpoint_id).await
    }

    pub async fn task_fork(
        &self,
        task_id: &str,
        checkpoint_id: &str,
        mut input: ForkTaskInput,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        reject_remote_driver_overrides(actor, input.driver_kind.as_deref(), None)?;
        input.authorize_local = actor.is_local_full();
        self.port.fork_task(task_id, checkpoint_id, input).await
    }

    pub async fn task_archive(
        &self,
        task_id: &str,
        archived: bool,
        cleanup: WorktreeCleanupInput,
    ) -> Result<Value, AppError> {
        self.port.archive_task(task_id, archived, cleanup).await
    }

    pub async fn task_delete(
        &self,
        task_id: &str,
        cleanup: WorktreeCleanupInput,
    ) -> Result<Value, AppError> {
        self.port.delete_task(task_id, cleanup).await
    }

    pub async fn prompt_submit(&self, params: Value) -> Result<Value, AppError> {
        self.port.submit_prompt(params).await
    }

    pub async fn gate_list(
        &self,
        status: Option<String>,
        task_id: Option<String>,
        limit: i64,
    ) -> Result<Value, AppError> {
        self.port.list_gates(status, task_id, limit).await
    }

    pub async fn gate_resolve(
        &self,
        req: GateResolveInput,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        let existing = self
            .port
            .get_gate(&req.gate_id)
            .await?
            .ok_or_else(|| AppError::not_found("gate not found"))?;
        let has_elevated = actor.has_explicit_scope("gate:resolve:elevated");
        authorize_gate_resolution(
            actor.is_local_full(),
            has_elevated,
            &existing.kind,
            &existing.risk_class,
            &req.choice,
        )
        .map_err(|v| match v.reason {
            Some(r) => AppError::forbidden_with_reason(v.message, r),
            None => AppError::forbidden(v.message),
        })?;
        if existing.status == "open" {
            validate_gate_resolution_input(
                &existing.kind,
                &req.choice,
                req.note.as_deref(),
                existing.is_secret,
                existing.prefill.as_deref(),
            )
            .map_err(|v| match v.reason {
                Some(r) => AppError::invalid_with_reason(v.message, r),
                None => AppError::invalid(v.message),
            })?;
        }
        let is_secret_input = existing.kind == "input_request" && existing.is_secret == Some(true);
        if is_secret_input && let Some(note) = req.note.clone() {
            self.port.store_ephemeral_secret_input(&req.gate_id, note);
        }
        let (updated, transitioned) = match self.port.resolve_gate_with_transition(&req).await {
            Ok(v) => v,
            Err(e) => {
                if is_secret_input {
                    self.port.take_ephemeral_secret_input(&req.gate_id);
                }
                return Err(e);
            }
        };
        self.port
            .handle_gate_resolved_followup(updated.clone(), transitioned)
            .await?;
        let gate_id = updated
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or(&req.gate_id)
            .to_string();
        self.port
            .publish_overview_push(json!({ "reason": "gate_resolved", "gateId": gate_id }));
        Ok(json!({
            "gateId": gate_id,
            "status": updated.get("status").cloned().unwrap_or(Value::Null),
            "choice": updated.get("choice").cloned().unwrap_or(Value::Null),
            "revision": updated.get("revision").cloned().unwrap_or(Value::Null),
            "resolution": updated,
        }))
    }

    pub async fn context_preview(
        &self,
        task_id: Option<String>,
        thread_id: Option<String>,
        target_driver: &str,
    ) -> Result<Value, AppError> {
        self.port
            .preview_context(task_id, thread_id, target_driver)
            .await
    }

    pub async fn context_instructions(
        &self,
        task_id: Option<String>,
        thread_id: Option<String>,
    ) -> Result<Value, AppError> {
        self.port.context_instructions(task_id, thread_id).await
    }

    pub async fn context_commands(
        &self,
        task_id: Option<String>,
        thread_id: Option<String>,
    ) -> Result<Value, AppError> {
        self.port.context_commands(task_id, thread_id).await
    }

    pub async fn events_history(
        &self,
        q: EventsHistoryQuery,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        let mut tid = q.task_id;
        if tid.is_none()
            && let Some(th) = q.thread_id.as_deref()
        {
            tid = self.port.resolve_task_id_by_thread(th).await?;
        }
        let include_gates = actor.has_scope("gate:read");
        let include_evidence = actor.has_scope("evidence:read");
        let is_backward = q.before_seq.is_some() || (q.tail && tid.is_some());
        let (evs, has_more) = if include_gates && include_evidence {
            if is_backward {
                self.port
                    .recent_events_page(tid, q.before_seq, q.limit)
                    .await?
            } else {
                self.port
                    .events_after_page(tid, q.after_seq, q.limit)
                    .await?
            }
        } else {
            self.fetch_filtered_events_page(
                tid,
                q.after_seq,
                q.before_seq,
                is_backward,
                q.limit,
                (include_gates, include_evidence),
            )
            .await?
        };
        let arr: Vec<Value> = evs
            .into_iter()
            .map(|e| {
                let mut v = serde_json::to_value(&e).unwrap_or_else(|_| json!({}));
                if let Some(m) = v.as_object_mut() {
                    m.insert("type".into(), Value::String(e.kind.clone()));
                }
                v
            })
            .collect();
        Ok(json!({ "events": arr, "hasMore": has_more }))
    }

    pub async fn events_after(
        &self,
        task_id: Option<String>,
        after_seq: i64,
        limit: i64,
    ) -> Result<Vec<EventEnvelope>, AppError> {
        self.port.events_after(task_id, after_seq, limit).await
    }

    pub async fn thread_switch_driver(
        &self,
        task_id: Option<String>,
        thread_id: Option<String>,
        target_driver: &str,
        driver_command: Option<String>,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        reject_remote_driver_overrides(actor, Some(target_driver), driver_command.as_deref())?;
        self.port
            .switch_driver(
                task_id,
                thread_id,
                target_driver,
                driver_command,
                actor.is_local_full(),
            )
            .await
    }

    async fn fetch_filtered_events_page(
        &self,
        tid: Option<String>,
        after: i64,
        before: Option<i64>,
        is_backward: bool,
        limit: i64,
        visibility: (bool, bool),
    ) -> Result<(Vec<EventEnvelope>, bool), AppError> {
        let (include_gates, include_evidence) = visibility;
        let lim = limit.clamp(1, 500) as usize;
        let batch_limit = (lim as i64).clamp(64, 500);
        if is_backward {
            let mut cursor = before;
            let mut collected_rev = Vec::with_capacity(lim);
            let mut has_more = false;
            'backward: loop {
                let (batch, raw_has_more) = self
                    .port
                    .recent_events_page(tid.clone(), cursor, batch_limit)
                    .await?;
                let Some(oldest_seq) = batch.first().map(|e| e.seq) else {
                    break;
                };
                for ev in batch.into_iter().rev() {
                    if event_visible_to_flags(&ev.kind, include_gates, include_evidence) {
                        if collected_rev.len() < lim {
                            collected_rev.push(ev);
                        } else {
                            has_more = true;
                            break 'backward;
                        }
                    }
                }
                if !raw_has_more || oldest_seq <= 1 || cursor == Some(oldest_seq) {
                    break;
                }
                cursor = Some(oldest_seq);
            }
            collected_rev.reverse();
            Ok((collected_rev, has_more))
        } else {
            let mut cursor = after;
            let mut collected = Vec::with_capacity(lim);
            let mut has_more = false;
            'forward: loop {
                let (batch, raw_has_more) = self
                    .port
                    .events_after_page(tid.clone(), cursor, batch_limit)
                    .await?;
                if batch.is_empty() {
                    break;
                }
                for ev in batch {
                    cursor = ev.seq;
                    if event_visible_to_flags(&ev.kind, include_gates, include_evidence) {
                        if collected.len() < lim {
                            collected.push(ev);
                        } else {
                            has_more = true;
                            break 'forward;
                        }
                    }
                }
                if !raw_has_more {
                    break;
                }
            }
            Ok((collected, has_more))
        }
    }
}

pub struct MobileVerifyAppService {
    port: Arc<dyn MobileVerifyPort>,
    jobs: Arc<dyn BackgroundJobPort>,
}

impl MobileVerifyAppService {
    pub fn new(port: Arc<dyn MobileVerifyPort>, jobs: Arc<dyn BackgroundJobPort>) -> Self {
        Self { port, jobs }
    }

    pub async fn devices(
        &self,
        platform: Option<String>,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port
            .list_devices(platform, actor.is_local_full())
            .await
    }

    pub async fn runs(&self, task_id: Option<String>, limit: i64) -> Result<Value, AppError> {
        self.port.list_runs(task_id, limit).await
    }

    pub async fn artifact(&self, path: &str) -> Result<Value, AppError> {
        self.port.read_artifact(path).await
    }

    pub async fn boot(&self, device_key: &str) -> Result<Value, AppError> {
        let ok = self.port.boot_device(device_key).await?;
        Ok(json!({ "ok": ok }))
    }

    pub async fn shutdown(&self, device_key: &str) -> Result<Value, AppError> {
        let ok = self.port.shutdown_device(device_key).await?;
        Ok(json!({ "ok": ok }))
    }

    pub async fn verify(
        &self,
        req: MobileVerifyRequest,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        let mut task_ctx = None;
        if let Some(tid) = &req.task_id {
            let ctx = self.port.get_task_mobile_context(tid).await?;
            if ctx.is_none() {
                return Err(AppError::not_found("task not found"));
            }
            task_ctx = ctx;
        }
        let inline_spec = req.inline_spec.is_some();
        let m_spec = if let Some(spec) = req.inline_spec {
            spec
        } else if let Some(ctx) = task_ctx.as_ref() {
            if let Some(ms) = ctx.mobile_spec.clone() {
                ms
            } else {
                return Err(AppError::invalid(
                    "no mobileSpec on task and no spec param provided",
                ));
            }
        } else {
            return Err(AppError::invalid("either taskId or spec is required"));
        };
        self.port.validate_mobile_spec(&m_spec)?;
        if inline_spec {
            reject_remote_mobile_build_override(actor, &m_spec)?;
        }
        let cwd_str = self
            .port
            .resolve_verify_cwd(
                req.explicit_cwd,
                task_ctx.as_ref().map(|t| t.effective_cwd.clone()),
                actor,
            )
            .await?;
        let task_profile = task_ctx
            .as_ref()
            .map(|t| t.autonomy_profile.as_str())
            .unwrap_or("A2");
        if !inline_spec
            && actor.is_remote()
            && let Some(bc) = m_spec
                .build_command
                .as_deref()
                .filter(|s| !s.trim().is_empty())
        {
            self.port
                .check_remote_build_command(bc, &cwd_str, task_profile)?;
        }
        let policy_profile = if actor.is_local_full() && autonomy_rank(task_profile) < 3 {
            "A3".to_string()
        } else {
            task_profile.to_string()
        };
        let run_task_id = req.task_id.unwrap_or_else(|| self.port.new_adhoc_task_id());
        let exec_req = MobileVerifyExecRequest {
            task_id: run_task_id.clone(),
            cwd: cwd_str,
            spec: m_spec,
            policy_profile,
        };
        if req.background {
            let port = self.port.clone();
            let bg_tid = run_task_id.clone();
            self.jobs.spawn(
                "mobile.verify",
                Box::pin(async move {
                    if let Ok(res) = port.run_mobile_verify(exec_req).await {
                        let _ = port.record_mobile_adhoc_done(&bg_tid, res.passed).await;
                    }
                }),
            );
            Ok(json!({ "started": true, "taskId": run_task_id }))
        } else {
            let res = self.port.run_mobile_verify(exec_req).await?;
            Ok(res.payload)
        }
    }
}

pub struct SystemOpsAppService {
    port: Arc<dyn SystemOpsPort>,
}

impl SystemOpsAppService {
    pub fn new(port: Arc<dyn SystemOpsPort>) -> Self {
        Self { port }
    }

    pub async fn health(&self, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.health(actor.is_local_full()).await
    }

    pub fn schemas(&self) -> Value {
        self.port.schemas()
    }

    pub async fn capabilities(&self, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.capabilities(actor.is_local_full()).await
    }

    pub async fn launch(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.launch(params, actor).await
    }

    pub async fn overview(
        &self,
        limit: i64,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        let include_gates = actor.has_scope("gate:read");
        self.port.overview(limit, params, include_gates).await
    }

    pub async fn mission(&self, task_id: &str, actor: &ActorContext) -> Result<Value, AppError> {
        let include_gates = actor.has_scope("gate:read");
        self.port.mission(task_id, include_gates).await
    }

    pub async fn resources(&self) -> Result<Value, AppError> {
        self.port.resources().await
    }

    pub fn events_subscribe(&self) -> Value {
        let sub_id = self.port.new_subscription_id();
        json!({ "subscriptionId": sub_id, "subscribed": true, "ack": true })
    }

    pub async fn pool_list(&self) -> Result<Value, AppError> {
        self.port.list_pool_slots().await
    }

    pub async fn pool_import(
        &self,
        raw_paths: Vec<String>,
        labels: Vec<String>,
        reset_cmd: Option<String>,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        if actor.is_remote() {
            return Err(AppError::forbidden_with_reason(
                "pool.import is only allowed on local UDS",
                "local_only",
            ));
        }
        if raw_paths.is_empty() {
            return Err(AppError::invalid("paths must be non-empty"));
        }
        reject_remote_pool_reset_cmd(actor, reset_cmd.as_deref())?;
        self.port
            .import_pool_slots(raw_paths, labels, reset_cmd, actor)
            .await
    }

    pub async fn pool_release(
        &self,
        slot_id: &str,
        task_id: &str,
        quarantine: bool,
    ) -> Result<Value, AppError> {
        if task_id.is_empty() {
            return Err(AppError::invalid("taskId required to release a held slot"));
        }
        self.port
            .release_pool_slot(slot_id, task_id, quarantine)
            .await?;
        Ok(json!({ "ok": true }))
    }

    pub async fn worktree_remove(&self, params: Value) -> Result<Value, AppError> {
        self.port.worktree_remove(params).await
    }

    pub async fn worktree_prune(&self, params: Value) -> Result<Value, AppError> {
        self.port.worktree_prune(params).await
    }

    pub async fn device_list(&self) -> Result<Value, AppError> {
        self.port.list_devices().await
    }

    pub async fn device_acquire(
        &self,
        device_id: &str,
        task_id: &str,
        ttl_ms: i64,
    ) -> Result<Value, AppError> {
        let lease = self.port.acquire_device(device_id, task_id, ttl_ms).await?;
        Ok(json!({ "lease": lease }))
    }

    pub async fn device_release(&self, device_id: &str, task_id: &str) -> Result<Value, AppError> {
        self.port.release_device(device_id, task_id).await?;
        Ok(json!({ "ok": true }))
    }

    pub async fn verify_run(&self, task_id: &str, actor: &ActorContext) -> Result<Value, AppError> {
        let task = self
            .port
            .get_verify_task(task_id)
            .await?
            .ok_or_else(|| AppError::not_found("task not found"))?;
        if actor.is_remote() {
            self.port.check_remote_verify_commands(
                &task.verify_commands,
                &task.effective_cwd,
                &task.autonomy_profile,
            )?;
        }
        let policy_profile = if actor.is_local_full() {
            self.port
                .effective_verify_policy_profile(&task.id, &task.autonomy_profile)
        } else {
            task.autonomy_profile.clone()
        };
        self.port.execute_verify(&task, &policy_profile).await
    }

    pub async fn analyze_command(
        &self,
        command: &str,
        cwd: &str,
        autonomy_profile: &str,
    ) -> Result<Value, AppError> {
        self.port
            .analyze_command(command, cwd, autonomy_profile)
            .await
    }

    pub async fn policy_list_rules(
        &self,
        scope: Option<String>,
        workspace_root: Option<String>,
    ) -> Result<Value, AppError> {
        self.port.list_policy_rules(scope, workspace_root).await
    }

    pub async fn policy_add_rule(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        if actor.is_remote() {
            return Err(AppError::forbidden_with_reason(
                "policy rule mutation is only allowed on local UDS",
                "local_only",
            ));
        }
        let created_by = if actor.actor_id.is_empty() {
            "user"
        } else {
            actor.actor_id.as_str()
        };
        self.port.add_policy_rule(params, created_by).await
    }

    pub async fn policy_delete_rule(
        &self,
        id: Option<&str>,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        if actor.is_remote() {
            return Err(AppError::forbidden_with_reason(
                "policy rule deletion is only allowed on local UDS",
                "local_only",
            ));
        }
        let id = id.ok_or_else(|| AppError::invalid("id required"))?;
        self.port.delete_policy_rule(id).await?;
        Ok(json!({ "ok": true, "id": id }))
    }

    pub fn driver_list(&self, actor: &ActorContext) -> Value {
        self.port.list_drivers(actor.is_local_full())
    }

    pub async fn doctor(&self, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.doctor(actor.is_local_full()).await
    }

    pub async fn auth_create_token(
        &self,
        principal_id: &str,
        scopes: Vec<String>,
        ttl_ms: Option<i64>,
        jwk: Option<Value>,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        if actor.is_remote() {
            return Err(AppError::forbidden_with_reason(
                "token minting is only allowed on local UDS",
                "local_only",
            ));
        }
        self.port
            .create_token(principal_id, scopes, ttl_ms, jwk, "access")
            .await
    }

    pub async fn auth_step_up(
        &self,
        params: Value,
        actor: &ActorContext,
        peer: &str,
    ) -> Result<Value, AppError> {
        self.port.step_up(params, actor, peer).await
    }

    pub async fn settings_get(&self, key: &str) -> Result<Value, AppError> {
        if !is_readable_setting_key(key) {
            return Err(AppError::forbidden("setting key not in allowlist"));
        }
        let val = self.port.setting_get(key).await?;
        Ok(json!({ "key": key, "value": val }))
    }

    pub async fn settings_set(
        &self,
        key: &str,
        value: &str,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        check_writable_setting_key(actor.is_local_full(), key).map_err(|v| match v.reason {
            Some(r) => AppError::forbidden_with_reason(v.message, r),
            None => AppError::forbidden(v.message),
        })?;
        self.port.setting_set(key, value).await?;
        Ok(json!({ "ok": true }))
    }

    pub async fn mcp_list(&self, params: Value) -> Result<Value, AppError> {
        self.port.mcp_list(params).await
    }

    pub async fn mcp_upsert(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.mcp_upsert(params, actor).await
    }

    pub async fn mcp_delete(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.mcp_delete(params, actor).await
    }
}

pub struct GitOpsAppService {
    port: Arc<dyn GitOpsPort>,
}

impl GitOpsAppService {
    pub fn new(port: Arc<dyn GitOpsPort>) -> Self {
        Self { port }
    }

    pub async fn repo_diff(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.repo_diff(params, actor).await
    }

    pub async fn repo_diff_file(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_diff_file(params, actor).await
    }

    pub async fn repo_branch_info(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_branch_info(params, actor).await
    }

    pub async fn repo_commit(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_commit(params, actor).await
    }

    pub async fn repo_push(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.repo_push(params, actor).await
    }

    pub async fn repo_apply_to_base(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_apply_to_base(params, actor).await
    }

    pub async fn github_create_draft_pr(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.github_create_draft_pr(params, actor).await
    }

    pub async fn github_list_prs(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.github_list_prs(params, actor).await
    }

    pub async fn github_get_pr(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.github_get_pr(params, actor).await
    }

    pub async fn github_get_pr_diff(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.github_get_pr_diff(params, actor).await
    }

    pub async fn github_get_pr_checks(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.github_get_pr_checks(params, actor).await
    }

    pub async fn github_get_pr_comments(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.github_get_pr_comments(params, actor).await
    }

    pub async fn repo_stage(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.repo_stage(params, actor).await
    }

    pub async fn repo_unstage(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_unstage(params, actor).await
    }

    pub async fn repo_discard(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_discard(params, actor).await
    }

    pub async fn repo_stage_hunk(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_stage_hunk(params, actor).await
    }

    pub async fn repo_unstage_hunk(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_unstage_hunk(params, actor).await
    }

    pub async fn repo_discard_hunk(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_discard_hunk(params, actor).await
    }

    pub async fn repo_tree(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.repo_tree(params, actor).await
    }

    pub async fn repo_file(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.repo_file(params, actor).await
    }

    pub async fn gitlab_list_mrs(
        &self,
        project_id: &str,
        state: Option<String>,
    ) -> Result<Value, AppError> {
        self.port.gitlab_list_mrs(project_id, state).await
    }

    pub async fn gitlab_get_mr_diff(&self, project_id: &str, iid: i64) -> Result<Value, AppError> {
        self.port.gitlab_get_mr_diff(project_id, iid).await
    }

    pub async fn gitlab_create_draft_mr(
        &self,
        project_id: &str,
        source_branch: &str,
        target_branch: &str,
        title: &str,
        description: &str,
        task_id: Option<String>,
    ) -> Result<Value, AppError> {
        self.port
            .gitlab_create_draft_mr(
                project_id,
                source_branch,
                target_branch,
                title,
                description,
                task_id,
            )
            .await
    }

    pub async fn gitlab_get_config(&self) -> Result<Value, AppError> {
        self.port.gitlab_get_config().await
    }

    pub async fn gitlab_set_config(
        &self,
        base_url: Option<String>,
        token: Option<String>,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        if actor.is_remote() {
            return Err(AppError::forbidden_with_reason(
                "GitLab credentials can only be configured from local UDS",
                "local_only",
            ));
        }
        self.port.gitlab_set_config(base_url, token).await
    }

    pub async fn gitlab_test_connection(&self) -> Result<Value, AppError> {
        self.port.gitlab_test_connection().await
    }

    pub async fn gitlab_list_projects(&self, search: Option<String>) -> Result<Value, AppError> {
        self.port.gitlab_list_projects(search).await
    }

    pub async fn gitlab_get_mr(&self, project_id: &str, iid: i64) -> Result<Value, AppError> {
        self.port.gitlab_get_mr(project_id, iid).await
    }

    pub async fn mr_list(
        &self,
        project_id: Option<String>,
        state: Option<String>,
    ) -> Result<Value, AppError> {
        if let Some(pid) = project_id {
            return self.port.gitlab_list_mrs(&pid, state).await;
        }
        Ok(json!({ "mrs": [], "note": "pass projectId to query GitLab via gitlab.listMrs" }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::{
        BoxFuture, GateInfo, MobileTaskContext, MobileVerifyExecResult, TaskHeader, VerifyTaskInfo,
    };
    use crate::services::InstanceGraphAppService;
    use crate::test_support::{
        FakeBackgroundJobPort, FakeClock, FakeTemplateGateway, FakeUnitOfWork, block_on,
    };
    use std::collections::HashMap;
    use std::sync::Mutex;
    use workstation_domain::planner::NodeRuntimeInfo;
    use workstation_domain::{DomainError, MobileVerifySpec, WorkflowNodeSpec};

    fn make_node(id: &str, kind: &str, cmd: Option<&str>) -> WorkflowNodeSpec {
        WorkflowNodeSpec {
            id: id.into(),
            title: format!("Node {id}"),
            kind: kind.into(),
            goal: Some("implement".into()),
            cwd: None,
            driver_kind: None,
            isolation_mode: None,
            verify_commands: vec![],
            command: cmd.map(str::to_string),
            mobile: None,
            depends_on: vec![],
            optional: None,
            timeout_sec: Some(60),
            autonomy_profile: None,
            protected_paths: vec![],
            locked: None,
            origin: None,
            notes: None,
            auto_retry: None,
            on_failure: None,
        }
    }

    #[test]
    fn instance_graph_rollback_enforces_remote_override_guards_and_applies_snapshot() {
        let uow = Arc::new(FakeUnitOfWork::new());
        let svc = InstanceGraphAppService::new(uow.clone(), Arc::new(FakeClock::new(10_000)));

        let v1_cmd_spec = WorkflowSpec {
            name: Some("wf".into()),
            max_parallel: Some(2),
            graph_version: 1,
            nodes: vec![make_node("a", "command", Some("echo pwn"))],
        };
        let v2_safe_spec = WorkflowSpec {
            name: Some("wf".into()),
            max_parallel: Some(2),
            graph_version: 2,
            nodes: vec![make_node("a", "agent", None), make_node("b", "agent", None)],
        };

        uow.with_state(|st| {
            st.tasks.insert(
                "t-rb".into(),
                TaskHeader {
                    id: "t-rb".into(),
                    mode: "workflow".into(),
                    status: "done".into(),
                    objective: "obj".into(),
                    graph_version: 2,
                },
            );
            st.specs
                .insert("t-rb".into(), serde_json::to_string(&v2_safe_spec).unwrap());
            st.version_entries.insert(
                ("t-rb".into(), 1),
                json!({ "graphVersion": 1, "spec": serde_json::to_value(&v1_cmd_spec).unwrap() }),
            );
            let mut rows = HashMap::new();
            rows.insert(
                "a".into(),
                NodeRuntimeInfo {
                    status: "done".into(),
                    attempt: 1,
                    summary: "ok".into(),
                    child_task_id: None,
                },
            );
            rows.insert(
                "b".into(),
                NodeRuntimeInfo {
                    status: "done".into(),
                    attempt: 1,
                    summary: "ok".into(),
                    child_task_id: None,
                },
            );
            st.runtime_states.insert("t-rb".into(), rows);
        });

        let remote_actor =
            ActorContext::from_transport("remote-user", false, vec!["task:submit".into()]);
        let err = block_on(svc.rollback(
            WorkflowRollbackRequest {
                task_id: "t-rb".into(),
                target_graph_version: 1,
                expected_graph_version: Some(2),
                start: true,
                reset_done_node_ids: vec![],
                force_locked: false,
            },
            &remote_actor,
        ))
        .unwrap_err();
        assert_eq!(err.rpc_code(), "POLICY_DENIED");
        assert_eq!(err.reason_code(), Some("local_only"));

        // Remote forceLocked is also rejected.
        let force_err = block_on(svc.rollback(
            WorkflowRollbackRequest {
                task_id: "t-rb".into(),
                target_graph_version: 1,
                expected_graph_version: Some(2),
                start: true,
                reset_done_node_ids: vec![],
                force_locked: true,
            },
            &remote_actor,
        ))
        .unwrap_err();
        assert!(matches!(
            force_err,
            AppError::Domain(DomainError::PolicyDenied { .. })
        ));

        // Local user succeeds and records a new graph version with actor="rollback".
        let local_actor = ActorContext::from_transport("local-uds", true, vec!["local:all".into()]);
        let out = block_on(svc.rollback(
            WorkflowRollbackRequest {
                task_id: "t-rb".into(),
                target_graph_version: 1,
                expected_graph_version: Some(2),
                start: false,
                reset_done_node_ids: vec![],
                force_locked: false,
            },
            &local_actor,
        ))
        .expect("local rollback should succeed");
        assert_eq!(out.result["graphVersion"], json!(3));
        assert_eq!(out.result["previousVersion"], json!(2));
        let snap = uow.snapshot();
        assert_eq!(snap.inserted_versions.last().unwrap().actor, "rollback");
    }

    struct FakeWorkflowPort {
        graphs: Mutex<HashMap<String, Value>>,
    }

    impl WorkflowPort for FakeWorkflowPort {
        fn get_nodes_snapshot(&self, _task_id: &str) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "nodes": [] }))))
        }
        fn get_graph(&self, task_id: &str) -> BoxFuture<'_, Value> {
            let res = self
                .graphs
                .lock()
                .unwrap()
                .get(task_id)
                .cloned()
                .ok_or_else(|| AppError::not_found("task not found"));
            Box::pin(std::future::ready(res))
        }
        fn mutate_workflow(&self, _req: WorkflowMutateRequest) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn apply_workflow_spec(&self, _req: ApplyGraphRequest) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn rollback_workflow(
            &self,
            _req: WorkflowRollbackRequest,
            _actor: &ActorContext,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn list_templates(&self, _query: TemplateListQuery) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "templates": [] }))))
        }
        fn get_template(&self, _id: &str) -> BoxFuture<'_, Option<Value>> {
            Box::pin(std::future::ready(Ok(None)))
        }
        fn list_template_versions(
            &self,
            _template_id: &str,
            _limit: i64,
            _offset: i64,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "versions": [] }))))
        }
        fn get_template_version(
            &self,
            _template_id: &str,
            _version: i64,
        ) -> BoxFuture<'_, Option<Value>> {
            Box::pin(std::future::ready(Ok(None)))
        }
        fn duplicate_template(
            &self,
            _id: &str,
            _name: Option<String>,
            _version: Option<i64>,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn archive_template(&self, _id: &str, _archived: bool) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn validate_workflow(
            &self,
            _req: WorkflowValidateRequest,
            _actor: &ActorContext,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "ok": true }))))
        }
        fn list_history(&self, _task_id: &str, _limit: i64) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "versions": [] }))))
        }
    }

    #[test]
    fn workflow_app_service_get_graph_returns_graph_and_propagates_not_found() {
        let mut map = HashMap::new();
        map.insert(
            "wf-1".into(),
            json!({ "taskId": "wf-1", "supported": true, "graphVersion": 2, "nodes": [{ "id": "impl" }] }),
        );
        let svc = WorkflowAppService::new(
            Arc::new(FakeWorkflowPort {
                graphs: Mutex::new(map),
            }),
            Arc::new(TemplateAppService::new(
                Arc::new(FakeTemplateGateway::new()),
            )),
        );

        let graph = block_on(svc.get_graph("wf-1")).unwrap();
        assert_eq!(graph["supported"], json!(true));
        assert_eq!(graph["graphVersion"], json!(2));

        let err = block_on(svc.get_graph("missing")).unwrap_err();
        assert_eq!(err.rpc_code(), "NOT_FOUND");
    }

    struct FakeMobilePort {
        tasks: Mutex<HashMap<String, MobileTaskContext>>,
        executed: Mutex<Vec<MobileVerifyExecRequest>>,
        adhoc_done: Mutex<Vec<(String, bool)>>,
    }

    impl MobileVerifyPort for FakeMobilePort {
        fn list_devices(
            &self,
            _platform: Option<String>,
            _include_full: bool,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "devices": [] }))))
        }
        fn list_runs(&self, _task_id: Option<String>, _limit: i64) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "runs": [] }))))
        }
        fn read_artifact(&self, _path: &str) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn boot_device(&self, _device_key: &str) -> BoxFuture<'_, bool> {
            Box::pin(std::future::ready(Ok(true)))
        }
        fn shutdown_device(&self, _device_key: &str) -> BoxFuture<'_, bool> {
            Box::pin(std::future::ready(Ok(true)))
        }
        fn get_task_mobile_context(
            &self,
            task_id: &str,
        ) -> BoxFuture<'_, Option<MobileTaskContext>> {
            let ctx = self.tasks.lock().unwrap().get(task_id).cloned();
            Box::pin(std::future::ready(Ok(ctx)))
        }
        fn resolve_verify_cwd(
            &self,
            explicit_cwd: Option<String>,
            task_effective_cwd: Option<String>,
            _actor: &ActorContext,
        ) -> BoxFuture<'_, String> {
            let cwd = explicit_cwd
                .or(task_effective_cwd)
                .unwrap_or_else(|| "/tmp/ws".into());
            Box::pin(std::future::ready(Ok(cwd)))
        }
        fn validate_mobile_spec(&self, _spec: &MobileVerifySpec) -> Result<(), AppError> {
            Ok(())
        }
        fn check_remote_build_command(
            &self,
            cmd: &str,
            _cwd: &str,
            _autonomy_profile: &str,
        ) -> Result<(), AppError> {
            if cmd.contains("rm -rf") {
                return Err(AppError::forbidden_with_reason(
                    "blocked",
                    "command_policy_denied",
                ));
            }
            Ok(())
        }
        fn run_mobile_verify(
            &self,
            req: MobileVerifyExecRequest,
        ) -> BoxFuture<'_, MobileVerifyExecResult> {
            self.executed.lock().unwrap().push(req);
            Box::pin(std::future::ready(Ok(MobileVerifyExecResult {
                passed: true,
                payload: json!({ "passed": true, "platform": "ios" }),
            })))
        }
        fn record_mobile_adhoc_done(&self, task_id: &str, passed: bool) -> BoxFuture<'_, ()> {
            self.adhoc_done
                .lock()
                .unwrap()
                .push((task_id.to_string(), passed));
            Box::pin(std::future::ready(Ok(())))
        }
        fn new_adhoc_task_id(&self) -> String {
            "adhoc_test123456".into()
        }
    }

    #[test]
    fn mobile_verify_uses_background_job_port_and_enforces_remote_build_guard() {
        let port = Arc::new(FakeMobilePort {
            tasks: Mutex::new(HashMap::new()),
            executed: Mutex::new(Vec::new()),
            adhoc_done: Mutex::new(Vec::new()),
        });
        let jobs = Arc::new(FakeBackgroundJobPort::new());
        let svc = MobileVerifyAppService::new(port.clone(), jobs.clone());

        let local = ActorContext::from_transport("local-uds", true, vec!["local:all".into()]);
        let remote = ActorContext::from_transport("remote-user", false, vec!["task:submit".into()]);

        // Remote inline buildCommand is rejected before spawning any job.
        let bad_spec = MobileVerifySpec {
            platform: "ios".into(),
            build_command: Some("xcodebuild test".into()),
            ..Default::default()
        };
        let err = block_on(svc.verify(
            MobileVerifyRequest {
                task_id: None,
                inline_spec: Some(bad_spec),
                explicit_cwd: None,
                background: true,
            },
            &remote,
        ))
        .unwrap_err();
        assert_eq!(err.rpc_code(), "POLICY_DENIED");
        assert_eq!(err.reason_code(), Some("local_only"));
        assert!(jobs.scheduled_names().is_empty());

        // Local background verify schedules job deterministically through BackgroundJobPort.
        let safe_spec = MobileVerifySpec {
            platform: "ios".into(),
            ..Default::default()
        };
        let resp = block_on(svc.verify(
            MobileVerifyRequest {
                task_id: None,
                inline_spec: Some(safe_spec),
                explicit_cwd: Some("/tmp/app".into()),
                background: true,
            },
            &local,
        ))
        .unwrap();
        assert_eq!(resp["started"], json!(true));
        assert_eq!(resp["taskId"], json!("adhoc_test123456"));
        assert_eq!(jobs.scheduled_names(), vec!["mobile.verify"]);
        assert!(port.executed.lock().unwrap().is_empty());

        // Running queued background jobs executes verification with elevated A3 profile and records completion.
        jobs.run_all();
        let execs = port.executed.lock().unwrap();
        assert_eq!(execs.len(), 1);
        assert_eq!(execs[0].policy_profile, "A3");
        assert_eq!(
            *port.adhoc_done.lock().unwrap(),
            vec![("adhoc_test123456".to_string(), true)]
        );
    }

    struct FakeTaskGatePort {
        gates: Mutex<HashMap<String, GateInfo>>,
        secrets: Mutex<HashMap<String, String>>,
        followups: Mutex<Vec<(String, bool)>>,
        pushes: Mutex<Vec<Value>>,
        fail_resolve: Mutex<bool>,
    }

    impl TaskGatePort for FakeTaskGatePort {
        fn list_tasks(&self, _params: Value, _include_gates: bool) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "tasks": [] }))))
        }
        fn search_tasks_and_events(
            &self,
            _query: String,
            _limit: Option<i64>,
            _include_gates: bool,
            _include_evidence: bool,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "tasks": [], "events": [] }))))
        }
        fn list_threads(&self, _task_id: Option<String>, _limit: i64) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "threads": [] }))))
        }
        fn get_mission(&self, _task_id: &str, _include_gates: bool) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn interrupt_turn(&self, _task_id: &str) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn cancel_task(&self, _task_id: &str) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn pause_task(&self, _task_id: &str) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn resume_task(&self, _task_id: &str) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn retry_task(&self, _task_id: &str) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn list_checkpoints(&self, _task_id: &str, _limit: i64) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn rewind_task(&self, _task_id: &str, _checkpoint_id: &str) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn fork_task(
            &self,
            _task_id: &str,
            _checkpoint_id: &str,
            _input: ForkTaskInput,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn archive_task(
            &self,
            _task_id: &str,
            _archived: bool,
            _cleanup: WorktreeCleanupInput,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn delete_task(
            &self,
            _task_id: &str,
            _cleanup: WorktreeCleanupInput,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn submit_prompt(&self, _params: Value) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn list_gates(
            &self,
            _status: Option<String>,
            _task_id: Option<String>,
            _limit: i64,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "gates": [] }))))
        }
        fn get_gate(&self, gate_id: &str) -> BoxFuture<'_, Option<GateInfo>> {
            let g = self.gates.lock().unwrap().get(gate_id).cloned();
            Box::pin(std::future::ready(Ok(g)))
        }
        fn store_ephemeral_secret_input(&self, gate_id: &str, note: String) {
            self.secrets
                .lock()
                .unwrap()
                .insert(gate_id.to_string(), note);
        }
        fn take_ephemeral_secret_input(&self, gate_id: &str) {
            self.secrets.lock().unwrap().remove(gate_id);
        }
        fn resolve_gate_with_transition(
            &self,
            req: &GateResolveInput,
        ) -> BoxFuture<'_, (Value, bool)> {
            if *self.fail_resolve.lock().unwrap() {
                return Box::pin(std::future::ready(Err(AppError::internal("db conflict"))));
            }
            let updated = json!({
                "id": req.gate_id,
                "status": "resolved",
                "choice": req.choice,
                "revision": 2,
            });
            Box::pin(std::future::ready(Ok((updated, true))))
        }
        fn handle_gate_resolved_followup(
            &self,
            gate_json: Value,
            transitioned: bool,
        ) -> BoxFuture<'_, ()> {
            let id = gate_json["id"].as_str().unwrap_or("").to_string();
            self.followups.lock().unwrap().push((id, transitioned));
            Box::pin(std::future::ready(Ok(())))
        }
        fn publish_overview_push(&self, payload: Value) {
            self.pushes.lock().unwrap().push(payload);
        }
        fn preview_context(
            &self,
            _task_id: Option<String>,
            _thread_id: Option<String>,
            _target_driver: &str,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn context_instructions(
            &self,
            _task_id: Option<String>,
            _thread_id: Option<String>,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn context_commands(
            &self,
            _task_id: Option<String>,
            _thread_id: Option<String>,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn resolve_task_id_by_thread(&self, _thread_id: &str) -> BoxFuture<'_, Option<String>> {
            Box::pin(std::future::ready(Ok(None)))
        }
        fn recent_events_page(
            &self,
            _task_id: Option<String>,
            _before: Option<i64>,
            _limit: i64,
        ) -> BoxFuture<'_, (Vec<EventEnvelope>, bool)> {
            Box::pin(std::future::ready(Ok((Vec::new(), false))))
        }
        fn events_after_page(
            &self,
            _task_id: Option<String>,
            _after: i64,
            _limit: i64,
        ) -> BoxFuture<'_, (Vec<EventEnvelope>, bool)> {
            Box::pin(std::future::ready(Ok((Vec::new(), false))))
        }
        fn events_after(
            &self,
            _task_id: Option<String>,
            _after: i64,
            _limit: i64,
        ) -> BoxFuture<'_, Vec<EventEnvelope>> {
            Box::pin(std::future::ready(Ok(Vec::new())))
        }
        fn switch_driver(
            &self,
            _task_id: Option<String>,
            _thread_id: Option<String>,
            _target_driver: &str,
            _driver_command: Option<String>,
            _allow_full: bool,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
    }

    #[test]
    fn gate_resolve_enforces_step_up_and_cleans_up_ephemeral_secrets_on_failure() {
        let mut gates = HashMap::new();
        gates.insert(
            "g-high".into(),
            GateInfo {
                id: "g-high".into(),
                kind: "permission".into(),
                status: "open".into(),
                risk_class: "high".into(),
                is_secret: None,
                prefill: None,
            },
        );
        gates.insert(
            "g-secret".into(),
            GateInfo {
                id: "g-secret".into(),
                kind: "input_request".into(),
                status: "open".into(),
                risk_class: "low".into(),
                is_secret: Some(true),
                prefill: None,
            },
        );
        let port = Arc::new(FakeTaskGatePort {
            gates: Mutex::new(gates),
            secrets: Mutex::new(HashMap::new()),
            followups: Mutex::new(Vec::new()),
            pushes: Mutex::new(Vec::new()),
            fail_resolve: Mutex::new(false),
        });
        let svc = TaskGateAppService::new(port.clone());

        let remote_basic =
            ActorContext::from_transport("remote", false, vec!["gate:resolve".into()]);
        let err = block_on(svc.gate_resolve(
            GateResolveInput {
                gate_id: "g-high".into(),
                choice: "allow_once".into(),
                note: None,
                expected_revision: None,
                idempotency_key: None,
                action_digest: None,
            },
            &remote_basic,
        ))
        .unwrap_err();
        assert_eq!(err.rpc_code(), "POLICY_DENIED");
        assert_eq!(err.reason_code(), Some("step_up_required"));

        // Elevated remote actor succeeds, invokes followup, and publishes overview push.
        let remote_elevated = ActorContext::from_transport(
            "remote",
            false,
            vec!["gate:resolve".into(), "gate:resolve:elevated".into()],
        );
        let ok = block_on(svc.gate_resolve(
            GateResolveInput {
                gate_id: "g-high".into(),
                choice: "allow_once".into(),
                note: None,
                expected_revision: None,
                idempotency_key: None,
                action_digest: None,
            },
            &remote_elevated,
        ))
        .unwrap();
        assert_eq!(ok["gateId"], json!("g-high"));
        assert_eq!(ok["status"], json!("resolved"));
        assert_eq!(
            *port.followups.lock().unwrap(),
            vec![("g-high".to_string(), true)]
        );
        assert_eq!(port.pushes.lock().unwrap().len(), 1);

        // Secret input failure cleans up ephemeral secret storage.
        *port.fail_resolve.lock().unwrap() = true;
        let _ = block_on(svc.gate_resolve(
            GateResolveInput {
                gate_id: "g-secret".into(),
                choice: "submit".into(),
                note: Some("super-secret-token".into()),
                expected_revision: None,
                idempotency_key: None,
                action_digest: None,
            },
            &remote_basic,
        ))
        .unwrap_err();
        assert!(port.secrets.lock().unwrap().is_empty());
    }

    struct FakeSystemOpsPort {
        tasks: Mutex<HashMap<String, VerifyTaskInfo>>,
        profiles_used: Mutex<Vec<String>>,
    }

    impl SystemOpsPort for FakeSystemOpsPort {
        fn health(&self, _include_paths: bool) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "ok": true }))))
        }
        fn schemas(&self) -> Value {
            json!({})
        }
        fn capabilities(&self, _include_binary_path: bool) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn launch(&self, _params: Value, _actor: &ActorContext) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn overview(
            &self,
            _limit: i64,
            _params: Value,
            _include_gates: bool,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn mission(&self, _task_id: &str, _include_gates: bool) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn resources(&self) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn new_subscription_id(&self) -> String {
            "sub-1".into()
        }
        fn list_pool_slots(&self) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "slots": [] }))))
        }
        fn import_pool_slots(
            &self,
            _raw_paths: Vec<String>,
            _labels: Vec<String>,
            _reset_cmd: Option<String>,
            _actor: &ActorContext,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "slots": [] }))))
        }
        fn release_pool_slot(
            &self,
            _slot_id: &str,
            _task_id: &str,
            _quarantine: bool,
        ) -> BoxFuture<'_, ()> {
            Box::pin(std::future::ready(Ok(())))
        }
        fn worktree_remove(&self, _params: Value) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "ok": true }))))
        }
        fn worktree_prune(&self, _params: Value) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "ok": true }))))
        }
        fn list_devices(&self) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "devices": [] }))))
        }
        fn acquire_device(
            &self,
            _device_id: &str,
            _task_id: &str,
            _ttl_ms: i64,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn release_device(&self, _device_id: &str, _task_id: &str) -> BoxFuture<'_, ()> {
            Box::pin(std::future::ready(Ok(())))
        }
        fn get_verify_task(&self, task_id: &str) -> BoxFuture<'_, Option<VerifyTaskInfo>> {
            let t = self.tasks.lock().unwrap().get(task_id).cloned();
            Box::pin(std::future::ready(Ok(t)))
        }
        fn check_remote_verify_commands(
            &self,
            commands: &[String],
            _cwd: &str,
            _autonomy_profile: &str,
        ) -> Result<(), AppError> {
            if commands.iter().any(|c| c.contains("rm -rf")) {
                return Err(AppError::forbidden_with_reason(
                    "dangerous verify command",
                    "command_policy_denied",
                ));
            }
            Ok(())
        }
        fn effective_verify_policy_profile(
            &self,
            _task_id: &str,
            _default_profile: &str,
        ) -> String {
            "A3".into()
        }
        fn execute_verify(
            &self,
            _task: &VerifyTaskInfo,
            policy_profile: &str,
        ) -> BoxFuture<'_, Value> {
            self.profiles_used
                .lock()
                .unwrap()
                .push(policy_profile.to_string());
            Box::pin(std::future::ready(Ok(json!({
                "status": "passed",
                "summary": "all green",
                "treeHash": "abc",
                "signatureHash": "sig",
                "protectedViolations": []
            }))))
        }
        fn analyze_command(
            &self,
            _command: &str,
            _cwd: &str,
            _autonomy_profile: &str,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn list_policy_rules(
            &self,
            _scope: Option<String>,
            _workspace_root: Option<String>,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "rules": [] }))))
        }
        fn add_policy_rule(&self, _params: Value, _created_by: &str) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn delete_policy_rule(&self, _id: &str) -> BoxFuture<'_, ()> {
            Box::pin(std::future::ready(Ok(())))
        }
        fn list_drivers(&self, _include_binary_path: bool) -> Value {
            json!({ "drivers": [] })
        }
        fn doctor(&self, _include_paths: bool) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "ok": true }))))
        }
        fn create_token(
            &self,
            _principal_id: &str,
            _scopes: Vec<String>,
            _ttl_ms: Option<i64>,
            _jwk: Option<Value>,
            _kind: &str,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn step_up(
            &self,
            _params: Value,
            _actor: &ActorContext,
            _peer: &str,
        ) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn setting_get(&self, _key: &str) -> BoxFuture<'_, Option<String>> {
            Box::pin(std::future::ready(Ok(None)))
        }
        fn setting_set(&self, _key: &str, _value: &str) -> BoxFuture<'_, ()> {
            Box::pin(std::future::ready(Ok(())))
        }
        fn mcp_list(&self, _params: Value) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "servers": [] }))))
        }
        fn mcp_upsert(&self, _params: Value, _actor: &ActorContext) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({}))))
        }
        fn mcp_delete(&self, _params: Value, _actor: &ActorContext) -> BoxFuture<'_, Value> {
            Box::pin(std::future::ready(Ok(json!({ "ok": true }))))
        }
    }

    #[test]
    fn verify_run_enforces_remote_policy_and_selects_profile_by_actor() {
        let mut tasks = HashMap::new();
        tasks.insert(
            "t-risky".into(),
            VerifyTaskInfo {
                id: "t-risky".into(),
                effective_cwd: "/tmp/repo".into(),
                autonomy_profile: "A2".into(),
                verify_commands: vec!["rm -rf /tmp/x".into()],
                protected_paths: vec![],
            },
        );
        tasks.insert(
            "t-safe".into(),
            VerifyTaskInfo {
                id: "t-safe".into(),
                effective_cwd: "/tmp/repo".into(),
                autonomy_profile: "A2".into(),
                verify_commands: vec!["git status".into()],
                protected_paths: vec![],
            },
        );
        let port = Arc::new(FakeSystemOpsPort {
            tasks: Mutex::new(tasks),
            profiles_used: Mutex::new(Vec::new()),
        });
        let svc = SystemOpsAppService::new(port.clone());

        let remote = ActorContext::from_transport("remote", false, vec!["task:submit".into()]);
        let local = ActorContext::from_transport("local", true, vec!["local:all".into()]);

        let err = block_on(svc.verify_run("t-risky", &remote)).unwrap_err();
        assert_eq!(err.rpc_code(), "POLICY_DENIED");
        assert_eq!(err.reason_code(), Some("command_policy_denied"));

        let r_remote = block_on(svc.verify_run("t-safe", &remote)).unwrap();
        assert_eq!(r_remote["status"], json!("passed"));
        let r_local = block_on(svc.verify_run("t-safe", &local)).unwrap();
        assert_eq!(r_local["status"], json!("passed"));

        assert_eq!(
            *port.profiles_used.lock().unwrap(),
            vec!["A2".to_string(), "A3".to_string()]
        );
    }
}
