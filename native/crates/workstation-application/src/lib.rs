pub mod error;
pub mod policy;
pub mod ports;
pub mod services;

pub use error::AppError;
pub use policy::{ActorContext, ActorKind, GraphMutationPolicy};
pub use ports::{
    BoxFuture, Clock, EngineControlPort, EventBroadcaster, IdempotencyRepository, OutboxEvent,
    TaskHeader, TemplateGateway, UnitOfWork, UnitOfWorkTx,
};
pub use services::{
    ApplyGraphOutcome, DiffGraphQuery, InstanceGraphAppService, TemplateAppService,
};
