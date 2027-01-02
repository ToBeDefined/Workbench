use crate::model::DocSnapshot;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
pub use workstation_domain::dedup_strings;
use workstation_domain::{DagNode, DagNodeMut, MobileVerifySpec, WorkflowNodeSpec};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StudioNodeSpec {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub driver_kind: Option<String>,
    #[serde(default)]
    pub isolation_mode: Option<String>,
    #[serde(default)]
    pub verify_commands: Vec<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub mobile: Option<Value>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub optional: Option<bool>,
    #[serde(default)]
    pub timeout_sec: Option<u64>,
    #[serde(default)]
    pub autonomy_profile: Option<String>,
    #[serde(default)]
    pub protected_paths: Vec<String>,
    #[serde(default)]
    pub locked: Option<bool>,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub auto_retry: Option<u32>,
    #[serde(default)]
    pub on_failure: Option<String>,
}

impl StudioNodeSpec {
    pub fn to_domain(&self) -> WorkflowNodeSpec {
        let mobile = self.mobile.as_ref().and_then(parse_mobile_spec);
        WorkflowNodeSpec {
            id: self.id.clone(),
            title: self.title.clone(),
            kind: self.kind.clone(),
            goal: self.goal.clone(),
            cwd: self.cwd.clone(),
            driver_kind: self.driver_kind.clone(),
            isolation_mode: self.isolation_mode.clone(),
            verify_commands: self.verify_commands.clone(),
            command: self.command.clone(),
            mobile,
            depends_on: self.depends_on.clone(),
            optional: self.optional,
            timeout_sec: self.timeout_sec,
            autonomy_profile: self.autonomy_profile.clone(),
            protected_paths: self.protected_paths.clone(),
            locked: self.locked,
            origin: self.origin.clone(),
            notes: self.notes.clone(),
            auto_retry: self.auto_retry,
            on_failure: self.on_failure.clone(),
        }
    }

    pub fn is_optional(&self) -> bool {
        self.optional.unwrap_or(false)
    }

    pub fn is_locked_flag(&self) -> bool {
        self.locked.unwrap_or(false)
    }

    pub fn effective_auto_retry(&self) -> u32 {
        self.auto_retry.unwrap_or(0)
    }

    pub fn effective_on_failure(&self) -> &str {
        self.on_failure
            .as_deref()
            .unwrap_or(if self.is_optional() { "skip" } else { "gate" })
    }

    pub fn effective_timeout_sec(&self) -> u64 {
        self.timeout_sec
            .unwrap_or(workstation_domain::DEFAULT_NODE_TIMEOUT_SEC)
    }
}

fn parse_mobile_spec(v: &Value) -> Option<MobileVerifySpec> {
    if let Ok(ms) = serde_json::from_value::<MobileVerifySpec>(v.clone()) {
        return Some(ms);
    }
    if let Some(obj) = v.as_object() {
        let mut fallback = obj.clone();
        fallback
            .entry("platform".to_string())
            .or_insert_with(|| json!("ios"));
        return serde_json::from_value::<MobileVerifySpec>(Value::Object(fallback)).ok();
    }
    None
}

impl DagNode for StudioNodeSpec {
    fn id(&self) -> &str {
        &self.id
    }

    fn depends_on(&self) -> &[String] {
        &self.depends_on
    }

    fn is_locked(&self) -> bool {
        self.is_locked_flag()
    }
}

impl DagNodeMut for StudioNodeSpec {
    fn id_mut(&mut self) -> &mut String {
        &mut self.id
    }

    fn depends_on_mut(&mut self) -> &mut Vec<String> {
        &mut self.depends_on
    }
}

pub fn to_domain_node(n: &StudioNodeSpec) -> WorkflowNodeSpec {
    WorkflowNodeSpec {
        id: n.id.clone(),
        title: n.title.clone(),
        kind: n.kind.clone(),
        goal: n.goal.clone(),
        cwd: n.cwd.clone(),
        driver_kind: n.driver_kind.clone(),
        isolation_mode: n.isolation_mode.clone(),
        verify_commands: n.verify_commands.clone(),
        command: n.command.clone(),
        mobile: n
            .mobile
            .clone()
            .and_then(|v| serde_json::from_value(v).ok()),
        depends_on: n.depends_on.clone(),
        optional: n.optional,
        timeout_sec: n.timeout_sec,
        autonomy_profile: n.autonomy_profile.clone(),
        protected_paths: n.protected_paths.clone(),
        locked: n.locked,
        origin: n.origin.clone(),
        notes: n.notes.clone(),
        auto_retry: n.auto_retry,
        on_failure: n.on_failure.clone(),
    }
}

