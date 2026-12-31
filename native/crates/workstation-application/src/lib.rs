pub mod error;
pub mod policy;
pub mod ports;
pub mod services;
#[cfg(test)]
pub(crate) mod test_support;

pub use error::AppError;
pub use policy::{ActorContext, ActorKind, GraphMutationPolicy};
pub use ports::{
    BoxFuture, Clock, EngineControlPort, EventBroadcaster, GraphVersionInsert,
    IdempotencyRepository, OutboxEvent, TaskHeader, TemplateGateway, UnitOfWork, UnitOfWorkFn,
    UnitOfWorkTx,
};
pub use services::{
    ApplyGraphOutcome, DiffGraphQuery, InstanceGraphAppService, TemplateAppService,
};
