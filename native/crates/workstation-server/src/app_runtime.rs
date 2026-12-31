use crate::AppState;
use crate::hub::Hub;
use crate::store::Store;
use std::sync::Arc;
use workstation_application::{
    AppError, BoxFuture, EventBroadcaster, InstanceGraphAppService, TemplateAppService,
    TemplateGateway,
};
use workstation_infrastructure::{SqliteUnitOfWork, SystemClock};
use workstation_protocol::{EventEnvelope, TemplateInput};

pub struct HubEventBroadcaster(pub Arc<Hub>);
impl EventBroadcaster for HubEventBroadcaster {
    fn broadcast(&self, ev: &EventEnvelope) {
        self.0.publish_event(ev.clone());
    }
}

pub fn graph_app_service(state: &AppState) -> InstanceGraphAppService<SqliteUnitOfWork> {
    let uow = SqliteUnitOfWork::new(
        state.store.db.clone(),
        Arc::new(HubEventBroadcaster(state.hub.clone())),
    );
    InstanceGraphAppService::new(uow, Arc::new(SystemClock))
}

pub struct StoreTemplateGateway {
    pub store: Store,
}

impl TemplateGateway for StoreTemplateGateway {
    fn create_template(&self, input: TemplateInput) -> BoxFuture<'_, serde_json::Value> {
        let store = self.store.clone();
        Box::pin(async move { store.create_template(input).await.map_err(app_err_from_rpc) })
    }
    fn save_draft(&self, input: TemplateInput) -> BoxFuture<'_, serde_json::Value> {
        let store = self.store.clone();
        Box::pin(async move {
            store
                .save_template_draft(input)
                .await
                .map_err(app_err_from_rpc)
        })
    }
    fn publish_template(&self, input: TemplateInput) -> BoxFuture<'_, serde_json::Value> {
        let store = self.store.clone();
        Box::pin(async move {
            store
                .publish_template(input)
                .await
                .map_err(app_err_from_rpc)
        })
    }
    fn rollback_template(&self, input: TemplateInput) -> BoxFuture<'_, serde_json::Value> {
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

fn app_err_from_rpc(e: crate::types::RpcError) -> AppError {
    AppError::Wire {
        code: e.code,
        domain_code: e.domain_code,
        message: e.message,
        retryable: e.retryable,
        http_status: e.http_status,
        details: e.details.map(|v| *v),
    }
}

pub fn template_app_service(state: &AppState) -> TemplateAppService {
    TemplateAppService::new(Arc::new(StoreTemplateGateway {
        store: state.store.clone(),
    }))
}
