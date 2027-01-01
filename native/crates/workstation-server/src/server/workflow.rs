use super::ConnAuth;
use super::need_scope;
use super::registry::{RpcCapabilityModule, RpcContext, RpcFuture};
use super::security::{
    reject_remote_workflow_mutate_overrides, reject_remote_workflow_spec_overrides,
};
use crate::AppState;
use crate::types::*;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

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
            match method {
                "workflow.nodes" => {
                    need_scope(auth, "task:read")?;
                    let tid = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    let snap = state.store.get_workflow_nodes_snapshot(tid).await?;
                    Ok(json!({
                        "nodes": snap.nodes,
                        "spec": snap.spec,
                        "graphVersion": snap.graph_version,
                    }))
                }

                "workflow.getGraph" => {
                    need_scope(auth, "task:read")?;
                    let tid = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    crate::read_model::build_workflow_graph(state, tid).await
                }

                "workflow.mutate" => {
                    need_scope(auth, "task:submit")?;
                    let req: workstation_protocol::WorkflowMutateRequest =
                        serde_json::from_value(params.clone()).map_err(|e| {
                            RpcError::invalid(format!("workflow.mutate ops 参数格式错误: {}", e))
                        })?;
                    reject_remote_workflow_mutate_overrides(auth, &req)?;
                    state.supervisor.mutate_workflow_request(state, req).await
                }

                "workflow.listTemplates" => {
                    need_scope(auth, "task:read")?;
                    let q: workstation_protocol::TemplateListQuery =
                        serde_json::from_value(params.clone()).map_err(|e| {
                            RpcError::invalid(format!("listTemplates 参数格式错误: {}", e))
                        })?;
                    state
                        .store
                        .list_templates(q.category, q.query, q.include_archived, q.limit, q.offset)
                        .await
                }

                "workflow.getTemplate" => {
                    need_scope(auth, "task:read")?;
                    let id = params
                        .get("id")
                        .or_else(|| params.get("templateId"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("模板 id required"))?;
                    let detail = state
                        .store
                        .get_template(id)
                        .await?
                        .ok_or_else(|| RpcError::not_found(format!("模板不存在: {}", id)))?;
                    Ok(detail)
                }

                "workflow.createTemplate" => {
                    need_scope(auth, "task:submit")?;
                    let input: workstation_protocol::TemplateInput =
                        serde_json::from_value(params.clone()).map_err(|e| {
                            RpcError::invalid(format!("createTemplate 参数格式错误: {}", e))
                        })?;
                    if let Some(sp) = input.spec.as_ref() {
                        reject_remote_workflow_spec_overrides(auth, sp)?;
                    }
                    crate::app_runtime::template_app_service(state)
                        .create_template(input)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.saveDraft" => {
                    need_scope(auth, "task:submit")?;
                    handle_template_write(state, auth, &params, false).await
                }

                "workflow.publishTemplate" => {
                    need_scope(auth, "task:submit")?;
                    handle_template_write(state, auth, &params, true).await
                }

                "workflow.listTemplateVersions" => {
                    need_scope(auth, "task:read")?;
                    let tid = params
                        .get("templateId")
                        .or_else(|| params.get("id"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("templateId required"))?;
                    let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(30);
                    let offset = params.get("offset").and_then(Value::as_i64).unwrap_or(0);
                    state.store.list_template_versions(tid, limit, offset).await
                }

                "workflow.getTemplateVersion" => {
                    need_scope(auth, "task:read")?;
                    handle_get_template_version(state, &params).await
                }

                "workflow.rollbackTemplate" => {
                    need_scope(auth, "task:submit")?;
                    handle_rollback_template(state, auth, &params).await
                }

                "workflow.duplicateTemplate" => {
                    need_scope(auth, "task:submit")?;
                    let id = params
                        .get("id")
                        .or_else(|| params.get("templateId"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("id required"))?;
                    let name = params
                        .get("name")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string());
                    let version = params.get("version").and_then(Value::as_i64);
                    state.store.duplicate_template(id, name, version).await
                }

                "workflow.archiveTemplate" => {
                    need_scope(auth, "task:submit")?;
                    let id = params
                        .get("id")
                        .or_else(|| params.get("templateId"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("id required"))?;
                    let archived = params
                        .get("archived")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    state.store.archive_template(id, archived).await
                }

                "workflow.validate" => {
                    need_scope(auth, "task:read")?;
                    handle_workflow_validate(state, auth, &params).await
                }

                "workflow.diff" => {
                    need_scope(auth, "task:read")?;
                    let req: workstation_protocol::WorkflowDiffRequest =
                        serde_json::from_value(params.clone())
                            .map_err(|e| RpcError::invalid(format!("diff 参数格式错误: {}", e)))?;
                    let q = workstation_application::DiffGraphQuery {
                        task_id: req.task_id,
                        base_spec: req.base_spec,
                        target_spec: req.target_spec,
                        base_graph_version: req.base_graph_version,
                        target_graph_version: req.target_graph_version,
                    };
                    crate::app_runtime::graph_app_service(state)
                        .diff(q)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.saveLayout" => {
                    need_scope(auth, "task:submit")?;
                    let req = parse_save_layout_request(&params)?;
                    let resp = crate::app_runtime::graph_app_service(state)
                        .save_layout(req)
                        .await
                        .map_err(RpcError::from)?;
                    serde_json::to_value(resp).map_err(|e| RpcError::internal(e.to_string()))
                }

                "workflow.history" => {
                    need_scope(auth, "task:read")?;
                    let tid = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(30);
                    state.store.list_workflow_graph_history(tid, limit).await
                }

                "workflow.getVersion" => {
                    need_scope(auth, "task:read")?;
                    let tid = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    let gv = params
                        .get("graphVersion")
                        .or_else(|| params.get("version"))
                        .and_then(Value::as_i64)
                        .ok_or_else(|| RpcError::invalid("graphVersion required"))?;
                    crate::app_runtime::graph_app_service(state)
                        .get_version_with_diff(tid, gv)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.applySpec" => {
                    need_scope(auth, "task:submit")?;
                    let cmd: workstation_protocol::ApplyGraphRequest =
                        serde_json::from_value(params.clone()).map_err(|e| {
                            RpcError::invalid(format!("applySpec 参数格式错误: {}", e))
                        })?;
                    reject_remote_workflow_spec_overrides(auth, &cmd.spec)?;
                    state.supervisor.apply_workflow_request(state, cmd).await
                }

                "workflow.rollback" => {
                    need_scope(auth, "task:submit")?;
                    handle_workflow_rollback(state, auth, &params).await
                }
                _ => Err(
                    RpcError::new("METHOD_NOT_FOUND", format!("unknown method '{}'", method))
                        .with_reason("method_not_found"),
                ),
            }
        })
    }
}

