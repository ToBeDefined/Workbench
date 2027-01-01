pub mod driver_policy;
pub mod error;
pub mod mobile_policy;
pub mod policy;
pub mod ports;
pub mod security_policy;
pub mod services;
pub mod supervisor_policy;
#[cfg(test)]
pub(crate) mod test_support;
pub mod workflow_policy;

pub use driver_policy::{
    ALLOWED_ACP_BINARIES, DriverPolicyError, extract_assistant_text, has_sensitive_dir_component,
    is_allowlisted_driver_kind, sanitize_driver_env, validate_driver_binary_policy,
    validate_relative_subpath,
};
pub use error::AppError;
pub use mobile_policy::validate_mobile_spec;
pub use policy::{
    ActorContext, ActorKind, GraphMutationPolicy, PolicyDecision, action_digest, autonomy_rank,
    canonical_json, classify_analysis, evaluate_shell, evaluate_shell_with_analysis,
    evaluate_shell_with_rules, extract_rule_specs_from_command, gate_choices_for,
    invocation_matches_rule, matches_persistent_allowlist, parse_command_prefix_rule, risk_rank,
    sha256_hex, validate_policy_rule_spec, validate_pool_reset_command,
};
pub use ports::{
    AuthRepository, BoxFuture, CheckpointRepository, Clock, CommandOutcome, EngineControlPort,
    EventBroadcaster, EventRepository, GateRepository, GraphVersionInsert, IdempotencyRepository,
    LeaseRepository, MaintenanceRepository, MetaRepository, MobileClock, MobileCommandRunner,
    MobileDeviceLeaseStore, MobileEnv, MobileRunPersistence, MobileShellRunner, MobileStore,
    MobileToolBins, OutboxEvent, PolicyRuleRepository, PortFuture, TaskHeader, TaskRepository,
    TemplateGateway, TemplateRepository, ToolRawOutput, ToolTextOutput, UnitOfWork, UnitOfWorkFn,
    UnitOfWorkTx, WorkflowRepository,
};
pub use security_policy::{
    PolicyViolation, authorize_gate_resolution, check_writable_setting_key,
    is_readable_setting_key, is_writable_setting_key, validate_gate_resolution_input,
};
pub use services::{
    ApplyGraphOutcome, DiffGraphQuery, InstanceGraphAppService, TemplateAppService,
};
