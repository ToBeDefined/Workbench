use super::actor_from_auth;
use super::need_scope;
use super::registry::{RpcCapabilityModule, RpcContext, RpcFuture};
use crate::types::*;
use serde_json::Value;

pub(super) struct WorkflowCapability;

pub(super) static WORKFLOW_CAPABILITY: WorkflowCapability = WorkflowCapability;

const METHODS: &[&str] = &[
    "workflow.nodes",
    "workflow.getGraph",
    "workflow.mutate",
    "workflow.listTemplates",
    "workflow.getTemplate",
    "workflow.createTemplate",
    "workflow.saveDraft",
    "workflow.publishTemplate",
    "workflow.listTemplateVersions",
    "workflow.getTemplateVersion",
    "workflow.rollbackTemplate",
    "workflow.duplicateTemplate",
    "workflow.archiveTemplate",
    "workflow.validate",
    "workflow.diff",
    "workflow.saveLayout",
    "workflow.history",
    "workflow.getVersion",
    "workflow.applySpec",
    "workflow.rollback",
];

impl RpcCapabilityModule for WorkflowCapability {
    fn id(&self) -> &'static str {
        "workflow"
    }

    fn display_name(&self) -> &'static str {
        "Workflow Orchestration"
    }

    fn description(&self) -> &'static str {
        "DAG workflow graph inspection, mutations, templates, validation, and rollback"
    }

    fn required_scopes(&self) -> &'static [&'static str] {
        &["task:read", "task:submit"]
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
                "workflow.nodes" => {
                    need_scope(auth, "task:read")?;
                    let tid = req_str(&params, "taskId", "taskId required")?;
                    state
                        .app_runtime
                        .workflow
                        .nodes(tid)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.getGraph" => {
                    need_scope(auth, "task:read")?;
                    let tid = req_str(&params, "taskId", "taskId required")?;
                    state
                        .app_runtime
                        .workflow
                        .get_graph(tid)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.mutate" => {
                    need_scope(auth, "task:submit")?;
                    let req: workstation_protocol::WorkflowMutateRequest =
                        serde_json::from_value(params).map_err(|e| {
                            RpcError::invalid(format!("workflow.mutate ops 参数格式错误: {}", e))
                        })?;
                    state
                        .app_runtime
                        .workflow
                        .mutate(req, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.listTemplates" => {
                    need_scope(auth, "task:read")?;
                    let q: workstation_protocol::TemplateListQuery = serde_json::from_value(params)
                        .map_err(|e| {
                            RpcError::invalid(format!("listTemplates 参数格式错误: {}", e))
                        })?;
                    state
                        .app_runtime
                        .workflow
                        .list_templates(q)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.getTemplate" => {
                    need_scope(auth, "task:read")?;
                    let id = req_str_alt(&params, "id", "templateId", "模板 id required")?;
                    state
                        .app_runtime
                        .workflow
                        .get_template(id)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.createTemplate" => {
                    need_scope(auth, "task:submit")?;
                    let input: workstation_protocol::TemplateInput = serde_json::from_value(params)
                        .map_err(|e| {
                            RpcError::invalid(format!("createTemplate 参数格式错误: {}", e))
                        })?;
                    state
                        .app_runtime
                        .workflow
                        .create_template(input, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.saveDraft" => {
                    need_scope(auth, "task:submit")?;
                    let req_actor = params
                        .get("actor")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let input: workstation_protocol::TemplateInput = serde_json::from_value(params)
                        .map_err(|e| RpcError::invalid(format!("saveDraft 参数格式错误: {e}")))?;
                    state
                        .app_runtime
                        .workflow
                        .save_draft(input, req_actor.as_deref(), &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.publishTemplate" => {
                    need_scope(auth, "task:submit")?;
                    let req_actor = params
                        .get("actor")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let input: workstation_protocol::TemplateInput = serde_json::from_value(params)
                        .map_err(|e| {
                            RpcError::invalid(format!("publishTemplate 参数格式错误: {e}"))
                        })?;
                    state
                        .app_runtime
                        .workflow
                        .publish_template(input, req_actor.as_deref(), &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.listTemplateVersions" => {
                    need_scope(auth, "task:read")?;
                    let tid = req_str_alt(&params, "templateId", "id", "templateId required")?;
                    let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(30);
                    let offset = params.get("offset").and_then(Value::as_i64).unwrap_or(0);
                    state
                        .app_runtime
                        .workflow
                        .list_template_versions(tid, limit, offset)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.getTemplateVersion" => {
                    need_scope(auth, "task:read")?;
                    let tid = req_str_alt(&params, "templateId", "id", "templateId required")?;
                    let ver = params
                        .get("version")
                        .and_then(Value::as_i64)
                        .ok_or_else(|| RpcError::invalid("version required"))?;
                    state
                        .app_runtime
                        .workflow
                        .get_template_version(tid, ver)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.rollbackTemplate" => {
                    need_scope(auth, "task:submit")?;
                    let tid = req_str_alt(&params, "templateId", "id", "templateId required")?;
                    let ver = params.get("version").and_then(Value::as_i64);
                    let input = parse_rollback_template_input(tid, ver, &params);
                    state
                        .app_runtime
                        .workflow
                        .rollback_template(input, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.duplicateTemplate" => {
                    need_scope(auth, "task:submit")?;
                    let id = req_str_alt(&params, "id", "templateId", "id required")?;
                    let name = params
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let ver = params.get("version").and_then(Value::as_i64);
                    state
                        .app_runtime
                        .workflow
                        .duplicate_template(id, name, ver)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.archiveTemplate" => {
                    need_scope(auth, "task:submit")?;
                    let id = req_str_alt(&params, "id", "templateId", "id required")?;
                    let archived = params
                        .get("archived")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    state
                        .app_runtime
                        .workflow
                        .archive_template(id, archived)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.validate" => {
                    need_scope(auth, "task:read")?;
                    let req: workstation_protocol::WorkflowValidateRequest =
                        serde_json::from_value(params)
                            .map_err(|e| RpcError::invalid(format!("spec 格式错误: {}", e)))?;
                    state
                        .app_runtime
                        .workflow
                        .validate(req, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.diff" => {
                    need_scope(auth, "task:read")?;
                    let q = parse_diff_query(params)?;
                    state
                        .app_runtime
                        .graph
                        .diff(q)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.saveLayout" => {
                    need_scope(auth, "task:submit")?;
                    let req: workstation_protocol::SaveLayoutRequest =
                        serde_json::from_value(params).map_err(|e| {
                            RpcError::invalid(format!("layout 参数格式错误: {}", e))
                        })?;
                    let resp = state
                        .app_runtime
                        .graph
                        .save_layout(req)
                        .await
                        .map_err(RpcError::from)?;
                    serde_json::to_value(resp).map_err(|e| RpcError::internal(e.to_string()))
                }

                "workflow.history" => {
                    need_scope(auth, "task:read")?;
                    let tid = req_str(&params, "taskId", "taskId required")?;
                    let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(30);
                    state
                        .app_runtime
                        .workflow
                        .history(tid, limit)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.getVersion" => {
                    need_scope(auth, "task:read")?;
                    let tid = req_str(&params, "taskId", "taskId required")?;
                    let gv = params
                        .get("graphVersion")
                        .or_else(|| params.get("version"))
                        .and_then(Value::as_i64)
                        .ok_or_else(|| RpcError::invalid("graphVersion required"))?;
                    state
                        .app_runtime
                        .graph
                        .get_version_with_diff(tid, gv)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.applySpec" => {
                    need_scope(auth, "task:submit")?;
                    let cmd: workstation_protocol::ApplyGraphRequest =
                        serde_json::from_value(params).map_err(|e| {
                            RpcError::invalid(format!("applySpec 参数格式错误: {}", e))
                        })?;
                    state
                        .app_runtime
                        .workflow
                        .apply_spec(cmd, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.rollback" => {
                    need_scope(auth, "task:submit")?;
                    let req = parse_rollback_request(&params)?;
                    state
                        .app_runtime
                        .workflow
                        .rollback(req, &actor)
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

fn req_str<'a>(params: &'a Value, key: &str, msg: &str) -> RpcResult<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid(msg))
}

fn req_str_alt<'a>(params: &'a Value, primary: &str, alt: &str, msg: &str) -> RpcResult<&'a str> {
    params
        .get(primary)
        .or_else(|| params.get(alt))
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid(msg))
}

fn parse_diff_query(params: Value) -> RpcResult<workstation_application::DiffGraphQuery> {
    let req: workstation_protocol::WorkflowDiffRequest = serde_json::from_value(params)
        .map_err(|e| RpcError::invalid(format!("diff 参数格式错误: {}", e)))?;
    Ok(workstation_application::DiffGraphQuery {
        task_id: req.task_id,
        base_spec: req.base_spec,
        target_spec: req.target_spec,
        base_graph_version: req.base_graph_version,
        target_graph_version: req.target_graph_version,
    })
}

fn parse_rollback_template_input(
    tid: &str,
    version: Option<i64>,
    params: &Value,
) -> workstation_protocol::TemplateInput {
    workstation_protocol::TemplateInput {
        id: Some(tid.to_string()),
        version,
        note: params
            .get("note")
            .and_then(Value::as_str)
            .map(str::to_string),
        expected_head_version: params.get("expectedHeadVersion").and_then(Value::as_i64),
        ..Default::default()
    }
}

fn parse_rollback_request(
    params: &Value,
) -> RpcResult<workstation_application::WorkflowRollbackRequest> {
    let task_id = req_str(params, "taskId", "taskId required")?.to_string();
    let target_graph_version = params
        .get("targetGraphVersion")
        .or_else(|| params.get("version"))
        .and_then(Value::as_i64)
        .ok_or_else(|| RpcError::invalid("targetGraphVersion required"))?;
    let reset_done_node_ids = params
        .get("resetDoneNodeIds")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Ok(workstation_application::WorkflowRollbackRequest {
        task_id,
        target_graph_version,
        expected_graph_version: params.get("expectedGraphVersion").and_then(Value::as_i64),
        start: params.get("start").and_then(Value::as_bool).unwrap_or(true),
        reset_done_node_ids,
        force_locked: params
            .get("forceLocked")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppState;
    use crate::server::registry::{local_test_auth, remote_test_auth};
    use crate::store::test_launch_req;
    use serde_json::json;

    #[tokio::test]
    async fn workflow_get_graph_and_remote_mutate_rejection_work_in_isolation() {
        let (dir, state) = AppState::for_test().await;
        let (wf_task, _) = state
            .store
            .create_task(&test_launch_req("wf rpc test", dir.path()), "workflow")
            .await
            .unwrap();
        let (auto_task, _) = state
            .store
            .create_task(&test_launch_req("autonomy task", dir.path()), "autonomy")
            .await
            .unwrap();

        let local_auth = local_test_auth();
        let local_ctx = RpcContext {
            state: &state,
            auth: &local_auth,
        };

        let non_wf = WORKFLOW_CAPABILITY
            .dispatch(
                &local_ctx,
                "workflow.getGraph",
                json!({ "taskId": auto_task.id }),
            )
            .await
            .unwrap();
        assert_eq!(non_wf["supported"], false);

        let wf_graph = WORKFLOW_CAPABILITY
            .dispatch(
                &local_ctx,
                "workflow.getGraph",
                json!({ "taskId": wf_task.id }),
            )
            .await
            .unwrap();
        assert_eq!(wf_graph["supported"], true);
        assert_eq!(wf_graph["taskId"], wf_task.id);
        assert!(!wf_graph["nodes"].as_array().unwrap().is_empty());

        // Remote session attempting command override via workflow.mutate is blocked.
        let remote_auth = remote_test_auth(&["task:submit"]);
        let remote_ctx = RpcContext {
            state: &state,
            auth: &remote_auth,
        };
        let err = WORKFLOW_CAPABILITY
            .dispatch(
                &remote_ctx,
                "workflow.mutate",
                json!({
                    "taskId": wf_task.id,
                    "expectedGraphVersion": 1,
                    "ops": [{
                        "op": "addNode",
                        "node": {
                            "id": "cmd_override",
                            "title": "Shell",
                            "kind": "command",
                            "command": "echo pwn"
                        }
                    }]
                }),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "POLICY_DENIED");
        assert_eq!(err.reason_code.as_deref(), Some("local_only"));
    }
}
