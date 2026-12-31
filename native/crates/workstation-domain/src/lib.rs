pub mod error;
pub mod graph;
pub mod merge3;
pub mod model;
pub mod patch;
pub mod planner;
pub mod task_status;

pub use error::{DomainError, DomainIssue};
pub use graph::{
    downstream_closure, topo_layers, valid_node_id, valid_node_kind, validate_dag,
    validate_dag_domain,
};
pub use merge3::{
    merge3_nodes, merge3_nodes_with_resolutions, merge3_positions, merge3_specs,
    merge3_specs_with_resolutions, Merge3Outcome, Merge3SpecOutcome, MergeConflict,
    MergeConflictKind, MergeResolution,
};
pub use model::{
    builtin_workflow, builtin_workflow_with_verify, default_graph_version, GraphOp, MobileStep,
    MobileVerifySpec, WorkflowNodeSpec, WorkflowSpec,
};
pub use patch::{double_option, FieldPatch};
pub use task_status::{
    can_mark_workflow_done, derive_workflow_status, LifecycleIntent, NodeRunState, TaskStatus,
    WorkflowFacts,
};

pub use planner::diff_workflow_specs;