fn parse_save_layout_request(params: &Value) -> RpcResult<workstation_protocol::SaveLayoutRequest> {
    let req: workstation_protocol::SaveLayoutRequest = serde_json::from_value(params.clone())
        .map_err(|e| RpcError::invalid(format!("layout 参数格式错误: {}", e)))?;
    if req.task_id.trim().is_empty() {
        return Err(RpcError::invalid("taskId required"));
    }
    Ok(req)
}

fn parse_and_check_snapshot_spec(
    auth: &ConnAuth,
    snapshot: &Value,
    err_prefix: &str,
) -> RpcResult<crate::workflow::WorkflowSpec> {
    let spec: crate::workflow::WorkflowSpec =
        serde_json::from_value(snapshot.get("spec").cloned().unwrap_or(Value::Null))
            .map_err(|e| RpcError::internal(format!("{}: {}", err_prefix, e)))?;
    reject_remote_workflow_spec_overrides(auth, &spec)?;
    Ok(spec)
}

#[derive(Debug)]
struct RollbackTemplateParams {
    template_id: String,
    version: Option<i64>,
    note: Option<String>,
    expected_head_version: Option<i64>,
}

fn parse_rollback_template_params(params: &Value) -> RpcResult<RollbackTemplateParams> {
    let template_id = params
        .get("templateId")
        .or_else(|| params.get("id"))
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("templateId required"))?
        .to_string();
    Ok(RollbackTemplateParams {
        template_id,
        version: params.get("version").and_then(Value::as_i64),
        note: params
            .get("note")
            .and_then(Value::as_str)
            .map(|s| s.to_string()),
        expected_head_version: params.get("expectedHeadVersion").and_then(Value::as_i64),
    })
}

