use crate::AppState;
use crate::ServerConfig;
use crate::drivers;
use crate::hub::Hub;
use crate::read_model;
use crate::server::ConnAuth;
use crate::store::Store;
use crate::types::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use workstation_application::{
    ActorContext, AppError, BackgroundJob, BackgroundJobPort, BoxFuture, CommandOutcome,
    EventBroadcaster, ForkTaskInput, GateInfo, GateResolveInput, GitOpsAppService, GitOpsPort,
    InstanceGraphAppService, MobileDeviceLeaseStore, MobileRunPersistence, MobileShellRunner,
    MobileTaskContext, MobileToolBins, MobileVerifyAppService, MobileVerifyExecRequest,
    MobileVerifyExecResult, MobileVerifyPort, PortFuture, SystemOpsAppService, SystemOpsPort,
    TaskGateAppService, TaskGatePort, TemplateAppService, TemplateGateway, VerifyTaskInfo,
    WorkflowAppService, WorkflowPort, WorkflowRollbackRequest, WorktreeCleanupInput,
};
use workstation_domain::MobileVerifySpec;
use workstation_infrastructure::mobile::{self as infra_mobile, MobileToolBinsExt};
use workstation_infrastructure::{SqliteUnitOfWork, SystemClock};
use workstation_protocol::{
    ApplyGraphRequest, DeviceLease, EventEnvelope, MobileRunResult, TemplateInput,
    TemplateListQuery, WorkflowMutateRequest, WorkflowValidateRequest,
};

pub struct HubEventBroadcaster(pub Arc<Hub>);

impl EventBroadcaster for HubEventBroadcaster {
    fn broadcast(&self, ev: &EventEnvelope) {
        self.0.publish_event(ev.clone());
    }
}

pub struct TokioBackgroundJobPort;

impl BackgroundJobPort for TokioBackgroundJobPort {
    fn spawn(&self, _name: &'static str, job: BackgroundJob) {
        tokio::spawn(job);
    }
}

pub struct AppRuntime {
    pub graph: InstanceGraphAppService<SqliteUnitOfWork>,
    pub templates: Arc<TemplateAppService>,
    pub workflow: WorkflowAppService,
    pub task_gate: TaskGateAppService,
    pub mobile: MobileVerifyAppService,
    pub system: SystemOpsAppService,
    pub gitops: GitOpsAppService,
}

impl AppRuntime {
    pub fn new(weak_state: Weak<AppState>, store: Store, hub: Arc<Hub>) -> Self {
        let uow = SqliteUnitOfWork::new(store.db.clone(), Arc::new(HubEventBroadcaster(hub)));
        let graph = InstanceGraphAppService::new(uow, Arc::new(SystemClock));
        let templates = Arc::new(TemplateAppService::new(Arc::new(StoreTemplateGateway {
            store,
        })));
        let jobs: Arc<dyn BackgroundJobPort> = Arc::new(TokioBackgroundJobPort);

        let workflow = WorkflowAppService::new(
            Arc::new(ServerWorkflowPort {
                state: weak_state.clone(),
            }),
            templates.clone(),
        );
        let task_gate = TaskGateAppService::new(Arc::new(ServerTaskGatePort {
            state: weak_state.clone(),
        }));
        let mobile = MobileVerifyAppService::new(
            Arc::new(ServerMobileVerifyPort {
                state: weak_state.clone(),
            }),
            jobs,
        );
        let system = SystemOpsAppService::new(Arc::new(ServerSystemOpsPort {
            state: weak_state.clone(),
        }));
        let gitops = GitOpsAppService::new(Arc::new(ServerGitOpsPort { state: weak_state }));

        Self {
            graph,
            templates,
            workflow,
            task_gate,
            mobile,
            system,
            gitops,
        }
    }
}

fn upgrade_state(weak: &Weak<AppState>) -> Result<Arc<AppState>, AppError> {
    weak.upgrade()
        .ok_or_else(|| AppError::internal("server state unavailable"))
}

fn auth_from_actor(actor: &ActorContext) -> ConnAuth {
    ConnAuth {
        scopes: actor.scopes.clone(),
        full: actor.is_local_full(),
        principal: actor.actor_id.clone(),
        peer: String::new(),
    }
}

fn app_err_from_rpc(e: RpcError) -> AppError {
    AppError::Wire {
        code: e.code,
        domain_code: e.domain_code,
        message: e.message,
        reason_code: e.reason_code,
        retryable: e.retryable,
        http_status: e.http_status,
        details: e.details,
    }
}

fn check_remote_verify_commands_app(
    commands: &[String],
    cwd: &str,
    autonomy_profile: &str,
) -> Result<(), AppError> {
    for cmd in commands {
        let (decision, analysis) = workstation_application::policy::evaluate_shell_with_analysis(
            cmd,
            cwd,
            autonomy_profile,
        );
        if !decision.allowed_without_gate || !analysis.parse_ok {
            return Err(AppError::forbidden_with_reason(
                format!(
                    "command '{}' blocked by shell policy on remote session (risk={}): {}",
                    cmd, decision.risk_class, decision.reason
                ),
                "command_policy_denied",
            ));
        }
    }
    Ok(())
}

pub struct StoreTemplateGateway {
    pub store: Store,
}

impl TemplateGateway for StoreTemplateGateway {
    fn create_template(&self, input: TemplateInput) -> BoxFuture<'_, Value> {
        let store = self.store.clone();
        Box::pin(async move { store.create_template(input).await.map_err(app_err_from_rpc) })
    }

    fn save_draft(&self, input: TemplateInput) -> BoxFuture<'_, Value> {
        let store = self.store.clone();
        Box::pin(async move {
            store
                .save_template_draft(input)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn publish_template(&self, input: TemplateInput) -> BoxFuture<'_, Value> {
        let store = self.store.clone();
        Box::pin(async move {
            store
                .publish_template(input)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn rollback_template(&self, input: TemplateInput) -> BoxFuture<'_, Value> {
        let store = self.store.clone();
        Box::pin(async move {
            let id = input.resolved_id().unwrap_or_default();
            let ver = input.version.unwrap_or(0);
            store
                .rollback_template(&id, ver, input.note, input.expected_head_version)
                .await
                .map_err(app_err_from_rpc)
        })
    }
}

struct ServerWorkflowPort {
    state: Weak<AppState>,
}

impl WorkflowPort for ServerWorkflowPort {
    fn get_nodes_snapshot(&self, task_id: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let snap = state
                .store
                .get_workflow_nodes_snapshot(&tid)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({
                "nodes": snap.nodes,
                "spec": snap.spec,
                "graphVersion": snap.graph_version,
            }))
        })
    }

    fn get_graph(&self, task_id: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            read_model::build_workflow_graph(&state, &tid)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn mutate_workflow(&self, req: WorkflowMutateRequest) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .supervisor
                .mutate_workflow_request(&state, req)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn apply_workflow_spec(&self, req: ApplyGraphRequest) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .supervisor
                .apply_workflow_request(&state, req)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn rollback_workflow(
        &self,
        req: WorkflowRollbackRequest,
        actor: &ActorContext,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let actor = actor.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .supervisor
                .rollback_workflow_request(&state, req, &actor)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn list_templates(&self, query: TemplateListQuery) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .list_templates(
                    query.category,
                    query.query,
                    query.include_archived,
                    query.limit,
                    query.offset,
                )
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn get_template(&self, id: &str) -> BoxFuture<'_, Option<Value>> {
        let weak = self.state.clone();
        let id = id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .get_template(&id)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn list_template_versions(
        &self,
        template_id: &str,
        limit: i64,
        offset: i64,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = template_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .list_template_versions(&tid, limit, offset)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn get_template_version(
        &self,
        template_id: &str,
        version: i64,
    ) -> BoxFuture<'_, Option<Value>> {
        let weak = self.state.clone();
        let tid = template_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .get_template_version(&tid, version)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn duplicate_template(
        &self,
        id: &str,
        name: Option<String>,
        version: Option<i64>,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let id = id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .duplicate_template(&id, name, version)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn archive_template(&self, id: &str, archived: bool) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let id = id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .archive_template(&id, archived)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn validate_workflow(
        &self,
        req: WorkflowValidateRequest,
        actor: &ActorContext,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let mode = req.mode.unwrap_or_else(|| "instance".to_string());
            let verify_commands = req.verify_commands.unwrap_or_default();
            let cwd = match req.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(c) => {
                    let canon = crate::workspace::resolve_allowed_workspace_root(&state, &auth, c)
                        .await
                        .map_err(app_err_from_rpc)?;
                    Some(canon.to_string_lossy().into_owned())
                }
                None => None,
            };
            let detected = match cwd.as_deref() {
                Some(c) => crate::verify::detect_verify_commands_async(Path::new(c)).await,
                None => Vec::new(),
            };
            let has_parent_mobile = req.has_parent_mobile.unwrap_or(false);
            let v = crate::workflow_validate::validate_workflow_spec(
                &req.spec,
                &crate::workflow_validate::ValidateContext {
                    mode,
                    base_cwd: cwd,
                    verify_commands,
                    detected_commands: detected.clone(),
                    has_parent_mobile,
                },
            );
            let mut vv = serde_json::to_value(v).unwrap_or(Value::Null);
            if let Some(obj) = vv.as_object_mut() {
                obj.insert("detectedCommands".into(), json!(detected));
            }
            Ok(vv)
        })
    }

    fn list_history(&self, task_id: &str, limit: i64) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .list_workflow_graph_history(&tid, limit)
                .await
                .map_err(app_err_from_rpc)
        })
    }
}

struct ServerTaskGatePort {
    state: Weak<AppState>,
}

async fn resolve_task_for_context_ids(
    state: &Arc<AppState>,
    task_id: Option<&str>,
    thread_id: Option<&str>,
) -> Result<TaskRecord, AppError> {
    if let Some(tid) = task_id {
        return state
            .store
            .get_task(tid)
            .await
            .map_err(app_err_from_rpc)?
            .ok_or_else(|| AppError::not_found("task not found"));
    }
    if let Some(th) = thread_id {
        if let Some(t) = state
            .store
            .get_task_by_thread(th)
            .await
            .map_err(app_err_from_rpc)?
        {
            return Ok(t);
        }
        if let Some(t) = state.store.get_task(th).await.map_err(app_err_from_rpc)? {
            return Ok(t);
        }
    }
    Err(AppError::not_found(
        "task/thread not found for context operation",
    ))
}

