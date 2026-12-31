use super::StudioRuntimeRow;
use crate::studio_model as m;
use crate::types::WorkflowNode;
use serde_json::Value;

pub fn parse_tags_text(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in text.split([',', '，', '\n']) {
        let t = part.trim();
        if !t.is_empty() && !out.iter().any(|x| x == t) && out.len() < 12 {
            out.push(t.to_string());
        }
    }
    out
}

pub fn spec_nodes_from_value(spec: &Option<Value>) -> Vec<m::StudioNodeSpec> {
    spec.as_ref()
        .and_then(|s| s.get("nodes"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| serde_json::from_value::<m::StudioNodeSpec>(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

pub fn spec_name_from_value(spec: &Option<Value>, fallback: &str) -> String {
    spec.as_ref()
        .and_then(|s| s.get("name"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback)
        .to_string()
}

pub fn spec_max_parallel_str(spec: &Option<Value>, fallback: &str) -> String {
    spec.as_ref()
        .and_then(|s| s.get("maxParallel"))
        .and_then(Value::as_i64)
        .map(|v| v.to_string())
        .unwrap_or_else(|| fallback.to_string())
}

pub fn parse_spec_nodes_from_spec_json(
    spec_val: &Value,
) -> (Vec<m::StudioNodeSpec>, String, String) {
    let nodes: Vec<m::StudioNodeSpec> = spec_val
        .get("nodes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| serde_json::from_value::<m::StudioNodeSpec>(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default();
    let name = spec_val
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("工作流")
        .to_string();
    let mp = spec_val
        .get("maxParallel")
        .and_then(Value::as_i64)
        .unwrap_or(3)
        .to_string();
    (nodes, name, mp)
}

pub(super) fn runtime_row_from_wf_node(n: &WorkflowNode) -> StudioRuntimeRow {
    StudioRuntimeRow {
        status: n.status.clone(),
        attempt: n.attempt,
        summary: n.summary.clone(),
        child_task_id: n.child_task_id.clone().unwrap_or_default(),
        child_status: n.child_status.clone(),
        child_open_gates: n.child_open_gates,
        blocked_by_child_gate: n.blocked_by_child_gate,
    }
}

pub(super) fn wf_nodes_to_studio_nodes(wn: &[WorkflowNode]) -> Vec<m::StudioNodeSpec> {
    wn.iter()
        .map(m::StudioNodeSpec::from_workflow_node)
        .collect()
}