pub fn clean_json_nulls(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, val) in map {
                if !val.is_null() {
                    out.insert(k.clone(), clean_json_nulls(val));
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(clean_json_nulls).collect()),
        other => other.clone(),
    }
}

pub fn from_domain_node(n: &WorkflowNodeSpec) -> StudioNodeSpec {
    StudioNodeSpec {
        id: n.id.clone(),
        title: n.title.clone(),
        kind: n.kind.clone(),
        goal: n.goal.clone(),
        cwd: n.cwd.clone(),
        driver_kind: n.driver_kind.clone(),
        isolation_mode: n.isolation_mode.clone(),
        verify_commands: n.verify_commands.clone(),
        command: n.command.clone(),
        mobile: n
            .mobile
            .as_ref()
            .and_then(|mv| serde_json::to_value(mv).ok())
            .map(|v| clean_json_nulls(&v)),
        depends_on: n.depends_on.clone(),
        optional: n.optional,
        timeout_sec: n.timeout_sec,
        autonomy_profile: n.autonomy_profile.clone(),
        protected_paths: n.protected_paths.clone(),
        locked: n.locked,
        origin: n.origin.clone(),
        notes: n.notes.clone(),
        auto_retry: n.auto_retry,
        on_failure: n.on_failure.clone(),
    }
}

pub fn studio_nodes_vec(snap: &DocSnapshot) -> Vec<StudioNodeSpec> {
    snap.nodes.iter().map(from_domain_node).collect()
}

pub fn snapshot_from_parts(
    nodes: &[StudioNodeSpec],
    name: &str,
    positions: &std::collections::HashMap<String, (f64, f64)>,
    mp_str: &str,
) -> DocSnapshot {
    DocSnapshot {
        nodes: nodes.iter().map(to_domain_node).collect(),
        positions: positions.clone(),
        name: name.to_string(),
        max_parallel: mp_str.trim().parse::<usize>().ok().or(Some(3)),
        graph_version: 1,
        updated_at: 0,
    }
}