impl TaskGatePort for ServerTaskGatePort {
    fn list_tasks(&self, params: Value, include_gates: bool) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(50);
            let status = params
                .get("status")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            let cur_ts = params.get("cursorUpdatedAt").and_then(Value::as_i64);
            let cur_id = params
                .get("cursorId")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            let archive_filter = crate::store::ArchiveFilter::from_rpc_params(&params);
            let tasks = state
                .store
                .list_tasks_with_archive(status, archive_filter, limit, cur_ts, cur_id)
                .await
                .map_err(app_err_from_rpc)?;
            let next = tasks
                .last()
                .map(|t| json!({ "cursorUpdatedAt": t.updated_at, "cursorId": t.id }));
            let open_g = if include_gates {
                state
                    .store
                    .list_gates(Some("open".into()), None, 200)
                    .await
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let seq_max = tasks.iter().map(|t| t.last_seq).max().unwrap_or(0);
            Ok(json!({
                "tasks": tasks,
                "gates": open_g,
                "nextCursor": next,
                "seq": seq_max,
                "version": seq_max,
            }))
        })
    }

    fn list_threads(&self, task_id: Option<String>, limit: i64) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let mut threads = Vec::new();
            if let Some(tid) = task_id {
                if let Some(t) = state.store.get_task(&tid).await.map_err(app_err_from_rpc)? {
                    let id = t.thread_id.clone().unwrap_or_else(|| t.id.clone());
                    threads.push(json!({
                        "id": id, "threadId": id, "taskId": t.id,
                        "driverKind": t.driver_kind, "status": t.status, "title": t.title
                    }));
                }
            } else {
                let ts = state
                    .store
                    .list_tasks(None, limit, None, None)
                    .await
                    .unwrap_or_default();
                for t in ts {
                    let id = t.thread_id.clone().unwrap_or_else(|| t.id.clone());
                    threads.push(json!({
                        "id": id, "threadId": id, "taskId": t.id,
                        "driverKind": t.driver_kind, "status": t.status, "title": t.title
                    }));
                }
            }
            Ok(json!({ "threads": threads }))
        })
    }

    fn get_mission(&self, task_id: &str, include_gates: bool) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            read_model::build_mission(&state, &tid, include_gates)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn interrupt_turn(&self, task_id: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let t = state
                .supervisor
                .interrupt_turn(&state, &tid)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({ "ok": true, "task": t, "status": t.status }))
        })
    }

    fn cancel_task(&self, task_id: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let t = state
                .supervisor
                .cancel_task(&state, &tid)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({ "task": t, "status": t.status }))
        })
    }

    fn pause_task(&self, task_id: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let t = state
                .supervisor
                .pause_task(&state, &tid)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({ "task": t, "status": t.status }))
        })
    }

    fn resume_task(&self, task_id: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let t = state
                .supervisor
                .resume_task(&state, &tid)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({ "task": t, "status": t.status }))
        })
    }

    fn retry_task(&self, task_id: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let t = state
                .supervisor
                .retry_task(&state, &tid)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({ "task": t, "status": t.status }))
        })
    }

    fn list_checkpoints(&self, task_id: &str, limit: i64) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let task = state
                .store
                .get_task(&tid)
                .await
                .map_err(app_err_from_rpc)?
                .ok_or_else(|| AppError::not_found("task not found"))?;
            let checkpoints = state
                .store
                .list_checkpoints(&task.id, limit)
                .await
                .map_err(app_err_from_rpc)?;
            let is_git = crate::gitops::is_git_repo(Path::new(&task.effective_cwd)).await;
            Ok(json!({
                "taskId": task.id,
                "isGitRepo": is_git,
                "checkpoints": checkpoints,
            }))
        })
    }

    fn rewind_task(&self, task_id: &str, checkpoint_id: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        let cid = checkpoint_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .supervisor
                .rewind_task(&state, &tid, &cid)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn fork_task(
        &self,
        task_id: &str,
        checkpoint_id: &str,
        input: ForkTaskInput,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        let cid = checkpoint_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .supervisor
                .fork_task(
                    &state,
                    &tid,
                    &cid,
                    crate::supervisor::ForkTaskOptions {
                        title: input.title,
                        prompt: input.prompt,
                        driver_kind: input.driver_kind,
                        authorize_local: input.authorize_local,
                    },
                )
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn archive_task(
        &self,
        task_id: &str,
        archived: bool,
        cleanup: WorktreeCleanupInput,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let opts = crate::supervisor::WorktreeCleanupOptions {
                force: cleanup.force,
                keep_worktree: cleanup.keep_worktree,
            };
            state
                .supervisor
                .archive_task(&state, &tid, archived, opts)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn delete_task(&self, task_id: &str, cleanup: WorktreeCleanupInput) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let opts = crate::supervisor::WorktreeCleanupOptions {
                force: cleanup.force,
                keep_worktree: cleanup.keep_worktree,
            };
            state
                .supervisor
                .delete_task(&state, &tid, opts)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn submit_prompt(&self, params: Value) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let req: PromptSubmitRequest = serde_json::from_value(params)
                .map_err(|e| AppError::invalid(format!("invalid prompt.submit: {}", e)))?;
            state
                .supervisor
                .submit_prompt(&state, &req)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn list_gates(
        &self,
        status: Option<String>,
        task_id: Option<String>,
        limit: i64,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let gates = state
                .store
                .list_gates(status, task_id, limit)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({ "gates": gates }))
        })
    }

    fn get_gate(&self, gate_id: &str) -> BoxFuture<'_, Option<GateInfo>> {
        let weak = self.state.clone();
        let gid = gate_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let g = state.store.get_gate(&gid).await.map_err(app_err_from_rpc)?;
            Ok(g.map(|g| GateInfo {
                id: g.id,
                kind: g.kind,
                status: g.status,
                risk_class: g.risk_class,
                is_secret: g.is_secret,
                prefill: g.prefill,
            }))
        })
    }

    fn store_ephemeral_secret_input(&self, gate_id: &str, note: String) {
        if let Some(state) = self.state.upgrade() {
            state.supervisor.store_ephemeral_secret_input(gate_id, note);
        }
    }

    fn take_ephemeral_secret_input(&self, gate_id: &str) {
        if let Some(state) = self.state.upgrade() {
            let _ = state.supervisor.take_ephemeral_secret_input(gate_id);
        }
    }

    fn resolve_gate_with_transition(&self, req: &GateResolveInput) -> BoxFuture<'_, (Value, bool)> {
        let weak = self.state.clone();
        let rpc_req = GateResolveRequest {
            gate_id: req.gate_id.clone(),
            choice: req.choice.clone(),
            note: req.note.clone(),
            expected_revision: req.expected_revision,
            idempotency_key: req.idempotency_key.clone(),
            action_digest: req.action_digest.clone(),
        };
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (updated, transitioned) = state
                .store
                .resolve_gate_with_transition(&rpc_req)
                .await
                .map_err(app_err_from_rpc)?;
            let val =
                serde_json::to_value(&updated).map_err(|e| AppError::internal(e.to_string()))?;
            Ok((val, transitioned))
        })
    }

    fn handle_gate_resolved_followup(
        &self,
        gate_json: Value,
        transitioned: bool,
    ) -> BoxFuture<'_, ()> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let updated: GateRecord =
                serde_json::from_value(gate_json).map_err(|e| AppError::internal(e.to_string()))?;
            if transitioned {
                state
                    .supervisor
                    .handle_gate_resolved_followup(&state, &updated)
                    .await;
            } else {
                state.supervisor.notify_gate_resolved(updated);
            }
            Ok(())
        })
    }

    fn publish_overview_push(&self, payload: Value) {
        if let Some(state) = self.state.upgrade() {
            state.hub.publish_push("overview", payload);
        }
    }

    fn preview_context(
        &self,
        task_id: Option<String>,
        thread_id: Option<String>,
        target_driver: &str,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let target = target_driver.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let task =
                resolve_task_for_context_ids(&state, task_id.as_deref(), thread_id.as_deref())
                    .await?;
            let cap = crate::capsule::build_capsule(&state.store, &task, &target).await;
            Ok(json!({
                "threadId": task.thread_id.unwrap_or_else(|| task.id.clone()),
                "taskId": task.id,
                "fromDriver": task.driver_kind,
                "targetDriverKind": target,
                "estimatedTokens": cap.estimated_tokens,
                "estimated_tokens": cap.estimated_tokens,
                "omittedCount": cap.omitted_count,
                "omitted_count": cap.omitted_count,
                "summaryMarkdown": cap.summary_markdown,
                "capsule": cap.capsule,
            }))
        })
    }

    fn context_instructions(
        &self,
        task_id: Option<String>,
        thread_id: Option<String>,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let task =
                resolve_task_for_context_ids(&state, task_id.as_deref(), thread_id.as_deref())
                    .await?;
            let cwd = task.effective_cwd.clone();
            let files =
                tokio::task::spawn_blocking(move || crate::mcp::discover_instructions(&cwd))
                    .await
                    .map_err(|e| AppError::internal(e.to_string()))?;
            let registry = state.store.list_mcp_servers_raw().await;
            let overrides = state.store.get_task_mcp_servers(&task.id).await;
            let allow_custom = state.supervisor.is_local_trusted(&task.id);

            let mut mcp_servers: Vec<crate::mcp::McpServerSummary> = registry
                .iter()
                .filter(|r| r.enabled && r.matches_workspace(&task.effective_cwd))
                .map(|r| r.summary("registry"))
                .collect();
            for (idx, entry) in overrides.iter().enumerate() {
                if !allow_custom && crate::mcp::is_stdio_acp_entry(entry) {
                    continue;
                }
                let summary = crate::mcp::summarize_acp_entry(entry, idx, "session");
                if let Some(existing) = mcp_servers.iter_mut().find(|s| s.name == summary.name) {
                    *existing = summary;
                } else {
                    mcp_servers.push(summary);
                }
            }

            Ok(json!({
                "taskId": task.id,
                "effectiveCwd": task.effective_cwd,
                "files": files,
                "mcpServers": mcp_servers,
            }))
        })
    }

    fn context_commands(
        &self,
        task_id: Option<String>,
        thread_id: Option<String>,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let task =
                resolve_task_for_context_ids(&state, task_id.as_deref(), thread_id.as_deref())
                    .await?;
            let cwd = task.effective_cwd.clone();
            let driver_kind = task.driver_kind.clone();
            let commands = tokio::task::spawn_blocking(move || {
                crate::mcp::discover_commands(&cwd, &driver_kind)
            })
            .await
            .map_err(|e| AppError::internal(e.to_string()))?;
            Ok(json!({
                "taskId": task.id,
                "effectiveCwd": task.effective_cwd,
                "driverKind": task.driver_kind,
                "commands": commands,
            }))
        })
    }

    fn resolve_task_id_by_thread(&self, thread_id: &str) -> BoxFuture<'_, Option<String>> {
        let weak = self.state.clone();
        let th = thread_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            if let Ok(Some(t)) = state.store.get_task_by_thread(&th).await {
                return Ok(Some(t.id));
            }
            if let Ok(Some(t)) = state.store.get_task(&th).await {
                return Ok(Some(t.id));
            }
            Ok(None)
        })
    }

    fn recent_events_page(
        &self,
        task_id: Option<String>,
        before: Option<i64>,
        limit: i64,
    ) -> BoxFuture<'_, (Vec<EventEnvelope>, bool)> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            Ok(state.store.recent_events_page(task_id, before, limit).await)
        })
    }

    fn events_after_page(
        &self,
        task_id: Option<String>,
        after: i64,
        limit: i64,
    ) -> BoxFuture<'_, (Vec<EventEnvelope>, bool)> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .events_after_page(task_id, after, limit)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn events_after(
        &self,
        task_id: Option<String>,
        after: i64,
        limit: i64,
    ) -> BoxFuture<'_, Vec<EventEnvelope>> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .events_after(task_id, after, limit)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn switch_driver(
        &self,
        task_id: Option<String>,
        thread_id: Option<String>,
        target_driver: &str,
        driver_command: Option<String>,
        allow_full: bool,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let target = target_driver.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let task =
                resolve_task_for_context_ids(&state, task_id.as_deref(), thread_id.as_deref())
                    .await?;
            state
                .supervisor
                .switch_driver(&state, &task.id, &target, driver_command, allow_full)
                .await
                .map_err(app_err_from_rpc)
        })
    }
}

