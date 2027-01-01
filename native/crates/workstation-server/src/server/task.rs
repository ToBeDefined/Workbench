use super::actor_from_auth;
use super::need_scope;
use super::registry::{RpcCapabilityModule, RpcContext, RpcFuture};
use crate::hub::has_scope;
use crate::types::*;
use serde_json::Value;

pub(super) struct TaskCapability;

pub(super) static TASK_CAPABILITY: TaskCapability = TaskCapability;

const METHODS: &[&str] = &[
    "task.list",
    "thread.list",
    "task.get",
    "turn.interrupt",
    "task.cancel",
    "task.pause",
    "task.resume",
    "task.retry",
    "task.checkpoints",
    "task.rewind",
    "task.archive",
    "task.delete",
    "prompt.submit",
    "gate.list",
    "gate.resolve",
    "context.preview",
    "context.events",
    "events.history",
    "thread.switchDriver",
];

impl RpcCapabilityModule for TaskCapability {
    fn id(&self) -> &'static str {
        "task"
    }

    fn display_name(&self) -> &'static str {
        "Task & Gate Runtime"
    }

    fn description(&self) -> &'static str {
        "Task lifecycle, prompts, approval gates, checkpoints, and driver handoff"
    }

    fn required_scopes(&self) -> &'static [&'static str] {
        &["task:read", "task:submit", "gate:read", "gate:resolve"]
    }

    fn methods(&self) -> &'static [&'static str] {
        METHODS
    }

    fn dispatch<'a>(
        &'a self,
        ctx: &'a RpcContext<'a>,
        method: &'a str,
        params: Value,
    ) -> RpcFuture<'a> {
        Box::pin(async move {
            let state = ctx.state;
            let auth = ctx.auth;
            let actor = actor_from_auth(auth);
            match method {
                "task.list" => {
                    need_scope(auth, "task:read")?;
                    state
                        .app_runtime
                        .task_gate
                        .task_list(params, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "thread.list" => {
                    need_scope(auth, "task:read")?;
                    let tid = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(20);
                    state
                        .app_runtime
                        .task_gate
                        .thread_list(tid, limit)
                        .await
                        .map_err(RpcError::from)
                }

                "task.get" => {
                    need_scope(auth, "task:read")?;
                    let tid = req_task_id(&params)?;
                    state
                        .app_runtime
                        .task_gate
                        .task_get(tid, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "turn.interrupt" => {
                    need_scope(auth, "task:submit")?;
                    let tid = req_task_id(&params)?;
                    state
                        .app_runtime
                        .task_gate
                        .turn_interrupt(tid)
                        .await
                        .map_err(RpcError::from)
                }

                "task.cancel" => {
                    need_scope(auth, "task:submit")?;
                    let tid = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    state
                        .app_runtime
                        .task_gate
                        .task_cancel(tid)
                        .await
                        .map_err(RpcError::from)
                }

                "task.pause" => {
                    need_scope(auth, "task:submit")?;
                    let tid = req_task_id(&params)?;
                    state
                        .app_runtime
                        .task_gate
                        .task_pause(tid)
                        .await
                        .map_err(RpcError::from)
                }

                "task.resume" => {
                    need_scope(auth, "task:submit")?;
                    let tid = req_task_id(&params)?;
                    state
                        .app_runtime
                        .task_gate
                        .task_resume(tid)
                        .await
                        .map_err(RpcError::from)
                }

                "task.retry" => {
                    need_scope(auth, "task:submit")?;
                    let tid = req_task_id(&params)?;
                    state
                        .app_runtime
                        .task_gate
                        .task_retry(tid)
                        .await
                        .map_err(RpcError::from)
                }

                "task.checkpoints" => {
                    need_scope(auth, "task:read")?;
                    let tid = req_task_id(&params)?;
                    let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(50);
                    state
                        .app_runtime
                        .task_gate
                        .task_checkpoints(tid, limit)
                        .await
                        .map_err(RpcError::from)
                }

                "task.rewind" => {
                    need_scope(auth, "task:submit")?;
                    let tid = req_task_id(&params)?;
                    let cid = params
                        .get("checkpointId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("checkpointId required"))?;
                    state
                        .app_runtime
                        .task_gate
                        .task_rewind(tid, cid)
                        .await
                        .map_err(RpcError::from)
                }

                "task.archive" => {
                    need_scope(auth, "task:submit")?;
                    let tid = req_task_id(&params)?;
                    let archived = params
                        .get("archived")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    state
                        .app_runtime
                        .task_gate
                        .task_archive(tid, archived)
                        .await
                        .map_err(RpcError::from)
                }

                "task.delete" => {
                    need_scope(auth, "task:submit")?;
                    let tid = req_task_id(&params)?;
                    state
                        .app_runtime
                        .task_gate
                        .task_delete(tid)
                        .await
                        .map_err(RpcError::from)
                }

                "prompt.submit" => {
                    need_scope(auth, "task:submit")?;
                    state
                        .app_runtime
                        .task_gate
                        .prompt_submit(params)
                        .await
                        .map_err(RpcError::from)
                }

                "gate.list" => {
                    need_scope(auth, "gate:read")?;
                    let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(200);
                    let svc = &state.app_runtime.task_gate;
                    svc.gate_list(
                        opt_str(&params, "status"),
                        opt_str(&params, "taskId"),
                        limit,
                    )
                    .await
                    .map_err(RpcError::from)
                }

                "gate.resolve" => {
                    if !has_scope(&auth.scopes, auth.full, "gate:resolve") {
                        return Err(RpcError::forbidden("missing scope gate:resolve"));
                    }
                    let req = parse_gate_resolve_input(params)?;
                    state
                        .app_runtime
                        .task_gate
                        .gate_resolve(req, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "context.preview" => {
                    need_scope(auth, "task:read")?;
                    let target = target_driver(&params).unwrap_or("omp-rpc");
                    let svc = &state.app_runtime.task_gate;
                    svc.context_preview(
                        opt_str(&params, "taskId"),
                        opt_str(&params, "threadId"),
                        target,
                    )
                    .await
                    .map_err(RpcError::from)
                }

                "context.events" | "events.history" => {
                    need_scope(auth, "task:read")?;
                    let q = parse_events_history_query(&params);
                    state
                        .app_runtime
                        .task_gate
                        .events_history(q, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "thread.switchDriver" => {
                    need_scope(auth, "local:control")?;
                    let target = target_driver(&params)
                        .ok_or_else(|| RpcError::invalid("targetDriverKind required"))?;
                    let svc = &state.app_runtime.task_gate;
                    svc.thread_switch_driver(
                        opt_str(&params, "taskId"),
                        opt_str(&params, "threadId"),
                        target,
                        opt_str(&params, "driverCommand"),
                        &actor,
                    )
                    .await
                    .map_err(RpcError::from)
                }

                _ => Err(
                    RpcError::new("METHOD_NOT_FOUND", format!("unknown method '{}'", method))
                        .with_reason("method_not_found"),
                ),
            }
        })
    }
}

fn opt_str(params: &Value, key: &str) -> Option<String> {
    params.get(key).and_then(Value::as_str).map(str::to_string)
}

fn target_driver(params: &Value) -> Option<&str> {
    params
        .get("targetDriverKind")
        .or_else(|| params.get("targetDriver"))
        .and_then(Value::as_str)
}

fn req_task_id(params: &Value) -> RpcResult<&str> {
    params
        .get("taskId")
        .or_else(|| params.get("id"))
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("taskId required"))
}

fn parse_gate_resolve_input(params: Value) -> RpcResult<workstation_application::GateResolveInput> {
    let req: GateResolveRequest = serde_json::from_value(params)
        .map_err(|e| RpcError::invalid(format!("invalid gate.resolve params: {}", e)))?;
    Ok(workstation_application::GateResolveInput {
        gate_id: req.gate_id,
        choice: req.choice,
        note: req.note,
        expected_revision: req.expected_revision,
        idempotency_key: req.idempotency_key,
        action_digest: req.action_digest,
    })
}

fn parse_events_history_query(params: &Value) -> workstation_application::EventsHistoryQuery {
    workstation_application::EventsHistoryQuery {
        task_id: params
            .get("taskId")
            .and_then(Value::as_str)
            .map(str::to_string),
        thread_id: params
            .get("threadId")
            .and_then(Value::as_str)
            .map(str::to_string),
        after_seq: params
            .get("afterSeq")
            .or_else(|| params.get("after_seq"))
            .and_then(Value::as_i64)
            .unwrap_or(0),
        before_seq: params
            .get("beforeSeq")
            .or_else(|| params.get("before_seq"))
            .and_then(Value::as_i64)
            .filter(|&s| s > 0),
        tail: params.get("tail").and_then(Value::as_bool).unwrap_or(false),
        limit: params.get("limit").and_then(Value::as_i64).unwrap_or(200),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppState;
    use crate::server::registry::{local_test_auth, remote_test_auth};
    use crate::store::test_launch_req;
    use serde_json::json;

    #[tokio::test]
    async fn task_list_and_task_get_return_persisted_tasks_and_enforce_scope() {
        let (dir, state) = AppState::for_test().await;
        let (task, _) = state
            .store
            .create_task(&test_launch_req("rpc task test", dir.path()), "autonomy")
            .await
            .unwrap();

        let auth = local_test_auth();
        let ctx = RpcContext {
            state: &state,
            auth: &auth,
        };

        let listed = TASK_CAPABILITY
            .dispatch(&ctx, "task.list", json!({ "limit": 10 }))
            .await
            .unwrap();
        assert_eq!(listed["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(listed["tasks"][0]["id"], task.id);

        let mission = TASK_CAPABILITY
            .dispatch(&ctx, "task.get", json!({ "taskId": task.id }))
            .await
            .unwrap();
        assert_eq!(mission["task"]["id"], task.id);
        assert_eq!(mission["mode"], "autonomy");

        let denied_auth = remote_test_auth(&[]);
        let denied_ctx = RpcContext {
            state: &state,
            auth: &denied_auth,
        };
        let err = TASK_CAPABILITY
            .dispatch(&denied_ctx, "task.list", json!({}))
            .await
            .unwrap_err();
        assert_eq!(err.code, "POLICY_DENIED");
    }
}