pub fn spec_value_from_snapshot(snap: &DocSnapshot, fallback_name: &str) -> Value {
    let mp = snap.max_parallel.unwrap_or(3).clamp(1, 16);
    let name = if snap.name.trim().is_empty() {
        fallback_name.to_string()
    } else {
        snap.name.clone()
    };
    let mut clean_nodes: Vec<StudioNodeSpec> = studio_nodes_vec(snap)
        .into_iter()
        .map(|mut n| {
            n.id = n.id.trim().to_string();
            n.depends_on = dedup_strings(&n.depends_on);
            if n.kind == "gate" {
                n.auto_retry = Some(0);
            }
            n
        })
        .collect();
    clean_nodes.shrink_to_fit();
    json!({
        "name": name,
        "maxParallel": mp,
        "graphVersion": snap.graph_version.max(1),
        "nodes": clean_nodes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn clean_json_nulls_strips_nested_object_nulls_and_preserves_values() {
        let input = json!({
            "platform": "ios",
            "appPath": null,
            "nested": {
                "keep": 42,
                "drop": null,
                "arr": [
                    { "a": 1, "b": null },
                    "ok"
                ]
            }
        });
        let cleaned = clean_json_nulls(&input);
        assert_eq!(
            cleaned,
            json!({
                "platform": "ios",
                "nested": {
                    "keep": 42,
                    "arr": [
                        { "a": 1 },
                        "ok"
                    ]
                }
            })
        );
    }

    #[test]
    fn domain_node_roundtrip_preserves_fields_and_cleans_mobile_nulls() {
        let studio = StudioNodeSpec {
            id: "mobile_check".into(),
            title: "Mobile Check".into(),
            kind: "mobile".into(),
            goal: Some("Verify checkout".into()),
            cwd: Some("/tmp/app".into()),
            driver_kind: Some("omp-rpc".into()),
            isolation_mode: Some("worktree".into()),
            verify_commands: vec!["cargo test".into()],
            command: None,
            mobile: Some(json!({
                "platform": "ios",
                "steps": []
            })),
            depends_on: vec!["build".into()],
            optional: Some(true),
            timeout_sec: Some(1200),
            autonomy_profile: Some("A2".into()),
            protected_paths: vec!["Cargo.lock".into()],
            locked: Some(true),
            origin: Some("user".into()),
            notes: Some("critical".into()),
            auto_retry: Some(2),
            on_failure: Some("skip".into()),
        };

        let domain = to_domain_node(&studio);
        assert_eq!(domain.id, "mobile_check");
        assert!(domain.mobile.is_some());

        let roundtrip = from_domain_node(&domain);
        assert_eq!(roundtrip.id, studio.id);
        assert_eq!(roundtrip.title, studio.title);
        assert_eq!(roundtrip.kind, studio.kind);
        assert_eq!(roundtrip.goal, studio.goal);
        assert_eq!(roundtrip.verify_commands, studio.verify_commands);
        assert_eq!(roundtrip.depends_on, studio.depends_on);
        assert_eq!(roundtrip.locked, Some(true));
        let mob = roundtrip.mobile.expect("mobile payload should serialize");
        let mob_obj = mob.as_object().expect("mobile should be object");
        assert!(!mob_obj.values().any(Value::is_null));
    }

    #[test]
    fn spec_value_from_snapshot_normalizes_name_parallelism_gate_retry_and_deps() {
        let mut gate = to_domain_node(&StudioNodeSpec {
            id: "  gate_1  ".into(),
            title: "Approve".into(),
            kind: "gate".into(),
            depends_on: vec![" build ".into(), "".into(), "build".into(), "lint".into()],
            auto_retry: Some(3),
            ..Default::default()
        });
        gate.command = None;

        let snap = DocSnapshot {
            nodes: vec![gate],
            positions: HashMap::new(),
            name: "   ".into(),
            max_parallel: Some(99),
            graph_version: 0,
            updated_at: 10,
        };

        let val = spec_value_from_snapshot(&snap, "Fallback Workflow");
        assert_eq!(val["name"], "Fallback Workflow");
        assert_eq!(val["maxParallel"], 16);
        assert_eq!(val["graphVersion"], 1);
        let nodes = val["nodes"].as_array().expect("nodes array");
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0]["id"], "gate_1");
        assert_eq!(nodes[0]["dependsOn"], json!(["build", "lint"]));
        assert_eq!(nodes[0]["autoRetry"], 0);
    }

    #[test]
    fn spec_value_from_snapshot_clamps_low_max_parallel_and_keeps_explicit_name() {
        let snap = DocSnapshot {
            nodes: vec![],
            positions: HashMap::new(),
            name: "Release Flow".into(),
            max_parallel: Some(0),
            graph_version: 5,
            updated_at: 20,
        };

        let val = spec_value_from_snapshot(&snap, "Ignored");
        assert_eq!(val["name"], "Release Flow");
        assert_eq!(val["maxParallel"], 1);
        assert_eq!(val["graphVersion"], 5);
    }

    #[test]
    fn snapshot_from_parts_parses_max_parallel_and_defaults_invalid_input() {
        let nodes = vec![StudioNodeSpec {
            id: "n1".into(),
            title: "Build".into(),
            kind: "command".into(),
            ..Default::default()
        }];
        let mut positions = HashMap::new();
        positions.insert("n1".into(), (120.0, 64.0));

        let snap = snapshot_from_parts(&nodes, "CI Flow", &positions, " 6 ");
        assert_eq!(snap.nodes.len(), 1);
        assert_eq!(snap.nodes[0].id, "n1");
        assert_eq!(snap.positions.get("n1"), Some(&(120.0, 64.0)));
        assert_eq!(snap.name, "CI Flow");
        assert_eq!(snap.max_parallel, Some(6));
        assert_eq!(snap.graph_version, 1);
        assert_eq!(snap.updated_at, 0);

        let fallback = snapshot_from_parts(&nodes, "Fallback", &positions, "invalid");
        assert_eq!(fallback.max_parallel, Some(3));
    }

    #[test]
    fn effective_timeout_sec_matches_domain_default_for_all_node_kinds() {
        for kind in ["agent", "command", "mobile", "gate"] {
            let studio = StudioNodeSpec {
                id: format!("n_{kind}"),
                title: kind.into(),
                kind: kind.into(),
                timeout_sec: None,
                ..Default::default()
            };
            assert_eq!(
                studio.effective_timeout_sec(),
                workstation_domain::DEFAULT_NODE_TIMEOUT_SEC
            );
            assert_eq!(
                studio.effective_timeout_sec(),
                studio.to_domain().effective_timeout_sec()
            );
        }
    }
}