struct ServerMobileVerifyPort {
    state: Weak<AppState>,
}

impl MobileVerifyPort for ServerMobileVerifyPort {
    fn list_devices(&self, platform: Option<String>, include_full: bool) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let tools = mobile_tool_bins(&state.config);
            Ok(mobile_list_devices(&state.store, platform.as_deref(), &tools, include_full).await)
        })
    }

    fn list_runs(&self, task_id: Option<String>, limit: i64) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            Ok(json!({ "runs": state.store.list_mobile_runs(task_id, limit).await }))
        })
    }

    fn read_artifact(&self, path: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let pstr = path.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let artifacts_dir = state.store.artifacts_dir();
            tokio::task::spawn_blocking(move || -> RpcResult<Value> {
                let base_dir = std::fs::canonicalize(artifacts_dir)
                    .map_err(|_| RpcError::not_found("artifacts dir not found"))?;
                let canon = std::fs::canonicalize(&pstr)
                    .map_err(|_| RpcError::not_found("screenshot artifact not found"))?;
                if !canon.starts_with(&base_dir) {
                    return Err(RpcError::forbidden(
                        "artifact path must be inside workstation-server artifacts dir",
                    ));
                }
                if canon.extension().and_then(|s| s.to_str()) != Some("png") {
                    return Err(RpcError::invalid(
                        "only png screenshot artifacts are served",
                    ));
                }
                let meta = std::fs::metadata(&canon).map_err(RpcError::internal)?;
                if meta.len() > 12 * 1024 * 1024 {
                    return Err(RpcError::invalid("screenshot file exceeds 12MB"));
                }
                use base64::Engine;
                let bytes = std::fs::read(&canon).map_err(RpcError::internal)?;
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                Ok(json!({
                    "path": canon.to_string_lossy(),
                    "bytes": bytes.len(),
                    "base64": b64
                }))
            })
            .await
            .map_err(|e| AppError::internal(e.to_string()))?
            .map_err(app_err_from_rpc)
        })
    }

    fn boot_device(&self, device_key: &str) -> BoxFuture<'_, bool> {
        let weak = self.state.clone();
        let dk = device_key.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let tools = mobile_tool_bins(&state.config);
            mobile_boot_device(&dk, &tools)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn shutdown_device(&self, device_key: &str) -> BoxFuture<'_, bool> {
        let weak = self.state.clone();
        let dk = device_key.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let tools = mobile_tool_bins(&state.config);
            mobile_shutdown_device(&dk, &tools)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn get_task_mobile_context(&self, task_id: &str) -> BoxFuture<'_, Option<MobileTaskContext>> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let Some(task) = state.store.get_task(&tid).await.map_err(app_err_from_rpc)? else {
                return Ok(None);
            };
            let mobile_spec = state.store.get_task_mobile_spec(&tid).await;
            Ok(Some(MobileTaskContext {
                task_id: task.id,
                effective_cwd: task.effective_cwd,
                autonomy_profile: task.autonomy_profile,
                mobile_spec,
            }))
        })
    }

    fn resolve_verify_cwd(
        &self,
        explicit_cwd: Option<String>,
        task_effective_cwd: Option<String>,
        actor: &ActorContext,
    ) -> BoxFuture<'_, String> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let cwd_p = if let Some(c) = explicit_cwd
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                crate::workspace::resolve_allowed_workspace_root(&state, &auth, c)
                    .await
                    .map_err(app_err_from_rpc)?
            } else if let Some(eff_raw) = task_effective_cwd {
                let eff = eff_raw.trim();
                let wt_root = state.config.home.join("worktrees");
                if let (Ok(canon_eff), Ok(canon_wt)) =
                    (std::fs::canonicalize(eff), std::fs::canonicalize(&wt_root))
                    && canon_eff.starts_with(&canon_wt)
                    && !crate::drivers::has_sensitive_dir_component(&canon_eff)
                {
                    canon_eff
                } else {
                    crate::workspace::resolve_allowed_workspace_root(&state, &auth, eff)
                        .await
                        .map_err(app_err_from_rpc)?
                }
            } else {
                crate::workspace::resolve_allowed_workspace_root(&state, &auth, ".")
                    .await
                    .map_err(app_err_from_rpc)?
            };
            Ok(cwd_p.to_string_lossy().into_owned())
        })
    }

    fn validate_mobile_spec(&self, spec: &MobileVerifySpec) -> Result<(), AppError> {
        workstation_application::validate_mobile_spec(spec).map_err(AppError::invalid)
    }

    fn check_remote_build_command(
        &self,
        cmd: &str,
        cwd: &str,
        autonomy_profile: &str,
    ) -> Result<(), AppError> {
        check_remote_verify_commands_app(&[cmd.to_string()], cwd, autonomy_profile)
    }

    fn run_mobile_verify(
        &self,
        req: MobileVerifyExecRequest,
    ) -> BoxFuture<'_, MobileVerifyExecResult> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let tools = mobile_tool_bins(&state.config);
            let cwd_p = PathBuf::from(&req.cwd);
            let r = mobile_run_verify_with_policy(
                &state.store,
                &req.task_id,
                &cwd_p,
                &req.spec,
                &tools,
                &req.policy_profile,
            )
            .await;
            Ok(MobileVerifyExecResult {
                passed: r.passed,
                payload: mobile_to_value(&r),
            })
        })
    }

    fn record_mobile_adhoc_done(&self, task_id: &str, passed: bool) -> BoxFuture<'_, ()> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .record_mobile_adhoc_done(&tid, passed)
                .await
                .ok();
            Ok(())
        })
    }

    fn new_adhoc_task_id(&self) -> String {
        format!("adhoc_{}", &new_id("mvr")[..10])
    }
}

pub(crate) fn build_capability_manifest(
    state: &AppState,
    include_binary_path: bool,
) -> workstation_protocol::CapabilityManifest {
    let mut drivers_list = crate::supervisor::AgentDriverRegistry::default_registry()
        .describe_drivers(state.config.omp_bin.as_deref());
    if !include_binary_path {
        for d in &mut drivers_list {
            d.binary_path = None;
        }
    }
    workstation_protocol::CapabilityManifest {
        schema_version: 1,
        engine: "rust-workstation-server".into(),
        server_version: env!("CARGO_PKG_VERSION").into(),
        protocol_version: 1,
        capabilities: crate::server::RpcRouter::default_router().capability_descriptors(),
        drivers: drivers_list,
    }
}

fn list_drivers_payload(state: &AppState, include_binary_path: bool) -> Value {
    let drivers_list: Vec<Value> = crate::supervisor::AgentDriverRegistry::default_registry()
        .describe_drivers(state.config.omp_bin.as_deref())
        .into_iter()
        .map(|d| {
            let kind = if d.id == "acp" {
                d.aliases.first().cloned().unwrap_or_else(|| d.id.clone())
            } else {
                d.id.clone()
            };
            let mut obj = json!({
                "kind": kind,
                "id": d.id,
                "label": d.label,
                "available": d.available,
                "capabilities": d.capabilities,
                "supportsCustomCommand": d.supports_custom_command,
            });
            if include_binary_path
                && let Some(path) = d.binary_path
                && let Some(map) = obj.as_object_mut()
            {
                map.insert("binaryPath".into(), json!(path));
            }
            obj
        })
        .collect();
    json!({ "drivers": drivers_list })
}

pub(crate) fn doctor_payload(
    omp_path: Option<String>,
    git_ok: bool,
    socket_path: &Path,
    include_paths: bool,
) -> Value {
    let omp_ok = omp_path.is_some();
    let mut omp_check = json!({ "name": "omp_binary", "ok": omp_ok });
    let mut socket_check = json!({ "name": "socket", "ok": true });
    if include_paths {
        if let Some(map) = omp_check.as_object_mut() {
            map.insert("path".into(), json!(omp_path.unwrap_or_default()));
        }
        if let Some(map) = socket_check.as_object_mut() {
            map.insert("path".into(), json!(socket_path));
        }
    }
    json!({
        "ok": omp_ok && git_ok,
        "checks": [
            { "name": "sqlite_wal", "ok": true },
            { "name": "git", "ok": git_ok },
            omp_check,
            socket_check,
        ]
    })
}

async fn resolve_pool_import_paths(
    state: &AppState,
    auth: &ConnAuth,
    raw_paths: &[String],
) -> RpcResult<Vec<String>> {
    let mut existing_by_canon = std::collections::HashMap::<PathBuf, String>::new();
    for slot in state.store.list_pool_slots().await {
        if let Ok(existing_canon) = tokio::fs::canonicalize(&slot.root_path).await {
            existing_by_canon
                .entry(existing_canon)
                .or_insert(slot.root_path);
        }
    }
    let mut paths = Vec::with_capacity(raw_paths.len());
    for p in raw_paths {
        let canon = crate::workspace::resolve_allowed_workspace_root(state, auth, p).await?;
        let chosen = if let Some(existing_root) = existing_by_canon.get(&canon) {
            existing_root.clone()
        } else {
            let stored = if auth.full {
                p.trim().to_string()
            } else {
                canon.to_string_lossy().into_owned()
            };
            existing_by_canon.insert(canon, stored.clone());
            stored
        };
        paths.push(chosen);
    }
    Ok(paths)
}

