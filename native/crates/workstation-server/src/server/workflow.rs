use super::need_scope;
use super::registry::{RpcCapabilityModule, RpcContext, RpcFuture};
use super::security::{
    reject_remote_workflow_mutate_overrides, reject_remote_workflow_spec_overrides,
};
use crate::types::*;
use serde_json::{Value, json};
use std::path::Path;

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
                    let gv = state.store.get_workflow_graph_version(tid).await;
                    Ok(
                        json!({ "nodes": state.store.list_workflow_nodes(tid).await, "spec": state.store.get_workflow_spec(tid).await, "graphVersion": gv }),
                    )
                }

                "workflow.getGraph" => {
                    need_scope(auth, "task:read")?;
                    let tid = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    let task = state
                        .store
                        .get_task(tid)
                        .await?
                        .ok_or_else(|| RpcError::not_found("task not found"))?;
                    let gv = state.store.get_workflow_graph_version(tid).await;
                    if task.mode != "workflow" {
                        let resp = workstation_protocol::GetGraphResp {
                            task_id: tid.to_string(),
                            mode: task.mode,
                            supported: false,
                            graph_version: gv,
                            max_parallel: 0,
                            name: String::new(),
                            verify_commands: vec![],
                            cwd: String::new(),
                            has_parent_mobile: false,
                            spec: None,
                            layout: json!({}),
                            source_template_id: None,
                            source_template_version: None,
                            layers: vec![],
                            nodes: vec![],
                        };
                        return serde_json::to_value(resp).map_err(|e| {
                            RpcError::internal(format!("getGraph 序列化失败: {}", e))
                        });
                    }
                    let spec_val = state.store.get_workflow_spec(tid).await.unwrap_or_else(|| {
                        serde_json::to_value(crate::workflow::builtin_workflow_with_verify(
                            &task.objective,
                            None,
                            &task.verify_commands,
                        ))
                        .unwrap_or(Value::Null)
                    });
                    let mut spec: crate::workflow::WorkflowSpec = serde_json::from_value(spec_val)
                        .map_err(|e| {
                            RpcError::internal(format!("workflowSpec parse failed: {}", e))
                        })?;
                    spec.graph_version = gv;
                    let runtime_rows = state.store.list_workflow_nodes(tid).await;
                    let child_map = state.store.child_runtime_map(tid).await;
                    let dto_nodes = crate::workflow::merge_workflow_nodes_dtos(
                        &spec,
                        &runtime_rows,
                        &child_map,
                    );
                    let (raw_layout, src_tpl_id, src_tpl_ver) =
                        state.store.get_workflow_layout_and_origin(tid).await;
                    let has_layout_nodes = raw_layout
                        .get("nodes")
                        .and_then(Value::as_object)
                        .map(|m| !m.is_empty())
                        .unwrap_or(false);
                    let layout = if has_layout_nodes {
                        crate::workflow_templates::complete_layout(Some(&raw_layout), &spec)
                    } else {
                        crate::workflow_templates::complete_layout(None, &spec)
                    };
                    let layers = crate::workflow::topo_layers(&spec);
                    let max_parallel = spec.max_parallel.unwrap_or(3);
                    let name = spec.name.clone().unwrap_or_default();
                    let has_mobile = state.store.get_task_mobile_spec(tid).await.is_some();
                    let resp = workstation_protocol::GetGraphResp {
                        task_id: tid.to_string(),
                        mode: task.mode,
                        supported: true,
                        graph_version: gv,
                        max_parallel,
                        name,
                        verify_commands: task.verify_commands,
                        cwd: task.effective_cwd,
                        has_parent_mobile: has_mobile,
                        spec: Some(spec),
                        layout,
                        source_template_id: src_tpl_id,
                        source_template_version: src_tpl_ver,
                        layers,
                        nodes: dto_nodes,
                    };
                    serde_json::to_value(resp)
                        .map_err(|e| RpcError::internal(format!("getGraph 序列化失败: {}", e)))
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
                    let input: workstation_protocol::TemplateInput =
                        serde_json::from_value(params.clone()).map_err(|e| {
                            RpcError::invalid(format!("saveDraft 参数格式错误: {}", e))
                        })?;
                    if let Some(sp) = input.spec.as_ref() {
                        reject_remote_workflow_spec_overrides(auth, sp)?;
                    }
                    let actor = workstation_application::ActorContext::from_actor_id(
                        params
                            .get("actor")
                            .and_then(Value::as_str)
                            .unwrap_or("local-user"),
                    );
                    crate::app_runtime::template_app_service(state)
                        .save_draft(input, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "workflow.publishTemplate" => {
                    need_scope(auth, "task:submit")?;
                    let input: workstation_protocol::TemplateInput =
                        serde_json::from_value(params.clone()).map_err(|e| {
                            RpcError::invalid(format!("publishTemplate 参数格式错误: {}", e))
                        })?;
                    if let Some(sp) = input.spec.as_ref() {
                        reject_remote_workflow_spec_overrides(auth, sp)?;
                    }
                    let actor = workstation_application::ActorContext::from_actor_id(
                        params
                            .get("actor")
                            .and_then(Value::as_str)
                            .unwrap_or("local-user"),
                    );
                    crate::app_runtime::template_app_service(state)
                        .publish_template(input, &actor)
                        .await
                        .map_err(RpcError::from)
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
                        .ok_or_else(|| {
                            RpcError::not_found(format!("模板版本 v{} 不存在", version))
                        })?;
                    Ok(v)
                }

                "workflow.rollbackTemplate" => {
                    need_scope(auth, "task:submit")?;
                    let tid = params
                        .get("templateId")
                        .or_else(|| params.get("id"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("templateId required"))?;
                    let note = params
                        .get("note")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string());
                    let input = workstation_protocol::TemplateInput {
                        id: Some(tid.to_string()),
                        version: params.get("version").and_then(Value::as_i64),
                        note,
                        expected_head_version: params
                            .get("expectedHeadVersion")
                            .and_then(Value::as_i64),
                        ..Default::default()
                    };
                    crate::app_runtime::template_app_service(state)
                        .rollback_template(input)
                        .await
                        .map_err(RpcError::from)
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
                    let req: workstation_protocol::WorkflowValidateRequest =
                        serde_json::from_value(params.clone())
                            .map_err(|e| RpcError::invalid(format!("spec 格式错误: {}", e)))?;
                    let mode = req.mode.unwrap_or_else(|| "instance".to_string());
                    let verify_commands = req.verify_commands.unwrap_or_default();
                    let cwd = req.cwd;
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
                    let req: workstation_protocol::SaveLayoutRequest =
                        serde_json::from_value(params.clone()).map_err(|e| {
                            RpcError::invalid(format!("layout 参数格式错误: {}", e))
                        })?;
                    let task = state
                        .store
                        .get_task(&req.task_id)
                        .await?
                        .ok_or_else(|| RpcError::not_found("task not found"))?;
                    if task.mode != "workflow" {
                        return Err(RpcError::invalid(
                            "只有 mode=workflow 的任务支持保存 DAG 布局",
                        ));
                    }
                    let saved_at = state
                        .store
                        .save_workflow_layout(&req.task_id, &req.layout)
                        .await?;
                    let graph_version = state.store.get_workflow_graph_version(&req.task_id).await;
                    serde_json::to_value(workstation_protocol::SaveLayoutResponse {
                        ok: true,
                        saved_at,
                        graph_version,
                    })
                    .map_err(|e| RpcError::internal(e.to_string()))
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
                    let mut entry = state
                        .store
                        .get_workflow_graph_version_entry(tid, gv)
                        .await?
                        .ok_or_else(|| {
                            RpcError::not_found(format!(
                                "图版本 v{} 快照不存在或已超出保留窗口",
                                gv
                            ))
                        })?;
                    let diff_cur = if let Some(cur_sv) = state.store.get_workflow_spec(tid).await {
                        match (
                            serde_json::from_value::<crate::workflow::WorkflowSpec>(
                                entry.get("spec").cloned().unwrap_or(Value::Null),
                            ),
                            serde_json::from_value::<crate::workflow::WorkflowSpec>(cur_sv),
                        ) {
                            (Ok(hs), Ok(cs)) => crate::workflow_edit::diff_workflow_specs(&hs, &cs),
                            _ => Value::Null,
                        }
                    } else {
                        Value::Null
                    };
                    if let Some(obj) = entry.as_object_mut() {
                        obj.insert("diffWithCurrent".into(), diff_cur);
                    }
                    Ok(entry)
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
                    let tid = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    let target_gv = params
                        .get("targetGraphVersion")
                        .or_else(|| params.get("version"))
                        .and_then(Value::as_i64)
                        .ok_or_else(|| RpcError::invalid("targetGraphVersion required"))?;
                    let entry = state
                        .store
                        .get_workflow_graph_version_entry(tid, target_gv)
                        .await?
                        .ok_or_else(|| {
                            RpcError::not_found(format!("图版本 v{} 快照不存在", target_gv))
                        })?;
                    let spec: crate::workflow::WorkflowSpec =
                        serde_json::from_value(entry.get("spec").cloned().unwrap_or(Value::Null))
                            .map_err(|e| {
                            RpcError::internal(format!("历史快照 spec 解析失败: {}", e))
                        })?;
                    let exp_gv = params.get("expectedGraphVersion").and_then(Value::as_i64);
                    let start = params.get("start").and_then(Value::as_bool).unwrap_or(true);
                    let reset_done_ids: Vec<String> = params
                        .get("resetDoneNodeIds")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .map(|s| s.to_string())
                                .collect()
                        })
                        .unwrap_or_default();
                    let (cur_layout, _, _) = state.store.get_workflow_layout_and_origin(tid).await;
                    let layout =
                        crate::workflow_templates::complete_layout(Some(&cur_layout), &spec);
                    let opts = crate::workflow_edit::ApplySpecOptions {
                        reset_done_ids,
                        reset_changed_done: false,
                        force_locked: params
                            .get("forceLocked")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        cancel_node_ids: Vec::new(),
                        detach_removed: false,
                    };
                    state
                        .supervisor
                        .apply_workflow_spec(
                            state,
                            tid,
                            exp_gv,
                            None,
                            "rollback",
                            &format!("回滚到图 v{}（生成新版本）", target_gv),
                            spec,
                            Some(layout),
                            opts,
                            start,
                        )
                        .await
                }
                _ => Err(
                    RpcError::new("METHOD_NOT_FOUND", format!("unknown method '{}'", method))
                        .with_reason("method_not_found"),
                ),
            }
        })
    }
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
}
