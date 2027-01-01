pub mod domain_services;
pub mod driver_policy;
pub mod error;
pub mod policy;
pub mod ports;
pub mod security_policy;
pub mod services;
pub mod supervisor_policy;
#[cfg(test)]
pub(crate) mod test_support;
pub mod workflow_policy;

pub use domain_services::{
    GitOpsAppService, MobileVerifyAppService, SystemOpsAppService, TaskGateAppService,
    WorkflowAppService,
};
pub use driver_policy::{
    ALLOWED_ACP_BINARIES, DriverPolicyError, extract_assistant_text, has_sensitive_dir_component,
    is_allowlisted_driver_kind, sanitize_driver_env, validate_driver_binary_policy,
    validate_relative_subpath,
};
pub use error::AppError;
pub use policy::{ActorContext, ActorKind, GraphMutationPolicy};
pub use ports::{
    BackgroundJob, BackgroundJobPort, BoxFuture, Clock, EngineControlPort, EventBroadcaster,
    EventsHistoryQuery, GateInfo, GateResolveInput, GitOpsPort, GraphVersionInsert,
    IdempotencyRepository, MobileTaskContext, MobileVerifyExecRequest, MobileVerifyExecResult,
    MobileVerifyPort, MobileVerifyRequest, OutboxEvent, SystemOpsPort, TaskGatePort, TaskHeader,
    TemplateGateway, UnitOfWork, UnitOfWorkFn, UnitOfWorkTx, VerifyTaskInfo, WorkflowPort,
    WorkflowRollbackRequest,
};
pub use security_policy::{
    PolicyViolation, authorize_gate_resolution, check_writable_setting_key, event_visible_to_flags,
    is_readable_setting_key, is_writable_setting_key, reject_remote_driver_overrides,
    reject_remote_mobile_build_override, reject_remote_pool_reset_cmd,
    reject_remote_workflow_mutate_overrides, reject_remote_workflow_node_overrides,
    reject_remote_workflow_spec_overrides, validate_gate_resolution_input,
};
pub use services::{
    ApplyGraphOutcome, DiffGraphQuery, InstanceGraphAppService, TemplateAppService,
};