async fn execute_workstation_launch(
    state: &Arc<AppState>,
    params: Value,
    actor: &ActorContext,
) -> Result<Value, AppError> {
    let auth = auth_from_actor(actor);
    let mut req: LaunchRequest = serde_json::from_value(params)
        .map_err(|e| AppError::invalid(format!("invalid launch params: {}", e)))?;
    if req.goal.trim().is_empty() {
        return Err(AppError::invalid("goal must not be empty"));
    }
    let mode = req.mode.clone().unwrap_or_else(|| "autonomy".into());
    if !matches!(mode.as_str(), "autonomy" | "workflow" | "session") {
        return Err(AppError::invalid(format!("unknown launch mode '{}'", mode)));
    }
    workstation_application::security_policy::reject_remote_driver_overrides(
        actor,
        req.driver_kind.as_deref(),
        req.driver_command.as_deref(),
    )?;
    if !actor.is_local_full() && !req.verify_commands.is_empty() {
        return Err(AppError::forbidden_with_reason(
            "custom verifyCommands are not allowed on remote sessions (requires local UDS auth.full)",
            "local_only",
        ));
    }
    if let Some(ms) = &req.mobile {
        workstation_application::security_policy::reject_remote_mobile_build_override(actor, ms)?;
    }
    if !actor.is_local_full() {
        for entry in &req.mcp_servers {
            if crate::mcp::is_stdio_acp_entry(entry) {
                return Err(AppError::forbidden_with_reason(
                    "stdio mcpServers overrides are not allowed on remote sessions (requires local UDS auth.full)",
                    "local_only",
                ));
            }
        }
    }
    let raw_cwd = req
        .cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(".");
    let canon_cwd = crate::workspace::resolve_allowed_workspace_root(state, &auth, raw_cwd)
        .await
        .map_err(app_err_from_rpc)?;
    if !req.attachments.is_empty() {
        crate::attachments::validate_attachments(&canon_cwd, &state.config.home, &req.attachments)
            .map_err(app_err_from_rpc)?;
    }
    req.cwd = Some(canon_cwd.to_string_lossy().into_owned());
    if req.isolation_mode.is_none() {
        req.isolation_mode = Some("auto".into());
    }
    if req.autonomy_profile.is_none() {
        req.autonomy_profile = Some("A2".into());
    }
    if req.driver_kind.is_none() {
        req.driver_kind = Some("omp-rpc".into());
    }

    // Auto-detect verify commands if empty for non-session modes, caching the result
    // so workflow preflight validation does not probe the workspace a second time.
    let mut cached_detected_verify: Option<Vec<String>> = None;
    if req.verify_commands.is_empty()
        && mode != "session"
        && let Some(cwd) = &req.cwd
    {
        let detected = crate::verify::detect_verify_commands_async(Path::new(cwd)).await;
        if !detected.is_empty() {
            req.verify_commands = detected.clone();
        }
        cached_detected_verify = Some(detected);
    }
    let cwd_for_prot = req.cwd.as_deref().unwrap_or(".");
    for sp in
        crate::verify::extract_script_protected_paths(&req.verify_commands, Path::new(cwd_for_prot))
    {
        let already = req.protected_paths.iter().any(|existing| {
            let mut norm = existing.as_str();
            while let Some(rest) = norm.strip_prefix("./") {
                norm = rest;
            }
            norm == sp
        });
        if !already {
            req.protected_paths.push(sp);
        }
    }

    let mut src_tpl_id: Option<String> = None;
    let mut src_tpl_ver: Option<i64> = None;
    let mut parsed_workflow_spec: Option<crate::workflow::WorkflowSpec> = None;
    if mode == "workflow" {
        let mut ws: crate::workflow::WorkflowSpec = if let Some(v) = &req.workflow_spec {
            src_tpl_id = req
                .template_id
                .clone()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            src_tpl_ver = req.template_version;
            let sp = serde_json::from_value(v.clone())
                .map_err(|e| AppError::invalid(format!("workflowSpec 格式错误: {}", e)))?;
            workstation_application::security_policy::reject_remote_workflow_spec_overrides(
                actor, &sp,
            )?;
            sp
        } else if let Some(tid) = req
            .template_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let (sp, ver) = state
                .store
                .resolve_workflow_template_spec(tid, req.template_version)
                .await
                .map_err(app_err_from_rpc)?;
            workstation_application::security_policy::reject_remote_workflow_spec_overrides(
                actor, &sp,
            )?;
            src_tpl_id = Some(tid.to_string());
            src_tpl_ver = Some(ver);
            sp
        } else {
            crate::workflow::builtin_workflow_with_verify(
                &req.goal,
                req.mobile.clone(),
                &req.verify_commands,
            )
        };
        ws.graph_version = 1;
        if let Err(e) = crate::workflow::validate_dag(&ws) {
            return Err(AppError::invalid(e));
        }
        req.workflow_spec = Some(serde_json::to_value(&ws).unwrap_or(Value::Null));
        parsed_workflow_spec = Some(ws);
    }

    let mobile_spec_json = req
        .mobile
        .as_ref()
        .map(|ms| serde_json::to_string(ms).unwrap_or_default());
    let workflow_spec_json = req.workflow_spec.as_ref().map(|ws| ws.to_string());
    let (
        layout_json,
        workflow_nodes,
        initial_graph_version_spec_json,
        initial_graph_version_actor,
        initial_graph_version_reason,
    ) = if mode == "workflow"
        && let Some(wspec) = parsed_workflow_spec.as_ref()
    {
        let init_layout =
            crate::workflow_templates::complete_layout(req.workflow_layout.as_ref(), wspec);
        let nodes = wspec
            .nodes
            .iter()
            .map(|n| crate::store::LaunchWorkflowNodeSeed {
                node_id: n.id.clone(),
                title: n.title.clone(),
                kind: n.kind.clone(),
            })
            .collect();
        let gv_spec_json =
            serde_json::to_string(wspec).map_err(|e| AppError::internal(e.to_string()))?;
        let gv_reason = if src_tpl_id.is_some() {
            "从模板/蓝图实例化初始图"
        } else {
            "初始工作流拓扑"
        };
        (
            Some(init_layout.to_string()),
            nodes,
            Some(gv_spec_json),
            Some("launch".to_string()),
            Some(gv_reason.to_string()),
        )
    } else {
        (None, Vec::new(), None, None, None)
    };

    let work_units = if mode != "session" {
        req.acceptance_contract
            .as_ref()
            .and_then(|c| c.get("criteria"))
            .and_then(Value::as_array)
            .map(|crit| {
                crit.iter()
                    .take(10)
                    .enumerate()
                    .map(|(i, c)| {
                        let title = c
                            .get("description")
                            .or_else(|| c.get("title"))
                            .and_then(Value::as_str)
                            .unwrap_or("验收标准")
                            .to_string();
                        (format!("wu_crit_{}", i), title, "pending".to_string())
                    })
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let origin = if actor.is_local_full() {
        "local"
    } else {
        "remote"
    }
    .to_string();
    let bundle = crate::store::LaunchTaskBundle {
        req: req.clone(),
        mode: mode.clone(),
        origin,
        mobile_spec_json,
        workflow_spec_json,
        source_template_id: if mode == "workflow" {
            src_tpl_id.clone()
        } else {
            None
        },
        source_template_version: if mode == "workflow" {
            src_tpl_ver
        } else {
            None
        },
        layout_json,
        workflow_nodes,
        initial_graph_version_spec_json,
        initial_graph_version_actor,
        initial_graph_version_reason,
        touch_template_id: if mode == "workflow" {
            src_tpl_id.clone()
        } else {
            None
        },
        work_units,
    };

    let (task, reused) = state
        .store
        .create_launched_task_bundle(bundle)
        .await
        .map_err(app_err_from_rpc)?;
    if reused {
        let in_flight = state.supervisor.is_turn_in_flight(&task.id).await;
        let mut started = false;
        if req.auto_start && !in_flight && !matches!(task.status.as_str(), "done" | "cancelled") {
            started = state
                .supervisor
                .spawn_loop(state.clone(), &task.id, Some(task.objective.clone()))
                .await
                .map_err(app_err_from_rpc)?;
        }
        let real_gv = state.store.get_workflow_graph_version(&task.id).await;
        return Ok(json!({
            "taskId": task.id, "mode": task.mode, "status": task.status, "reused": true,
            "started": started || in_flight, "threadId": task.thread_id,
            "verifyCommands": task.verify_commands, "graphVersion": real_gv,
        }));
    }
    if !req.mcp_servers.is_empty() {
        state
            .store
            .set_task_mcp_servers(&task.id, &req.mcp_servers)
            .await
            .map_err(app_err_from_rpc)?;
    }

    let mut launch_preflight = Value::Null;
    if mode == "workflow"
        && let Some(wspec) = parsed_workflow_spec.as_ref()
    {
        let detected = match cached_detected_verify {
            Some(d) => d,
            None => match req.cwd.as_deref() {
                Some(c) => crate::verify::detect_verify_commands_async(Path::new(c)).await,
                None => Vec::new(),
            },
        };
        launch_preflight = serde_json::to_value(crate::workflow_validate::validate_workflow_spec(
            wspec,
            &crate::workflow_validate::ValidateContext {
                mode: "instance".into(),
                base_cwd: req.cwd.clone(),
                verify_commands: req.verify_commands.clone(),
                detected_commands: detected,
                has_parent_mobile: req.mobile.is_some()
                    || wspec.nodes.iter().any(|n| n.mobile.is_some()),
            },
        ))
        .unwrap_or(Value::Null);
    }

    if actor.is_local_full() {
        state.supervisor.authorize_local_task(&task.id);
        if let Some(cmd) = &req.driver_command {
            let key = if task.driver_kind.starts_with("acp") {
                format!("__task_acp:{}", task.id)
            } else {
                format!("__task_driver:{}", task.id)
            };
            state
                .supervisor
                .driver_env_extra
                .lock()
                .unwrap()
                .insert(key, cmd.clone());
        }
    }
    let mut started = false;
    if !req.attachments.is_empty() {
        state
            .store
            .record_prompt_submitted(&task.id, &req.goal, &req.attachments)
            .await;
    }
    if req.auto_start {
        if mode == "workflow" && !req.attachments.is_empty() {
            state
                .store
                .enqueue_steer_with_attachments(&task.id, "", "workflow", &req.attachments)
                .await
                .ok();
        }
        let launched = state
            .supervisor
            .spawn_loop_with_attachments(
                state.clone(),
                &task.id,
                Some(req.goal.clone()),
                req.attachments.clone(),
            )
            .await
            .map_err(app_err_from_rpc)?;
        started = launched || state.supervisor.is_turn_in_flight(&task.id).await;
    } else if !req.attachments.is_empty() {
        state
            .store
            .enqueue_steer_with_attachments(&task.id, "", "launch", &req.attachments)
            .await
            .ok();
    }
    Ok(json!({
        "taskId": task.id, "mode": mode, "status": if req.auto_start { "running" } else { task.status.as_str() },
        "reused": reused, "started": started, "threadId": task.thread_id,
        "verifyCommands": req.verify_commands,
        "graphVersion": if mode == "workflow" { 1 } else { state.store.get_workflow_graph_version(&task.id).await },
        "sourceTemplateId": src_tpl_id, "sourceTemplateVersion": src_tpl_ver,
        "preflight": launch_preflight,
    }))
}

async fn execute_worktree_remove(state: &Arc<AppState>, params: &Value) -> RpcResult<Value> {
    let task_id = params
        .get("taskId")
        .or_else(|| params.get("id"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    let raw_path = params
        .get("path")
        .or_else(|| params.get("worktreePath"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    let force = params
        .get("force")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    if let Some(tid) = task_id {
        let task = state
            .store
            .get_task(tid)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))?;
        if state.supervisor.is_turn_in_flight(tid).await {
            return Err(RpcError::conflict(
                "TASK_ACTIVE",
                "cannot remove worktree while task turn is in flight",
            ));
        }
        let opts = crate::supervisor::WorktreeCleanupOptions {
            force,
            keep_worktree: false,
        };
        let cleanup = state
            .supervisor
            .cleanup_task_worktree(state, &task, opts, true)
            .await?;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "worktree_removed", "taskId": tid }),
        );
        return Ok(json!({
            "ok": true,
            "taskId": tid,
            "cleanup": cleanup,
        }));
    }

    let path_str = raw_path.ok_or_else(|| RpcError::invalid("taskId or path required"))?;
    let wt_path = PathBuf::from(path_str);
    let worktrees_root = PathBuf::from(&state.config.home).join("worktrees");
    let canon_root = tokio::fs::canonicalize(&worktrees_root)
        .await
        .unwrap_or_else(|_| worktrees_root.clone());
    let canon_target = tokio::fs::canonicalize(&wt_path)
        .await
        .unwrap_or_else(|_| wt_path.clone());
    if !canon_target.starts_with(&canon_root) || canon_target == canon_root {
        return Err(RpcError::forbidden(
            "worktree path must be inside workstation worktrees directory",
        )
        .with_reason("worktree_path_forbidden"));
    }

    // If a task owns this worktree, guard against active turns and clear its metadata after removal.
    let tasks = state
        .store
        .list_tasks_with_archive(
            None,
            crate::store::ArchiveFilter::IncludeAll,
            200,
            None,
            None,
        )
        .await
        .unwrap_or_default();
    let owner = tasks.iter().find(|t| {
        t.worktree_path
            .as_deref()
            .is_some_and(|p| Path::new(p) == wt_path || Path::new(p) == canon_target)
            || Path::new(&t.effective_cwd) == wt_path
            || Path::new(&t.effective_cwd) == canon_target
    });
    if let Some(t) = owner
        && state.supervisor.is_turn_in_flight(&t.id).await
    {
        return Err(RpcError::conflict(
            "TASK_ACTIVE",
            "cannot remove worktree while task turn is in flight",
        ));
    }

    let repo_root = params
        .get("repoRoot")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            owner
                .and_then(|t| t.worktree_repo_root.as_deref())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        });
    let repo_root = match repo_root {
        Some(r) => r,
        None => crate::gitops::resolve_worktree_repo_root(&wt_path)
            .await
            .or_else(|| owner.map(|t| PathBuf::from(&t.cwd)))
            .unwrap_or_else(|| wt_path.clone()),
    };

    let res = crate::gitops::remove_worktree_safe(&repo_root, &wt_path, force).await?;
    if let Some(t) = owner
        && t.worktree_path.is_some()
    {
        state
            .store
            .patch_task(&t.id, json!({ "worktreePath": Value::Null }))
            .await
            .ok();
    }
    state.hub.publish_push(
        "overview",
        json!({ "reason": "worktree_removed", "path": wt_path.to_string_lossy() }),
    );
    Ok(json!({
        "ok": true,
        "path": wt_path.to_string_lossy(),
        "repoRoot": repo_root.to_string_lossy(),
        "removed": res.removed,
        "pruned": res.pruned,
        "alreadyMissing": res.already_missing,
    }))
}

