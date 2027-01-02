use super::{app_err_from_rpc, auth_from_actor, upgrade_state};
use crate::AppState;
use crate::read_model;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Weak;
use workstation_application::{ActorContext, BoxFuture, WorkflowPort, WorkflowRollbackRequest};
use workstation_protocol::{
    ApplyGraphRequest, TemplateListQuery, WorkflowMutateRequest, WorkflowValidateRequest,
};

pub(super) struct ServerWorkflowPort {
    pub(super) state: Weak<AppState>,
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
