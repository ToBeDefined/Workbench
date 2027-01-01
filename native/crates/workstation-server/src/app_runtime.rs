use crate::AppState;
use crate::hub::Hub;
use std::sync::Arc;
use workstation_application::{EventBroadcaster, InstanceGraphAppService, TemplateAppService};
use workstation_infrastructure::{SqliteTemplateRepo, SqliteUnitOfWork, SystemClock};
use workstation_protocol::EventEnvelope;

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

pub fn template_app_service(state: &AppState) -> TemplateAppService {
    TemplateAppService::new(SqliteTemplateRepo::new(state.store.db.clone()))
}