async fn execute_worktree_prune(state: &Arc<AppState>, params: &Value) -> RpcResult<Value> {
    use std::collections::BTreeSet;

    let mut repos: BTreeSet<PathBuf> = BTreeSet::new();
    let mut cleared_tasks: Vec<String> = Vec::new();

    if let Some(rr) = params
        .get("repoRoot")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        repos.insert(PathBuf::from(rr));
    } else {
        let tasks = state
            .store
            .list_tasks_with_archive(
                None,
                crate::store::ArchiveFilter::IncludeAll,
                200,
                None,
                None,
            )
            .await
            .unwrap_or_default();
        for t in &tasks {
            if let Some(rr) = t.worktree_repo_root.as_deref().filter(|s| !s.is_empty()) {
                repos.insert(PathBuf::from(rr));
            } else if !t.cwd.is_empty() && crate::gitops::is_git_repo(Path::new(&t.cwd)).await {
                repos.insert(PathBuf::from(&t.cwd));
            }
            if let Some(wt) = t.worktree_path.as_deref().filter(|s| !s.is_empty())
                && !tokio::fs::try_exists(wt).await.unwrap_or(false)
            {
                state
                    .store
                    .patch_task(&t.id, json!({ "worktreePath": Value::Null }))
                    .await
                    .ok();
                cleared_tasks.push(t.id.clone());
            }
        }
        let worktrees_root = PathBuf::from(&state.config.home).join("worktrees");
        if let Ok(mut rd) = tokio::fs::read_dir(&worktrees_root).await {
            while let Ok(Some(ent)) = rd.next_entry().await {
                let p = ent.path();
                if let Some(rr) = crate::gitops::resolve_worktree_repo_root(&p).await {
                    repos.insert(rr);
                }
            }
        }
    }

    let mut pruned_repos: Vec<String> = Vec::new();
    for repo in repos {
        if crate::gitops::prune_worktrees(&repo).await.is_ok() {
            pruned_repos.push(repo.to_string_lossy().into_owned());
        }
    }

    state.hub.publish_push(
        "overview",
        json!({ "reason": "worktree_pruned", "prunedRepos": pruned_repos.len() }),
    );
    Ok(json!({
        "ok": true,
        "prunedRepos": pruned_repos,
        "clearedTasks": cleared_tasks,
    }))
}

struct ServerSystemOpsPort {
    state: Weak<AppState>,
}

