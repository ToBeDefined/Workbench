pub mod error;
pub mod graph;
pub mod merge3;
pub mod model;
pub mod patch;
pub mod planner;
pub mod task_status;
pub mod validate;

pub use error::{DomainError, DomainIssue};
pub use graph::{
    DagNode, DagNodeMut, connect_nodes, connected_component_count, dedup_strings, disconnect_nodes,
    downstream_closure, downstream_closure_nodes, leaf_ids, node_exists, norm_opt, pos_of_node,
    reachable_upstream_from, remove_node_and_bypass, rename_node, topo_layers, topo_layers_nodes,
    valid_node_id, valid_node_kind, validate_dag, validate_dag_domain,
};
pub use merge3::{
    Merge3Outcome, Merge3SpecOutcome, MergeConflict, MergeConflictKind, MergeResolution,
    merge3_nodes, merge3_nodes_with_resolutions, merge3_positions, merge3_specs,
    merge3_specs_with_resolutions,
};
pub use model::{
    DEFAULT_NODE_TIMEOUT_SEC, GraphOp, MobileStep, MobileVerifySpec, WorkflowNodeSpec,
    WorkflowSpec, builtin_workflow, builtin_workflow_with_verify, default_graph_version,
};
pub use patch::{FieldPatch, double_option};
pub use planner::{
    ModifiedNodeDiff, NodePatch, WorkflowSpecDiff, changed_node_fields, diff_workflow_nodes,
    diff_workflow_specs, exec_params_changed,
};
pub use task_status::{
    LifecycleIntent, NodeRunState, SingleTaskFacts, TaskStatus, TaskStatusFacts, WorkflowFacts,
    can_mark_workflow_done, can_transition_task_status, derive_single_task_status,
    derive_task_status, derive_workflow_status, validate_task_status_transition,
};
pub use validate::{
    PreflightContext, PreflightIssue, PreflightReport, PreflightStats, preflight_validate_nodes,
    preflight_validate_spec, resolve_cwd_lexical,
};
