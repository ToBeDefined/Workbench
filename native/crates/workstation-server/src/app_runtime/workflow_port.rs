use super::handles::AppHandles;
use super::{app_err_from_rpc, auth_from_actor};
use crate::AppState;
use crate::read_model;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;
use workstation_application::{
    ActorContext, AppError, BoxFuture, WorkflowAppService, WorkflowPort, WorkflowRollbackRequest,
};
use workstation_protocol::{
    ApplyGraphRequest, GetGraphResp, TemplateListQuery, WorkflowArchiveTemplateResponse,
    WorkflowHistoryResponse, WorkflowMutateRequest, WorkflowMutationResponse,
    WorkflowNodeSnapshotItem, WorkflowNodesSnapshotResponse, WorkflowTemplateDetailResponse,
    WorkflowTemplateListResponse, WorkflowTemplateVersionListResponse,
    WorkflowTemplateVersionResponse, WorkflowValidateRequest, WorkflowValidateResponse,
};

fn decode_port_dto<T: DeserializeOwned>(value: Value) -> Result<T, AppError> {
    serde_json::from_value(value)
        .map_err(|e| AppError::internal(format!("workflow port response decode failed: {}", e)))
}

/// Workflow 端口适配器：显式注入 store/supervisor/templates 等依赖。
pub(crate) struct ServerWorkflowPort {
    pub(crate) handles: AppHandles,
}

impl ServerWorkflowPort {
    pub(crate) fn from_state(state: &Arc<AppState>) -> Self {
        Self {
            handles: AppHandles::from_state(state),
        }
    }

    pub(crate) fn service(&self) -> WorkflowAppService<'_> {
        WorkflowAppService::new(self, self.handles.templates.clone())
    }
}

impl WorkflowPort for ServerWorkflowPort {
    fn get_nodes_snapshot(&self, task_id: &str) -> BoxFuture<'_, WorkflowNodesSnapshotResponse> {
        let store = self.handles.store.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let snap = store
                .get_workflow_nodes_snapshot(&tid)
                .await
                .map_err(app_err_from_rpc)?;
            let nodes = snap
                .nodes
                .into_iter()
                .map(decode_port_dto::<WorkflowNodeSnapshotItem>)
                .collect::<Result<Vec<_>, _>>()?;
            let spec = snap.spec;
            Ok(WorkflowNodesSnapshotResponse {
                nodes,
                spec,
                graph_version: snap.graph_version,
            })
        })
    }

    fn get_graph(&self, task_id: &str) -> BoxFuture<'_, GetGraphResp> {
        let store = self.handles.store.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let value = read_model::build_workflow_graph(&store, &tid)
                .await
                .map_err(app_err_from_rpc)?;
            decode_port_dto::<GetGraphResp>(value)
        })
    }

    fn mutate_workflow(
        &self,
        req: WorkflowMutateRequest,
    ) -> BoxFuture<'_, WorkflowMutationResponse> {
        let ctx = self.handles.loop_ctx();
        let graph = self.handles.graph.clone();
        Box::pin(async move {
            let value = ctx
                .supervisor
                .mutate_workflow_request(&ctx, &graph, req)
                .await
                .map_err(app_err_from_rpc)?;
            decode_port_dto(value)
        })
    }

    fn apply_workflow_spec(
        &self,
        req: ApplyGraphRequest,
    ) -> BoxFuture<'_, WorkflowMutationResponse> {
        let ctx = self.handles.loop_ctx();
        let graph = self.handles.graph.clone();
        Box::pin(async move {
            let value = ctx
                .supervisor
                .apply_workflow_request(&ctx, &graph, req)
                .await
                .map_err(app_err_from_rpc)?;
            decode_port_dto(value)
        })
    }

    fn rollback_workflow(
        &self,
        req: WorkflowRollbackRequest,
        actor: &ActorContext,
    ) -> BoxFuture<'_, WorkflowMutationResponse> {
        let ctx = self.handles.loop_ctx();
        let graph = self.handles.graph.clone();
        let actor = actor.clone();
        Box::pin(async move {
            let value = ctx
                .supervisor
                .rollback_workflow_request(&ctx, &graph, req, &actor)
                .await
                .map_err(app_err_from_rpc)?;
            decode_port_dto(value)
        })
    }

    fn list_templates(
        &self,
        query: TemplateListQuery,
    ) -> BoxFuture<'_, WorkflowTemplateListResponse> {
        let store = self.handles.store.clone();
        Box::pin(async move {
            store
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

    fn get_template(&self, id: &str) -> BoxFuture<'_, Option<WorkflowTemplateDetailResponse>> {
        let store = self.handles.store.clone();
        let id = id.to_string();
        Box::pin(async move { store.get_template(&id).await.map_err(app_err_from_rpc) })
    }

    fn list_template_versions(
        &self,
        template_id: &str,
        limit: i64,
        offset: i64,
    ) -> BoxFuture<'_, WorkflowTemplateVersionListResponse> {
        let store = self.handles.store.clone();
        let tid = template_id.to_string();
        Box::pin(async move {
            store
                .list_template_versions(&tid, limit, offset)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn get_template_version(
        &self,
        template_id: &str,
        version: i64,
    ) -> BoxFuture<'_, Option<WorkflowTemplateVersionResponse>> {
        let store = self.handles.store.clone();
        let tid = template_id.to_string();
        Box::pin(async move {
            store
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
    ) -> BoxFuture<'_, WorkflowTemplateDetailResponse> {
        let store = self.handles.store.clone();
        let id = id.to_string();
        Box::pin(async move {
            store
                .duplicate_template(&id, name, version)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn archive_template(
        &self,
        id: &str,
        archived: bool,
    ) -> BoxFuture<'_, WorkflowArchiveTemplateResponse> {
        let store = self.handles.store.clone();
        let id = id.to_string();
        Box::pin(async move {
            store
                .archive_template(&id, archived)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn validate_workflow(
        &self,
        req: WorkflowValidateRequest,
        actor: &ActorContext,
    ) -> BoxFuture<'_, WorkflowValidateResponse> {
        let roots = Arc::clone(&self.handles.roots);
        let store = self.handles.store.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let mode = req.mode.unwrap_or_else(|| "instance".to_string());
            let verify_commands = req.verify_commands.unwrap_or_default();
            let cwd = match req.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(c) => {
                    let canon = crate::workspace::resolve_workspace_root(&roots, &store, &auth, c)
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
            Ok(WorkflowValidateResponse {
                ok: v.ok,
                errors: v.errors,
                warnings: v.warnings,
                hints: v.hints,
                stats: v.stats,
                detected_commands: detected,
            })
        })
    }

    fn list_history(&self, task_id: &str, limit: i64) -> BoxFuture<'_, WorkflowHistoryResponse> {
        let store = self.handles.store.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            store
                .list_workflow_graph_history(&tid, limit)
                .await
                .map_err(app_err_from_rpc)
        })
    }
}