impl SystemOpsPort for ServerSystemOpsPort {
    fn health(&self, include_paths: bool) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let db_stats = state.store.db_stats().await;
            let mut resp = json!({
                "ok": true,
                "engine": "rust-workstation-server",
                "version": env!("CARGO_PKG_VERSION"),
                "pid": std::process::id(),
                "protocolVersion": 1,
                "uptimeMs": now_ms() - state.started_at,
                "connectedClients": state.hub.client_count(),
                "db": db_stats,
            });
            if include_paths && let Some(obj) = resp.as_object_mut() {
                obj.insert("socketPath".into(), json!(state.config.socket_path));
                obj.insert("home".into(), json!(state.config.home));
            }
            Ok(resp)
        })
    }

    fn schemas(&self) -> Value {
        crate::types::export_json_schemas()
    }

    fn capabilities(&self, include_binary_path: bool) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let manifest = build_capability_manifest(&state, include_binary_path);
            serde_json::to_value(manifest).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn launch(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let actor = actor.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            execute_workstation_launch(&state, params, &actor).await
        })
    }

    fn overview(&self, limit: i64, params: Value, include_gates: bool) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let archive_filter = crate::store::ArchiveFilter::from_rpc_params(&params);
            Ok(
                read_model::build_overview_with_filter(
                    &state,
                    limit,
                    archive_filter,
                    include_gates,
                )
                .await,
            )
        })
    }

    fn mission(&self, task_id: &str, include_gates: bool) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            read_model::build_mission(&state, &tid, include_gates)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn resources(&self) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            Ok(read_model::build_resources(&state).await)
        })
    }

    fn new_subscription_id(&self) -> String {
        new_id("sub")
    }

    fn list_pool_slots(&self) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            Ok(json!({ "slots": state.store.list_pool_slots().await }))
        })
    }

    fn import_pool_slots(
        &self,
        raw_paths: Vec<String>,
        labels: Vec<String>,
        reset_cmd: Option<String>,
        actor: &ActorContext,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let paths = resolve_pool_import_paths(&state, &auth, &raw_paths)
                .await
                .map_err(app_err_from_rpc)?;
            if let Some(cmd) = reset_cmd.as_deref() {
                workstation_application::policy::validate_pool_reset_command(cmd, &paths[0])
                    .map_err(|reason| {
                        AppError::forbidden_with_reason(reason, "command_policy_denied")
                    })?;
            }
            let slots = state
                .store
                .import_pool_slots(paths, labels, reset_cmd)
                .await
                .map_err(app_err_from_rpc)?;
            state
                .hub
                .publish_push("overview", json!({ "reason": "pool_changed" }));
            Ok(json!({ "slots": slots }))
        })
    }

    fn release_pool_slot(
        &self,
        slot_id: &str,
        task_id: &str,
        quarantine: bool,
    ) -> BoxFuture<'_, ()> {
        let weak = self.state.clone();
        let sid = slot_id.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .release_pool_slot(&sid, &tid, quarantine)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn worktree_remove(&self, params: Value) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            execute_worktree_remove(&state, &params)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn worktree_prune(&self, params: Value) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            execute_worktree_prune(&state, &params)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn list_devices(&self) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let devices = read_model::build_resources(&state)
                .await
                .get("devices")
                .cloned()
                .unwrap_or_else(|| json!([]));
            Ok(json!({ "devices": devices }))
        })
    }

    fn acquire_device(&self, device_id: &str, task_id: &str, ttl_ms: i64) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let did = device_id.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let lease = state
                .store
                .acquire_device(&did, &tid, ttl_ms)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(lease).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn release_device(&self, device_id: &str, task_id: &str) -> BoxFuture<'_, ()> {
        let weak = self.state.clone();
        let did = device_id.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .release_device(&did, &tid)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn get_verify_task(&self, task_id: &str) -> BoxFuture<'_, Option<VerifyTaskInfo>> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let t = state.store.get_task(&tid).await.map_err(app_err_from_rpc)?;
            Ok(t.map(|t| VerifyTaskInfo {
                id: t.id,
                effective_cwd: t.effective_cwd,
                autonomy_profile: t.autonomy_profile,
                verify_commands: t.verify_commands,
                protected_paths: t.protected_paths,
            }))
        })
    }

    fn check_remote_verify_commands(
        &self,
        commands: &[String],
        cwd: &str,
        autonomy_profile: &str,
    ) -> Result<(), AppError> {
        check_remote_verify_commands_app(commands, cwd, autonomy_profile)
    }

    fn effective_verify_policy_profile(&self, task_id: &str, default_profile: &str) -> String {
        if let Some(state) = self.state.upgrade() {
            state
                .supervisor
                .effective_verify_policy_profile(task_id, default_profile)
                .to_string()
        } else {
            default_profile.to_string()
        }
    }

    fn execute_verify(&self, task: &VerifyTaskInfo, policy_profile: &str) -> BoxFuture<'_, Value> {
        let task = task.clone();
        let profile = policy_profile.to_string();
        Box::pin(async move {
            let snap = crate::verify::snapshot_protected_async(
                Path::new(&task.effective_cwd),
                &task.protected_paths,
            )
            .await;
            let res = crate::verify::execute_verification_with_policy(
                &task.verify_commands,
                Path::new(&task.effective_cwd),
                &snap,
                crate::verify::VERIFY_TIMEOUT_MS,
                None,
                &profile,
            )
            .await;
            Ok(json!({
                "status": res.status,
                "summary": res.summary,
                "treeHash": res.tree_hash,
                "signatureHash": res.signature_hash,
                "protectedViolations": res.protected_violations,
            }))
        })
    }

    fn analyze_command(
        &self,
        command: &str,
        cwd: &str,
        autonomy_profile: &str,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let cmd = command.to_string();
        let cwd = cwd.to_string();
        let prof = autonomy_profile.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let rules = state
                .store
                .list_active_policy_rules_for_workspace(&cwd)
                .await;
            let (dec, _, matched_rule) = workstation_application::policy::evaluate_shell_with_rules(
                &cmd, &cwd, &prof, &rules,
            );
            Ok(json!({
                "allowedWithoutGate": dec.allowed_without_gate,
                "riskClass": dec.risk_class,
                "reason": dec.reason,
                "actionDigest": dec.action_digest,
                "matchedRule": matched_rule,
            }))
        })
    }

    fn list_policy_rules(
        &self,
        scope: Option<String>,
        workspace_root: Option<String>,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let rules = state
                .store
                .list_policy_rules(scope, workspace_root)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({ "rules": rules }))
        })
    }

    fn add_policy_rule(&self, params: Value, created_by: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let created_by = created_by.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let workspace_root = params
                .get("workspaceRoot")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let scope = params.get("scope").and_then(Value::as_str).unwrap_or(
                if workspace_root.is_some() {
                    "workspace"
                } else {
                    "global"
                },
            );
            let max_risk_class = params
                .get("maxRiskClass")
                .and_then(Value::as_str)
                .unwrap_or("medium");
            let (program, prefix_tokens) = if let Some(cmd_prefix) = params
                .get("commandPrefix")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                workstation_application::policy::parse_command_prefix_rule_detailed(cmd_prefix)
                    .map_err(|e| AppError::invalid_with_reason(e.message, e.reason_code))?
            } else {
                let prog = params
                    .get("program")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        AppError::invalid_with_reason(
                            "commandPrefix or program is required",
                            "policy_prefix_empty",
                        )
                    })?;
                let tokens: Vec<String> = params
                    .get("prefixTokens")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                workstation_application::policy::validate_policy_rule_spec_detailed(prog, &tokens)
                    .map_err(|e| AppError::invalid_with_reason(e.message, e.reason_code))?
            };
            let rule = state
                .store
                .add_policy_rule(
                    scope,
                    workspace_root,
                    &program,
                    prefix_tokens,
                    max_risk_class,
                    &created_by,
                )
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({ "rule": rule }))
        })
    }

    fn delete_policy_rule(&self, id: &str) -> BoxFuture<'_, ()> {
        let weak = self.state.clone();
        let id = id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .delete_policy_rule(&id)
                .await
                .map(|_| ())
                .map_err(app_err_from_rpc)
        })
    }

    fn list_drivers(&self, include_binary_path: bool) -> Value {
        if let Some(state) = self.state.upgrade() {
            list_drivers_payload(&state, include_binary_path)
        } else {
            json!({ "drivers": [] })
        }
    }

    fn doctor(&self, include_paths: bool) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let omp = drivers::resolve_omp_bin(state.config.omp_bin.as_deref());
            let git_ok = if tokio::fs::try_exists("/usr/bin/git").await.unwrap_or(false) {
                true
            } else {
                let mut cmd = tokio::process::Command::new("git");
                cmd.arg("--version")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .kill_on_drop(true);
                tokio::time::timeout(std::time::Duration::from_secs(5), cmd.status())
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .map(|s| s.success())
                    .unwrap_or(false)
            };
            Ok(doctor_payload(
                omp.ok(),
                git_ok,
                &state.config.socket_path,
                include_paths,
            ))
        })
    }

    fn create_token(
        &self,
        principal_id: &str,
        scopes: Vec<String>,
        ttl_ms: Option<i64>,
        jwk: Option<Value>,
        kind: &str,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let pid = principal_id.to_string();
        let kind = kind.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .auth
                .create_token(&pid, scopes, ttl_ms, jwk, &kind)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn step_up(&self, params: Value, actor: &ActorContext, peer: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let actor = actor.clone();
        let peer = peer.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            if peer == "uds" {
                return state
                    .auth
                    .create_token(
                        "stepup",
                        vec!["gate:resolve".into(), "gate:resolve:elevated".into()],
                        Some(5 * 60_000),
                        params.get("jwk").cloned(),
                        "step_up",
                    )
                    .await
                    .map_err(app_err_from_rpc);
            }
            let ip_key = peer.strip_prefix("ws:").unwrap_or(&peer);
            let principal_key = format!("stepup:{}", actor.actor_id);
            if state.auth.is_ip_locked(ip_key) || state.auth.is_ip_locked(&principal_key) {
                return Err(AppError::rate_limited(
                    "too many failed step-up attempts",
                    "locked",
                ));
            }
            let code = params.get("totpCode").and_then(Value::as_str).unwrap_or("");
            let secret = state.config.totp_secret_hex.as_deref().ok_or_else(|| {
                AppError::wire(
                    "STEP_UP_UNAVAILABLE",
                    "TOTP step-up secret not configured on server",
                    400,
                )
            })?;
            if !state.auth.verify_totp(secret, code).await {
                state.auth.record_auth_failure(ip_key);
                state.auth.record_auth_failure(&principal_key);
                return Err(AppError::forbidden("invalid or replayed TOTP code"));
            }
            state.auth.record_auth_success(ip_key);
            state.auth.record_auth_success(&principal_key);
            state
                .auth
                .create_token(
                    &format!("stepup:{}", actor.actor_id),
                    vec!["gate:resolve".into(), "gate:resolve:elevated".into()],
                    Some(5 * 60_000),
                    params.get("jwk").cloned(),
                    "step_up",
                )
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn setting_get(&self, key: &str) -> BoxFuture<'_, Option<String>> {
        let weak = self.state.clone();
        let key = key.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            Ok(state.store.meta_get(&key).await)
        })
    }

    fn setting_set(&self, key: &str, value: &str) -> BoxFuture<'_, ()> {
        let weak = self.state.clone();
        let key = key.to_string();
        let value = value.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .meta_set(&key, &value)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn mcp_list(&self, params: Value) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let ws_filter = params
                .get("workspaceRoot")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let enabled_only = params
                .get("enabledOnly")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let raw = state.store.list_mcp_servers_raw().await;
            let servers: Vec<crate::mcp::McpServerView> = raw
                .iter()
                .filter(|r| !enabled_only || r.enabled)
                .filter(|r| ws_filter.map(|ws| r.matches_workspace(ws)).unwrap_or(true))
                .map(|r| r.redacted_view())
                .collect();
            Ok(json!({ "servers": servers }))
        })
    }

    fn mcp_upsert(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let actor = actor.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let raw_input = params.get("server").unwrap_or(&params);
            let input: crate::mcp::McpServerUpsertInput = serde_json::from_value(raw_input.clone())
                .map_err(|e| AppError::invalid(format!("invalid mcp.upsert params: {}", e)))?;

            workstation_application::security_policy::reject_remote_mcp_stdio(
                &actor,
                &input.transport,
                input.command.as_deref(),
            )?;

            let mut servers = state.store.list_mcp_servers_raw().await;
            let existing_idx = input
                .id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|id| servers.iter().position(|s| s.id == id))
                .or_else(|| {
                    let trimmed_name = input.name.trim();
                    servers
                        .iter()
                        .position(|s| s.name.eq_ignore_ascii_case(trimmed_name))
                });

            if let Some(idx) = existing_idx {
                let existing = &servers[idx];
                workstation_application::security_policy::reject_remote_mcp_stdio(
                    &actor,
                    &existing.transport,
                    existing.command.as_deref(),
                )?;
            }

            if !actor.has_scope("local:control") {
                return Err(AppError::forbidden_with_reason(
                    "missing required scope 'local:control'",
                    "scope_missing",
                ));
            }

            let existing_ref = existing_idx.map(|i| &servers[i]);
            let record = crate::mcp::validate_and_build_record(input, existing_ref)
                .map_err(app_err_from_rpc)?;

            if servers
                .iter()
                .enumerate()
                .any(|(i, s)| Some(i) != existing_idx && s.name.eq_ignore_ascii_case(&record.name))
            {
                return Err(app_err_from_rpc(RpcError::conflict(
                    "MCP_NAME_CONFLICT",
                    format!("MCP server named '{}' already exists", record.name),
                )));
            }

            let view = record.redacted_view();
            if let Some(idx) = existing_idx {
                servers[idx] = record;
            } else {
                servers.push(record);
            }
            state
                .store
                .save_mcp_servers_raw(&servers)
                .await
                .map_err(app_err_from_rpc)?;
            state
                .hub
                .publish_push("overview", json!({ "reason": "mcp_servers_changed" }));

            let views: Vec<crate::mcp::McpServerView> =
                servers.iter().map(|s| s.redacted_view()).collect();
            Ok(json!({ "server": view, "servers": views }))
        })
    }

    fn mcp_delete(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let actor = actor.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let target = params
                .get("id")
                .or_else(|| params.get("serverId"))
                .or_else(|| params.get("name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::invalid("id or name is required"))?;

            let mut servers = state.store.list_mcp_servers_raw().await;
            let idx = servers
                .iter()
                .position(|s| s.id == target || s.name.eq_ignore_ascii_case(target))
                .ok_or_else(|| AppError::not_found(format!("MCP server '{}' not found", target)))?;

            workstation_application::security_policy::reject_remote_mcp_stdio(
                &actor,
                &servers[idx].transport,
                servers[idx].command.as_deref(),
            )?;

            if !actor.has_scope("local:control") {
                return Err(AppError::forbidden_with_reason(
                    "missing required scope 'local:control'",
                    "scope_missing",
                ));
            }

            let removed = servers.remove(idx);
            state
                .store
                .save_mcp_servers_raw(&servers)
                .await
                .map_err(app_err_from_rpc)?;
            state
                .hub
                .publish_push("overview", json!({ "reason": "mcp_servers_changed" }));

            Ok(json!({ "ok": true, "deleted": true, "id": removed.id, "name": removed.name }))
        })
    }
}