#[derive(Debug)]
struct WorkflowRollbackParams<'a> {
    task_id: &'a str,
    target_graph_version: i64,
    expected_graph_version: Option<i64>,
    start: bool,
    reset_done_ids: Vec<String>,
    force_locked: bool,
}

fn parse_workflow_rollback_params(params: &Value) -> RpcResult<WorkflowRollbackParams<'_>> {
    let task_id = params
        .get("taskId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("taskId required"))?;
    let target_graph_version = params
        .get("targetGraphVersion")
        .or_else(|| params.get("version"))
        .and_then(Value::as_i64)
        .ok_or_else(|| RpcError::invalid("targetGraphVersion required"))?;
    let reset_done_ids = params
        .get("resetDoneNodeIds")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();
    Ok(WorkflowRollbackParams {
        task_id,
        target_graph_version,
        expected_graph_version: params.get("expectedGraphVersion").and_then(Value::as_i64),
        start: params.get("start").and_then(Value::as_bool).unwrap_or(true),
        reset_done_ids,
        force_locked: params
            .get("forceLocked")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

async fn handle_template_write(
    state: &Arc<AppState>,
    auth: &ConnAuth,
    params: &Value,
    publish: bool,
) -> RpcResult<Value> {
    let label = if publish {
        "publishTemplate"
    } else {
        "saveDraft"
    };
    let input: workstation_protocol::TemplateInput = serde_json::from_value(params.clone())
        .map_err(|e| RpcError::invalid(format!("{label} 参数格式错误: {e}")))?;
    if let Some(sp) = input.spec.as_ref() {
        reject_remote_workflow_spec_overrides(auth, sp)?;
    }
    let actor = workstation_application::ActorContext::from_actor_id(
        params
            .get("actor")
            .and_then(Value::as_str)
            .unwrap_or("local-user"),
    );
    let svc = crate::app_runtime::template_app_service(state);
    if publish {
        svc.publish_template(input, &actor)
            .await
            .map_err(RpcError::from)
    } else {
        svc.save_draft(input, &actor).await.map_err(RpcError::from)
    }
}

async fn handle_get_template_version(state: &Arc<AppState>, params: &Value) -> RpcResult<Value> {
    let tid = params
        .get("templateId")
        .or_else(|| params.get("id"))
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("templateId required"))?;
    let version = params
        .get("version")
        .and_then(Value::as_i64)
        .ok_or_else(|| RpcError::invalid("version required"))?;
    let v = state
        .store
        .get_template_version(tid, version)
        .await?
        .ok_or_else(|| RpcError::not_found(format!("模板版本 v{} 不存在", version)))?;
    Ok(v)
}

async fn handle_rollback_template(
    state: &Arc<AppState>,
    auth: &ConnAuth,
    params: &Value,
) -> RpcResult<Value> {
    let parsed = parse_rollback_template_params(params)?;
    if !auth.full
        && let Some(ver) = parsed.version
        && let Some(v) = state
            .store
            .get_template_version(&parsed.template_id, ver)
            .await?
    {
        let _ = parse_and_check_snapshot_spec(auth, &v, "stored template version parse failed")?;
    }
    let input = workstation_protocol::TemplateInput {
        id: Some(parsed.template_id),
        version: parsed.version,
        note: parsed.note,
        expected_head_version: parsed.expected_head_version,
        ..Default::default()
    };
    crate::app_runtime::template_app_service(state)
        .rollback_template(input)
        .await
        .map_err(RpcError::from)
}

async fn handle_workflow_validate(
    state: &Arc<AppState>,
    auth: &ConnAuth,
    params: &Value,
) -> RpcResult<Value> {
    let req: workstation_protocol::WorkflowValidateRequest = serde_json::from_value(params.clone())
        .map_err(|e| RpcError::invalid(format!("spec 格式错误: {}", e)))?;
    let mode = req.mode.unwrap_or_else(|| "instance".to_string());
    let verify_commands = req.verify_commands.unwrap_or_default();
    let cwd = match req.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => {
            let canon = crate::workspace::resolve_allowed_workspace_root(state, auth, c).await?;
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
}

async fn handle_workflow_rollback(
    state: &Arc<AppState>,
    auth: &ConnAuth,
    params: &Value,
) -> RpcResult<Value> {
    let parsed = parse_workflow_rollback_params(params)?;
    let entry = state
        .store
        .get_workflow_graph_version_entry(parsed.task_id, parsed.target_graph_version)
        .await?
        .ok_or_else(|| {
            RpcError::not_found(format!(
                "图版本 v{} 快照不存在",
                parsed.target_graph_version
            ))
        })?;
    let spec = parse_and_check_snapshot_spec(auth, &entry, "历史快照 spec 解析失败")?;
    let (cur_layout, _, _) = state
        .store
        .get_workflow_layout_and_origin(parsed.task_id)
        .await;
    let layout = crate::workflow_templates::complete_layout(Some(&cur_layout), &spec);
    let opts = crate::workflow_edit::ApplySpecOptions {
        reset_done_ids: parsed.reset_done_ids,
        reset_changed_done: false,
        force_locked: parsed.force_locked,
        cancel_node_ids: Vec::new(),
        detach_removed: false,
    };
    state
        .supervisor
        .apply_workflow_spec(
            state,
            parsed.task_id,
            parsed.expected_graph_version,
            None,
            "rollback",
            &format!("回滚到图 v{}（生成新版本）", parsed.target_graph_version),
            spec,
            Some(layout),
            opts,
            parsed.start,
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppState;
    use crate::server::registry::{local_test_auth, remote_test_auth};
    use crate::store::test_launch_req;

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

    #[test]
    fn workflow_pure_helpers_validate_rollback_layout_and_snapshot_guards() {
        let rb_params = json!({
            "taskId": "t1",
            "version": 2,
            "expectedGraphVersion": 3,
            "start": false,
            "resetDoneNodeIds": ["n1", "n2"],
            "forceLocked": true
        });
        let rb = parse_workflow_rollback_params(&rb_params).unwrap();
        assert_eq!(rb.task_id, "t1");
        assert_eq!(rb.target_graph_version, 2);
        assert_eq!(rb.expected_graph_version, Some(3));
        assert!(!rb.start);
        assert_eq!(rb.reset_done_ids, vec!["n1", "n2"]);
        assert!(rb.force_locked);
        assert_eq!(
            parse_workflow_rollback_params(&json!({ "taskId": "t1" }))
                .unwrap_err()
                .code,
            "INVALID_INPUT"
        );

        let rbt = parse_rollback_template_params(&json!({
            "id": "tpl_1",
            "version": 1,
            "note": "restore",
            "expectedHeadVersion": 2
        }))
        .unwrap();
        assert_eq!(rbt.template_id, "tpl_1");
        assert_eq!(rbt.version, Some(1));
        assert_eq!(rbt.note.as_deref(), Some("restore"));
        assert_eq!(rbt.expected_head_version, Some(2));
        assert_eq!(
            parse_rollback_template_params(&json!({})).unwrap_err().code,
            "INVALID_INPUT"
        );

        let bad_layout = parse_save_layout_request(&json!({ "layout": {} })).unwrap_err();
        assert_eq!(bad_layout.code, "INVALID_INPUT");
        assert!(parse_save_layout_request(&json!({ "taskId": "t1", "layout": {} })).is_ok());

        let local = local_test_auth();
        let remote = remote_test_auth(&["task:submit"]);
        let cmd_snapshot = json!({
            "spec": {
                "name": "wf",
                "nodes": [{ "id": "n1", "title": "Run", "kind": "command", "command": "echo hi" }]
            }
        });
        assert!(parse_and_check_snapshot_spec(&local, &cmd_snapshot, "parse").is_ok());
        let remote_err =
            parse_and_check_snapshot_spec(&remote, &cmd_snapshot, "parse").unwrap_err();
        assert_eq!(remote_err.code, "POLICY_DENIED");
        assert_eq!(remote_err.reason_code.as_deref(), Some("local_only"));

        let corrupt_err =
            parse_and_check_snapshot_spec(&local, &json!({ "spec": "bad" }), "parse").unwrap_err();
        assert_eq!(corrupt_err.code, "INTERNAL_ERROR");
    }

    #[tokio::test]
    async fn workflow_methods_enforce_scopes_validation_remote_guards_and_happy_paths() {
        use crate::server::registry::{
            assert_missing_scopes_rejected, assert_rpc_err, dispatch_local, dispatch_remote,
        };

        let (dir, state) = AppState::for_test().await;

        // Table-driven missing scope checks across all 20 workflow methods.
        let scope_cases: Vec<(&str, Value, &[&str])> = vec![
            ("workflow.nodes", json!({}), &["gate:read"]),
            ("workflow.getGraph", json!({}), &["gate:read"]),
            ("workflow.mutate", json!({}), &["task:read"]),
            ("workflow.listTemplates", json!({}), &["gate:read"]),
            ("workflow.getTemplate", json!({}), &["gate:read"]),
            ("workflow.createTemplate", json!({}), &["task:read"]),
            ("workflow.saveDraft", json!({}), &["task:read"]),
            ("workflow.publishTemplate", json!({}), &["task:read"]),
            ("workflow.listTemplateVersions", json!({}), &["gate:read"]),
            ("workflow.getTemplateVersion", json!({}), &["gate:read"]),
            ("workflow.rollbackTemplate", json!({}), &["task:read"]),
            ("workflow.duplicateTemplate", json!({}), &["task:read"]),
            ("workflow.archiveTemplate", json!({}), &["task:read"]),
            ("workflow.validate", json!({}), &["gate:read"]),
            ("workflow.diff", json!({}), &["gate:read"]),
            ("workflow.saveLayout", json!({}), &["task:read"]),
            ("workflow.history", json!({}), &["gate:read"]),
            ("workflow.getVersion", json!({}), &["gate:read"]),
            ("workflow.applySpec", json!({}), &["task:read"]),
            ("workflow.rollback", json!({}), &["task:read"]),
        ];
        assert_missing_scopes_rejected(&WORKFLOW_CAPABILITY, &state, &scope_cases).await;

        // Invalid parameters across parameter-validating methods.
        let invalid_cases = [
            ("workflow.nodes", json!({})),
            ("workflow.getGraph", json!({})),
            ("workflow.mutate", json!({})),
            ("workflow.getTemplate", json!({})),
            ("workflow.listTemplateVersions", json!({})),
            ("workflow.getTemplateVersion", json!({})),
            ("workflow.getTemplateVersion", json!({ "templateId": "x" })),
            ("workflow.rollbackTemplate", json!({})),
            ("workflow.duplicateTemplate", json!({})),
            ("workflow.archiveTemplate", json!({})),
            ("workflow.validate", json!({})),
            ("workflow.saveLayout", json!({ "layout": {} })),
            ("workflow.history", json!({})),
            ("workflow.getVersion", json!({})),
            ("workflow.getVersion", json!({ "taskId": "t1" })),
            ("workflow.applySpec", json!({})),
            ("workflow.rollback", json!({})),
            ("workflow.rollback", json!({ "taskId": "t1" })),
        ];
        for (method, params) in invalid_cases {
            let err = dispatch_local(&WORKFLOW_CAPABILITY, &state, method, params)
                .await
                .unwrap_err();
            assert_rpc_err(&err, "INVALID_INPUT", None);
        }

        // Missing entity error mapping.
        for (method, params) in [
            ("workflow.getTemplate", json!({ "id": "missing_tpl" })),
            (
                "workflow.getTemplateVersion",
                json!({ "templateId": "missing_tpl", "version": 1 }),
            ),
            (
                "workflow.rollback",
                json!({ "taskId": "missing_task", "targetGraphVersion": 1 }),
            ),
        ] {
            let err = dispatch_local(&WORKFLOW_CAPABILITY, &state, method, params)
                .await
                .unwrap_err();
            assert_rpc_err(&err, "NOT_FOUND", None);
        }

        // Full SQLite-backed template lifecycle happy path + remote rollbackTemplate guard.
        let safe_spec = json!({
            "name": "Safe Template",
            "nodes": [{ "id": "a", "title": "Plan", "kind": "agent", "prompt": "plan" }]
        });
        let cmd_spec = json!({
            "name": "Cmd Template",
            "nodes": [{ "id": "c", "title": "Run", "kind": "command", "command": "echo hi" }]
        });

        let created = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.createTemplate",
            json!({ "name": "My Tpl", "category": "dev", "spec": cmd_spec }),
        )
        .await
        .unwrap();
        let tpl_id = created["template"]["id"]
            .as_str()
            .or_else(|| created["id"].as_str())
            .expect("template id")
            .to_string();

        let listed = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.listTemplates",
            json!({}),
        )
        .await
        .unwrap();
        assert!(!listed["templates"].as_array().unwrap().is_empty());

        let fetched = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.getTemplate",
            json!({ "id": tpl_id }),
        )
        .await
        .unwrap();
        assert_eq!(
            fetched["template"]["id"]
                .as_str()
                .or_else(|| fetched["id"].as_str()),
            Some(tpl_id.as_str())
        );

        let _draft = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.saveDraft",
            json!({ "id": tpl_id, "name": "My Tpl v2", "spec": safe_spec }),
        )
        .await
        .unwrap();

        let _pub = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.publishTemplate",
            json!({ "id": tpl_id, "name": "My Tpl v2", "spec": safe_spec }),
        )
        .await
        .unwrap();

        let versions = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.listTemplateVersions",
            json!({ "templateId": tpl_id }),
        )
        .await
        .unwrap();
        assert!(versions["versions"].as_array().unwrap().len() >= 2);

        let v1 = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.getTemplateVersion",
            json!({ "templateId": tpl_id, "version": 1 }),
        )
        .await
        .unwrap();
        assert_eq!(v1["version"], 1);

        // Remote rollbackTemplate to v1 (which has a command node) is blocked as local_only.
        let remote_rb_tpl = dispatch_remote(
            &WORKFLOW_CAPABILITY,
            &state,
            &["task:submit"],
            "workflow.rollbackTemplate",
            json!({ "templateId": tpl_id, "version": 1 }),
        )
        .await
        .unwrap_err();
        assert_rpc_err(&remote_rb_tpl, "POLICY_DENIED", Some("local_only"));

        let _rb_tpl = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.rollbackTemplate",
            json!({ "templateId": tpl_id, "version": 1 }),
        )
        .await
        .unwrap();

        let dup = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.duplicateTemplate",
            json!({ "id": tpl_id, "name": "Dup Tpl" }),
        )
        .await
        .unwrap();
        assert!(dup["template"]["id"].is_string() || dup["id"].is_string());

        let arch = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.archiveTemplate",
            json!({ "id": tpl_id, "archived": true }),
        )
        .await
        .unwrap();
        assert_eq!(arch["archived"], true);

        // Workflow instance graph happy paths: nodes, validate, diff, saveLayout, history, getVersion, applySpec, rollback.
        let (wf_task, _) = state
            .store
            .create_task(&test_launch_req("wf ops", dir.path()), "workflow")
            .await
            .unwrap();
        let initial_spec: crate::workflow::WorkflowSpec =
            serde_json::from_value(cmd_spec.clone()).unwrap();
        state
            .store
            .set_task_workflow_spec(&wf_task.id, &cmd_spec.to_string())
            .await
            .unwrap();
        state
            .store
            .record_initial_workflow_graph_version(&wf_task.id, &initial_spec, "launch", "init")
            .await
            .unwrap();

        let nodes = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.nodes",
            json!({ "taskId": wf_task.id }),
        )
        .await
        .unwrap();
        assert_eq!(nodes["graphVersion"], 1);

        let validated = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.validate",
            json!({ "spec": safe_spec }),
        )
        .await
        .unwrap();
        assert!(validated.get("ok").is_some() || validated.get("errors").is_some());

        let diffed = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.diff",
            json!({ "baseSpec": cmd_spec, "targetSpec": safe_spec }),
        )
        .await
        .unwrap();
        assert!(diffed.is_object());

        let layout = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.saveLayout",
            json!({ "taskId": wf_task.id, "layout": { "nodes": {} } }),
        )
        .await
        .unwrap();
        assert!(layout.is_object());

        let hist = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.history",
            json!({ "taskId": wf_task.id }),
        )
        .await
        .unwrap();
        assert_eq!(hist["versions"].as_array().unwrap().len(), 1);

        let gv1 = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.getVersion",
            json!({ "taskId": wf_task.id, "graphVersion": 1 }),
        )
        .await
        .unwrap();
        assert_eq!(
            gv1["graphVersion"]
                .as_i64()
                .or_else(|| gv1["version"]["graphVersion"].as_i64())
                .or_else(|| gv1["version"]["version"].as_i64()),
            Some(1)
        );

        // Remote applySpec with command node is rejected as local_only.
        let remote_apply = dispatch_remote(
            &WORKFLOW_CAPABILITY,
            &state,
            &["task:submit"],
            "workflow.applySpec",
            json!({ "taskId": wf_task.id, "spec": cmd_spec, "start": false }),
        )
        .await
        .unwrap_err();
        assert_rpc_err(&remote_apply, "POLICY_DENIED", Some("local_only"));

        let applied = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.applySpec",
            json!({ "taskId": wf_task.id, "spec": safe_spec, "start": false }),
        )
        .await
        .unwrap();
        assert_eq!(applied["graphVersion"], 2);

        // Remote rollback to v1 (command node) is rejected as local_only.
        let remote_rb = dispatch_remote(
            &WORKFLOW_CAPABILITY,
            &state,
            &["task:submit"],
            "workflow.rollback",
            json!({ "taskId": wf_task.id, "targetGraphVersion": 1, "start": false }),
        )
        .await
        .unwrap_err();
        assert_rpc_err(&remote_rb, "POLICY_DENIED", Some("local_only"));

        let rolled = dispatch_local(
            &WORKFLOW_CAPABILITY,
            &state,
            "workflow.rollback",
            json!({ "taskId": wf_task.id, "targetGraphVersion": 1, "start": false }),
        )
        .await
        .unwrap();
        assert_eq!(rolled["graphVersion"], 3);

        let unknown = dispatch_local(&WORKFLOW_CAPABILITY, &state, "workflow.unknown", json!({}))
            .await
            .unwrap_err();
        assert_rpc_err(&unknown, "METHOD_NOT_FOUND", Some("method_not_found"));
    }
}