fn is_truthy_setting(val: Option<String>) -> bool {
    val.map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

async fn resolve_git_trust_options(state: &AppState) -> crate::gitops::GitTrustOptions {
    let allow_hooks = state.config.git_allow_hooks
        || is_truthy_setting(state.store.meta_get("git.allowHooks").await);
    let allow_custom_ssh_command = state.config.git_allow_custom_ssh_command
        || is_truthy_setting(state.store.meta_get("git.allowCustomSshCommand").await);
    crate::gitops::GitTrustOptions {
        allow_hooks,
        allow_custom_ssh_command,
    }
}

async fn resolve_gitops_target(
    state: &AppState,
    auth: &ConnAuth,
    params: &Value,
) -> Result<(PathBuf, Option<String>), AppError> {
    let tid = params
        .get("taskId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref task_id) = tid {
        let task = state
            .store
            .get_task(task_id)
            .await
            .map_err(app_err_from_rpc)?
            .ok_or_else(|| AppError::not_found("task not found"))?;
        let eff = task.effective_cwd.trim();
        let wt_root = state.config.home.join("worktrees");
        if let (Ok(canon_eff), Ok(canon_wt)) =
            (std::fs::canonicalize(eff), std::fs::canonicalize(&wt_root))
            && canon_eff.starts_with(&canon_wt)
            && !crate::drivers::has_sensitive_dir_component(&canon_eff)
        {
            return Ok((canon_eff, tid));
        }
        let canon = crate::workspace::resolve_allowed_workspace_root(state, auth, eff)
            .await
            .map_err(app_err_from_rpc)?;
        return Ok((canon, tid));
    }
    let cwd = params
        .get("cwd")
        .or_else(|| params.get("repoPath"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::invalid("taskId or cwd required"))?;
    let canon = crate::workspace::resolve_allowed_workspace_root(state, auth, cwd)
        .await
        .map_err(app_err_from_rpc)?;
    Ok((canon, None))
}

fn parse_pr_number(params: &Value) -> Result<i64, AppError> {
    params
        .get("number")
        .or_else(|| params.get("prNumber"))
        .or_else(|| params.get("iid"))
        .and_then(Value::as_i64)
        .filter(|n| *n > 0)
        .ok_or_else(|| AppError::invalid("positive PR number required"))
}

struct ServerGitOpsPort {
    state: Weak<AppState>,
}

impl GitOpsPort for ServerGitOpsPort {
    fn repo_diff(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let mode =
                crate::gitops::RepoDiffMode::parse(params.get("mode").and_then(Value::as_str))
                    .map_err(app_err_from_rpc)?;
            let cwd_str = params
                .get("cwd")
                .or_else(|| params.get("repoPath"))
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            let cwd = if let Some(c) = cwd_str {
                c
            } else if let Some(tid) = params.get("taskId").and_then(Value::as_str) {
                state
                    .store
                    .get_task(tid)
                    .await
                    .map_err(app_err_from_rpc)?
                    .ok_or_else(|| AppError::not_found("task not found"))?
                    .effective_cwd
            } else {
                ".".into()
            };
            let canon_cwd = crate::workspace::resolve_allowed_workspace_root(&state, &auth, &cwd)
                .await
                .map_err(app_err_from_rpc)?;
            let selected_path = match params
                .get("selectedPath")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => {
                    let norm = crate::gitops::validate_repo_rel_path(&canon_cwd, raw)
                        .map_err(app_err_from_rpc)?;
                    if crate::drivers::has_sensitive_dir_component(std::path::Path::new(&norm)) {
                        return Err(app_err_from_rpc(
                            RpcError::forbidden("sensitive path rejected")
                                .with_reason("sensitive_path"),
                        ));
                    }
                    Some(norm)
                }
                None => None,
            };
            let (files, patch, summary) =
                crate::gitops::repo_diff_with_options(&canon_cwd, mode, selected_path.as_deref())
                    .await
                    .map_err(app_err_from_rpc)?;
            Ok(json!({ "files": files, "patch": patch, "summary": summary }))
        })
    }

    fn repo_diff_file(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("path required"))?;
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            let entry = crate::gitops::repo_diff_file(&canon_cwd, path)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(entry).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn repo_branch_info(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, tid) = resolve_gitops_target(&state, &auth, &params).await?;
            let info = crate::gitops::repo_branch_info(&canon_cwd, tid.as_deref())
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(info).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn repo_commit(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            let req: RepoCommitRequest = serde_json::from_value(params)
                .map_err(|e| AppError::invalid(format!("invalid repo.commit params: {}", e)))?;
            let trust = resolve_git_trust_options(&state).await;
            let resp = crate::gitops::repo_commit_with_options(&canon_cwd, &req, trust)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn repo_push(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            let req: RepoPushRequest = serde_json::from_value(params)
                .map_err(|e| AppError::invalid(format!("invalid repo.push params: {}", e)))?;
            let trust = resolve_git_trust_options(&state).await;
            let resp = crate::gitops::repo_push_with_options(&canon_cwd, &req, trust)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn repo_apply_to_base(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let req: RepoApplyToBaseRequest = serde_json::from_value(params).map_err(|e| {
                AppError::invalid(format!("invalid repo.applyToBase params: {}", e))
            })?;
            let task_id = req.task_id.trim();
            if task_id.is_empty() {
                return Err(AppError::invalid("taskId required"));
            }
            let task = state
                .store
                .get_task(task_id)
                .await
                .map_err(app_err_from_rpc)?
                .ok_or_else(|| AppError::not_found("task not found"))?;
            if task.workspace_mode != "worktree" {
                return Err(AppError::invalid_with_reason(
                    format!(
                        "task '{}' is running in '{}' mode, not 'worktree' mode",
                        task.id, task.workspace_mode
                    ),
                    "not_worktree_task",
                ));
            }

            let canon_base =
                crate::workspace::resolve_allowed_workspace_root(&state, &auth, &task.cwd)
                    .await
                    .map_err(app_err_from_rpc)?;
            let eff = task.effective_cwd.trim();
            let wt_root = state.config.home.join("worktrees");
            let canon_wt = if let (Ok(canon_eff), Ok(canon_wt_root)) =
                (std::fs::canonicalize(eff), std::fs::canonicalize(&wt_root))
                && canon_eff.starts_with(&canon_wt_root)
                && !crate::drivers::has_sensitive_dir_component(&canon_eff)
            {
                canon_eff
            } else {
                crate::workspace::resolve_allowed_workspace_root(&state, &auth, eff)
                    .await
                    .map_err(app_err_from_rpc)?
            };

            let trust = resolve_git_trust_options(&state).await;
            let resp = crate::gitops::repo_apply_to_base_with_options(
                &canon_wt,
                &canon_base,
                &task.id,
                trust,
            )
            .await
            .map_err(app_err_from_rpc)?;
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn github_create_draft_pr(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, tid) = resolve_gitops_target(&state, &auth, &params).await?;
            let req: GithubCreateDraftPrRequest = serde_json::from_value(params).map_err(|e| {
                AppError::invalid(format!("invalid github.createDraftPr params: {}", e))
            })?;
            let resp = crate::gitops::github_create_draft_pr(&canon_cwd, &req)
                .await
                .map_err(app_err_from_rpc)?;
            if let Some(ref task_id) = tid {
                let (code, head_out, _) =
                    crate::gitops::run_git(&canon_cwd, &["rev-parse", "HEAD"], 5_000).await;
                let head_sha = (code == 0)
                    .then(|| head_out.trim().to_string())
                    .filter(|s| !s.is_empty());
                let _ = state
                    .store
                    .set_task_pr_link(
                        task_id,
                        "github",
                        &resp.url,
                        resp.number,
                        head_sha.as_deref(),
                        Some("pending"),
                    )
                    .await;
            }
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn github_list_prs(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            let pr_state = params.get("state").and_then(Value::as_str);
            let limit = params.get("limit").and_then(Value::as_i64);
            let resp = crate::gitops::github_list_prs(&canon_cwd, pr_state, limit)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn github_get_pr(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, tid) = resolve_gitops_target(&state, &auth, &params).await?;
            let number = parse_pr_number(&params)?;
            let resp = crate::gitops::github_get_pr(&canon_cwd, number)
                .await
                .map_err(app_err_from_rpc)?;
            if let Some(ref task_id) = tid
                && let Ok(Some(task)) = state.store.get_task(task_id).await
                && task.pr_provider.as_deref() == Some("github")
                && task.pr_number == Some(number)
                && !resp.ci_status.is_empty()
                && resp.ci_status != "none"
            {
                let _ = state
                    .store
                    .set_task_ci_status(
                        task_id,
                        &resp.ci_status,
                        (!resp.head_sha.is_empty()).then_some(resp.head_sha.as_str()),
                    )
                    .await;
            }
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn github_get_pr_diff(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            let number = parse_pr_number(&params)?;
            let (files, patch, summary) = crate::gitops::github_get_pr_diff(&canon_cwd, number)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({
                "files": files,
                "count": files.len(),
                "patch": patch,
                "summary": summary,
            }))
        })
    }

    fn github_get_pr_checks(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, tid) = resolve_gitops_target(&state, &auth, &params).await?;
            let number = parse_pr_number(&params)?;
            let resp = crate::gitops::github_get_pr_checks(&canon_cwd, number)
                .await
                .map_err(app_err_from_rpc)?;
            if let Some(ref task_id) = tid
                && let Ok(Some(task)) = state.store.get_task(task_id).await
                && task.pr_provider.as_deref() == Some("github")
                && task.pr_number == Some(number)
            {
                let _ = state
                    .store
                    .set_task_ci_status(task_id, &resp.summary.ci_status, None)
                    .await;
            }
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn github_get_pr_comments(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            let number = parse_pr_number(&params)?;
            let resp = crate::gitops::github_get_pr_comments(&canon_cwd, number)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn repo_stage(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("path required"))?
                .to_string();
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            crate::gitops::repo_stage(&canon_cwd, &path)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn repo_unstage(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("path required"))?
                .to_string();
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            crate::gitops::repo_unstage(&canon_cwd, &path)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn repo_discard(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("path required"))?
                .to_string();
            let (canon_cwd, tid) = resolve_gitops_target(&state, &auth, &params).await?;
            let protected_paths = if let Some(ref task_id) = tid {
                state
                    .store
                    .get_task(task_id)
                    .await
                    .map_err(app_err_from_rpc)?
                    .map(|t| t.protected_paths)
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            crate::gitops::repo_discard(&canon_cwd, &path, &protected_paths)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn repo_stage_hunk(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("path required"))?
                .to_string();
            let patch = params
                .get("patch")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("patch required"))?
                .to_string();
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            crate::gitops::repo_stage_hunk(&canon_cwd, &path, &patch)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn repo_unstage_hunk(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("path required"))?
                .to_string();
            let patch = params
                .get("patch")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("patch required"))?
                .to_string();
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            crate::gitops::repo_unstage_hunk(&canon_cwd, &path, &patch)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn repo_discard_hunk(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("path required"))?
                .to_string();
            let patch = params
                .get("patch")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("patch required"))?
                .to_string();
            let (canon_cwd, tid) = resolve_gitops_target(&state, &auth, &params).await?;
            let protected_paths = if let Some(ref task_id) = tid {
                state
                    .store
                    .get_task(task_id)
                    .await
                    .map_err(app_err_from_rpc)?
                    .map(|t| t.protected_paths)
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            crate::gitops::repo_discard_hunk(&canon_cwd, &path, &patch, &protected_paths)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn repo_tree(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let cwd = params
                .get("cwd")
                .or_else(|| params.get("repoPath"))
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("cwd required"))?;
            let sub = params.get("subdir").and_then(Value::as_str).unwrap_or("");
            let lim = params.get("limit").and_then(Value::as_i64).unwrap_or(300);
            let canon_cwd = crate::workspace::resolve_allowed_workspace_root(&state, &auth, cwd)
                .await
                .map_err(app_err_from_rpc)?;
            crate::gitops::repo_tree(&canon_cwd, sub, lim, &state.config.home)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn repo_file(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let cwd = params
                .get("cwd")
                .or_else(|| params.get("repoPath"))
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("cwd required"))?;
            let rel = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("path required"))?;
            let canon_cwd = crate::workspace::resolve_allowed_workspace_root(&state, &auth, cwd)
                .await
                .map_err(app_err_from_rpc)?;
            crate::gitops::repo_read_file(&canon_cwd, rel, &state.config.home)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn gitlab_list_mrs(
        &self,
        project_id: &str,
        state_filter: Option<String>,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let pid = project_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .gitlab
                .list_mrs(&pid, state_filter.as_deref())
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn gitlab_get_mr_diff(&self, project_id: &str, iid: i64) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let pid = project_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (files, patch, summary) = state
                .gitlab
                .get_mr_diff(&pid, iid)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({
                "files": files,
                "count": files.len(),
                "patch": patch,
                "summary": summary,
            }))
        })
    }

    fn gitlab_create_draft_mr(
        &self,
        project_id: &str,
        source_branch: &str,
        target_branch: &str,
        title: &str,
        description: &str,
        task_id: Option<String>,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let pid = project_id.to_string();
        let sb = source_branch.to_string();
        let tb = target_branch.to_string();
        let title = title.to_string();
        let desc = description.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let created = state
                .gitlab
                .create_draft_mr(&pid, &sb, &tb, &title, &desc)
                .await
                .map_err(app_err_from_rpc)?;
            if let Some(tid) = task_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let url = created.get("webUrl").and_then(Value::as_str).unwrap_or("");
                let number = created.get("iid").and_then(Value::as_i64);
                let head_sha = created.get("sha").and_then(Value::as_str);
                let _ = state
                    .store
                    .set_task_pr_link(tid, "gitlab", url, number, head_sha, None)
                    .await;
            }
            Ok(created)
        })
    }

    fn gitlab_get_config(&self) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            Ok(state.gitlab.public_config().await)
        })
    }

    fn gitlab_set_config(
        &self,
        base_url: Option<String>,
        token: Option<String>,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            if let Some(u) = base_url.as_deref().filter(|s| !s.trim().is_empty()) {
                state
                    .gitlab
                    .set_base_url(u)
                    .await
                    .map_err(app_err_from_rpc)?;
            }
            if let Some(t) = token.as_deref() {
                state.gitlab.save_token(t).await.map_err(app_err_from_rpc)?;
            }
            Ok(state.gitlab.public_config().await)
        })
    }

    fn gitlab_test_connection(&self) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .gitlab
                .test_connection()
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn gitlab_list_projects(&self, search: Option<String>) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .gitlab
                .list_projects(search.as_deref())
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn gitlab_get_mr(&self, project_id: &str, iid: i64) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let pid = project_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .gitlab
                .get_mr(&pid, iid)
                .await
                .map_err(app_err_from_rpc)
        })
    }
}

pub struct StoreMobileAdapter {
    pub store: Store,
}

impl MobileDeviceLeaseStore for StoreMobileAdapter {
    fn list_devices(&self) -> PortFuture<'_, Vec<DeviceLease>> {
        let store = self.store.clone();
        Box::pin(async move { store.list_devices().await })
    }

    fn acquire_device<'a>(
        &'a self,
        device_id: &'a str,
        task_id: &'a str,
        ttl_ms: i64,
    ) -> BoxFuture<'a, DeviceLease> {
        let store = self.store.clone();
        let did = device_id.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            store
                .acquire_device(&did, &tid, ttl_ms)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn release_device<'a>(&'a self, device_id: &'a str, task_id: &'a str) -> BoxFuture<'a, ()> {
        let store = self.store.clone();
        let did = device_id.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            store
                .release_device(&did, &tid)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn upsert_devices(&self, devices: Vec<DeviceLease>) -> BoxFuture<'_, Vec<DeviceLease>> {
        let store = self.store.clone();
        Box::pin(async move {
            store
                .upsert_devices(devices)
                .await
                .map_err(app_err_from_rpc)
        })
    }
}

impl MobileRunPersistence for StoreMobileAdapter {
    fn artifacts_dir(&self) -> PathBuf {
        self.store.artifacts_dir()
    }

    fn insert_mobile_run<'a>(
        &'a self,
        run: &'a MobileRunResult,
        evidence: &'a Value,
    ) -> BoxFuture<'a, ()> {
        let store = self.store.clone();
        let id = run.id.clone();
        let task_id = run.task_id.clone();
        let platform = run.platform.clone();
        let device_id = run.device_id.clone();
        let status = run.status.clone();
        let summary = run.summary.clone();
        let evidence = evidence.clone();
        Box::pin(async move {
            store
                .insert_mobile_run(
                    &id, &task_id, &platform, &device_id, &status, &summary, &evidence,
                )
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn append_mobile_event<'a>(
        &'a self,
        task_id: Option<String>,
        run_id: Option<String>,
        kind: &'a str,
        payload: Value,
    ) -> BoxFuture<'a, ()> {
        let store = self.store.clone();
        let kind = kind.to_string();
        Box::pin(async move {
            store
                .append_event(task_id, run_id, &kind, payload)
                .await
                .map(|_| ())
                .map_err(app_err_from_rpc)
        })
    }
}

pub struct VerifyMobileShellRunner;

impl MobileShellRunner for VerifyMobileShellRunner {
    fn run_shell_with_policy<'a>(
        &'a self,
        command: &'a str,
        cwd: &'a Path,
        timeout_ms: u64,
        autonomy_profile: &'a str,
    ) -> PortFuture<'a, CommandOutcome> {
        Box::pin(crate::verify::run_shell_capture_with_policy(
            command,
            cwd,
            timeout_ms,
            None,
            autonomy_profile,
        ))
    }
}

pub fn mobile_tool_bins(cfg: &ServerConfig) -> MobileToolBins {
    MobileToolBins {
        baguette: cfg.baguette_bin.clone(),
        xcrun: cfg.xcrun_bin.clone(),
        adb: cfg.adb_bin.clone(),
        emulator: None,
    }
}

pub fn mobile_resolve_xcrun_bin(tools: &MobileToolBins) -> String {
    tools.xcrun_bin()
}

pub fn mobile_resolve_adb_bin(tools: &MobileToolBins) -> String {
    tools.adb_bin()
}

pub async fn mobile_run_tool(
    program: &str,
    args: &[String],
    timeout_ms: u64,
) -> (i64, String, String, bool) {
    infra_mobile::run_tool(program, args, timeout_ms).await
}

pub async fn mobile_list_devices(
    store: &Store,
    platform: Option<&str>,
    tools: &MobileToolBins,
    include_host_details: bool,
) -> Value {
    let adapter = StoreMobileAdapter {
        store: store.clone(),
    };
    infra_mobile::list_mobile_devices(&adapter, platform, tools, include_host_details).await
}

pub async fn mobile_boot_device(device_key: &str, tools: &MobileToolBins) -> RpcResult<bool> {
    infra_mobile::boot_mobile_device(device_key, tools)
        .await
        .map_err(Into::into)
}

pub async fn mobile_shutdown_device(device_key: &str, tools: &MobileToolBins) -> RpcResult<bool> {
    infra_mobile::shutdown_mobile_device(device_key, tools)
        .await
        .map_err(Into::into)
}

pub async fn mobile_run_verify(
    store: &Store,
    task_id: &str,
    cwd: &Path,
    spec: &MobileVerifySpec,
    tools: &MobileToolBins,
) -> MobileRunResult {
    let adapter = StoreMobileAdapter {
        store: store.clone(),
    };
    infra_mobile::run_mobile_verify(
        &adapter,
        Arc::new(VerifyMobileShellRunner),
        task_id,
        cwd,
        spec,
        tools,
    )
    .await
}

pub async fn mobile_run_verify_with_policy(
    store: &Store,
    task_id: &str,
    cwd: &Path,
    spec: &MobileVerifySpec,
    tools: &MobileToolBins,
    autonomy_profile: &str,
) -> MobileRunResult {
    let adapter = StoreMobileAdapter {
        store: store.clone(),
    };
    infra_mobile::run_mobile_verify_with_policy(
        &adapter,
        Arc::new(VerifyMobileShellRunner),
        task_id,
        cwd,
        spec,
        tools,
        autonomy_profile,
    )
    .await
}

pub fn mobile_to_value(r: &MobileRunResult) -> Value {
    infra_mobile::to_value(r)
}
