use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MobileStep {
    pub action: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub end_x: Option<f64>,
    #[serde(default)]
    pub end_y: Option<f64>,
    #[serde(default)]
    pub ms: Option<u64>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub optional: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MobileVerifySpec {
    pub platform: String,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub avd_name: Option<String>,
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub scheme: Option<String>,
    #[serde(default)]
    pub bundle_id: Option<String>,
    #[serde(default)]
    pub package_name: Option<String>,
    #[serde(default)]
    pub activity: Option<String>,
    #[serde(default)]
    pub app_path: Option<String>,
    #[serde(default)]
    pub apk_path: Option<String>,
    #[serde(default)]
    pub build_command: Option<String>,
    #[serde(default)]
    pub skip_build: Option<bool>,
    #[serde(default)]
    pub skip_install: Option<bool>,
    #[serde(default)]
    pub skip_launch: Option<bool>,
    #[serde(default)]
    pub shutdown_after: Option<bool>,
    #[serde(default)]
    pub lease_wait_ms: Option<u64>,
    #[serde(default)]
    pub steps: Vec<MobileStep>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowNodeSpec {
    pub id: String,
    pub title: String,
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
    pub mobile: Option<MobileVerifySpec>,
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

pub const DEFAULT_NODE_TIMEOUT_SEC: u64 = 45 * 60;

impl WorkflowNodeSpec {
    pub fn is_optional(&self) -> bool {
        self.optional.unwrap_or(false)
    }

    pub fn is_locked(&self) -> bool {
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
        self.timeout_sec.unwrap_or(DEFAULT_NODE_TIMEOUT_SEC)
    }
}

pub fn default_graph_version() -> i64 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowSpec {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub max_parallel: Option<usize>,
    #[serde(default = "default_graph_version")]
    pub graph_version: i64,
    pub nodes: Vec<WorkflowNodeSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op")]
pub enum GraphOp {
    #[serde(rename = "addNode", rename_all = "camelCase")]
    AddNode {
        node: Box<WorkflowNodeSpec>,
        #[serde(default)]
        insert_after: Vec<String>,
        #[serde(default)]
        before: Vec<String>,
    },
    #[serde(rename = "removeNode", rename_all = "camelCase")]
    RemoveNode {
        node_id: String,
        #[serde(default)]
        rewire: Option<String>,
        #[serde(default)]
        force: Option<bool>,
    },
    #[serde(rename = "updateNode", rename_all = "camelCase")]
    UpdateNode {
        node_id: String,
        patch: serde_json::Value,
        #[serde(default)]
        reset_to_pending: Option<bool>,
    },
    #[serde(rename = "setDependencies", rename_all = "camelCase")]
    SetDependencies {
        node_id: String,
        depends_on: Vec<String>,
    },
    #[serde(rename = "retryNode", rename_all = "camelCase")]
    RetryNode {
        node_id: String,
        #[serde(default)]
        include_downstream: Option<bool>,
    },
    #[serde(rename = "cancelNode", rename_all = "camelCase")]
    CancelNode {
        node_id: String,
        #[serde(default)]
        remove: Option<bool>,
    },
    #[serde(rename = "setMaxParallel", rename_all = "camelCase")]
    SetMaxParallel { max_parallel: usize },
}

pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let out: String = s.chars().take(max_chars).collect();
    format!("{}…", out)
}

pub fn builtin_workflow(goal: &str, _cwd: &str, mobile: Option<MobileVerifySpec>) -> WorkflowSpec {
    builtin_workflow_with_verify(goal, mobile, &[])
}

pub fn builtin_workflow_with_verify(
    goal: &str,
    mobile: Option<MobileVerifySpec>,
    verify_commands: &[String],
) -> WorkflowSpec {
    let mut nodes = vec![WorkflowNodeSpec {
        id: "impl".into(),
        title: "理解与代码实现（含单元自修复）".into(),
        kind: "agent".into(),
        goal: Some(goal.to_string()),
        cwd: None,
        driver_kind: None,
        isolation_mode: None,
        verify_commands: Vec::new(),
        command: None,
        mobile: None,
        depends_on: Vec::new(),
        optional: None,
        timeout_sec: Some(45 * 60),
        autonomy_profile: None,
        protected_paths: Vec::new(),
        locked: None,
        origin: Some("builtin".into()),
        notes: None,
        auto_retry: None,
        on_failure: None,
    }];
    if let Some(mut ms) = mobile {
        if ms.platform.trim().is_empty() {
            ms.platform = "ios".into();
        }
        nodes.push(WorkflowNodeSpec {
            id: "mobile_verify".into(),
            title: "移动端构建安装与 UI 自动化验收".into(),
            kind: "mobile".into(),
            goal: None,
            cwd: None,
            driver_kind: None,
            isolation_mode: None,
            verify_commands: verify_commands.to_vec(),
            command: None,
            mobile: Some(ms),
            depends_on: vec!["impl".into()],
            optional: None,
            timeout_sec: Some(30 * 60),
            autonomy_profile: None,
            protected_paths: Vec::new(),
            locked: None,
            origin: Some("builtin".into()),
            notes: None,
            auto_retry: Some(1),
            on_failure: None,
        });
    } else {
        nodes.push(WorkflowNodeSpec {
            id: "check".into(),
            title: "独立命令复验".into(),
            kind: "command".into(),
            goal: None,
            cwd: None,
            driver_kind: None,
            isolation_mode: None,
            verify_commands: verify_commands.to_vec(),
            command: None,
            mobile: None,
            depends_on: vec!["impl".into()],
            optional: None,
            timeout_sec: Some(15 * 60),
            autonomy_profile: None,
            protected_paths: Vec::new(),
            locked: None,
            origin: Some("builtin".into()),
            notes: None,
            auto_retry: None,
            on_failure: None,
        });
    }
    WorkflowSpec {
        name: Some("内置双阶段交付工作流".into()),
        max_parallel: Some(3),
        graph_version: 1,
        nodes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn truncate_chars_handles_ascii_zero_exact_and_utf8_boundaries() {
        assert_eq!(truncate_chars("", 0), "");
        assert_eq!(truncate_chars("abc", 0), "…");
        assert_eq!(truncate_chars("abc", 3), "abc");
        assert_eq!(truncate_chars("abc", 5), "abc");
        assert_eq!(truncate_chars("abcdef", 3), "abc…");

        // Multi-byte CJK characters.
        assert_eq!(truncate_chars("你好世界", 4), "你好世界");
        assert_eq!(truncate_chars("你好世界", 2), "你好…");
        assert_eq!(truncate_chars("你好世界", 0), "…");

        // 4-byte emoji scalar values and mixed UTF-8.
        assert_eq!(truncate_chars("🚀🎉🔥", 3), "🚀🎉🔥");
        assert_eq!(truncate_chars("🚀🎉🔥", 2), "🚀🎉…");
        assert_eq!(truncate_chars("a中🚀b", 3), "a中🚀…");
    }

    #[test]
    fn default_graph_version_and_workflow_spec_serde_default() {
        assert_eq!(default_graph_version(), 1);

        let parsed: WorkflowSpec = serde_json::from_value(json!({
            "nodes": [{ "id": "impl", "title": "Impl", "kind": "agent" }]
        }))
        .unwrap();
        assert_eq!(parsed.graph_version, 1);
        assert_eq!(parsed.name, None);
        assert_eq!(parsed.max_parallel, None);
        assert_eq!(parsed.nodes.len(), 1);

        let explicit: WorkflowSpec = serde_json::from_value(json!({
            "name": "Custom",
            "maxParallel": 4,
            "graphVersion": 7,
            "nodes": [{ "id": "impl", "title": "Impl", "kind": "agent" }]
        }))
        .unwrap();
        assert_eq!(explicit.graph_version, 7);
        assert_eq!(explicit.max_parallel, Some(4));
        assert_eq!(explicit.name.as_deref(), Some("Custom"));

        let round_trip: WorkflowSpec =
            serde_json::from_str(&serde_json::to_string(&explicit).unwrap()).unwrap();
        assert_eq!(round_trip, explicit);
    }

    #[test]
    fn builtin_workflow_command_branch_and_verify_commands() {
        let cmds = vec!["cargo test".to_string(), "cargo clippy".to_string()];
        let spec = builtin_workflow_with_verify("implement feature", None, &cmds);

        assert_eq!(spec.name.as_deref(), Some("内置双阶段交付工作流"));
        assert_eq!(spec.max_parallel, Some(3));
        assert_eq!(spec.graph_version, 1);
        assert_eq!(spec.nodes.len(), 2);

        let impl_node = &spec.nodes[0];
        assert_eq!(impl_node.id, "impl");
        assert_eq!(impl_node.kind, "agent");
        assert_eq!(impl_node.goal.as_deref(), Some("implement feature"));
        assert!(impl_node.depends_on.is_empty());
        assert_eq!(impl_node.timeout_sec, Some(45 * 60));
        assert_eq!(impl_node.origin.as_deref(), Some("builtin"));

        let check_node = &spec.nodes[1];
        assert_eq!(check_node.id, "check");
        assert_eq!(check_node.kind, "command");
        assert_eq!(check_node.depends_on, vec!["impl".to_string()]);
        assert_eq!(check_node.verify_commands, cmds);
        assert_eq!(check_node.timeout_sec, Some(15 * 60));
        assert_eq!(check_node.auto_retry, None);
        assert_eq!(check_node.mobile, None);
        assert_eq!(check_node.origin.as_deref(), Some("builtin"));

        let simple = builtin_workflow("ship it", "/ignored/cwd", None);
        assert_eq!(simple.nodes[0].goal.as_deref(), Some("ship it"));
        assert_eq!(simple.nodes[1].id, "check");
        assert!(simple.nodes[1].verify_commands.is_empty());
    }

    #[test]
    fn builtin_workflow_mobile_branch_and_empty_platform_default() {
        let cmds = vec!["xcodebuild test".to_string()];
        let android = MobileVerifySpec {
            platform: "android".into(),
            package_name: Some("com.example.app".into()),
            ..Default::default()
        };
        let spec = builtin_workflow_with_verify("build android", Some(android), &cmds);
        assert_eq!(spec.nodes.len(), 2);
        let mobile_node = &spec.nodes[1];
        assert_eq!(mobile_node.id, "mobile_verify");
        assert_eq!(mobile_node.kind, "mobile");
        assert_eq!(mobile_node.depends_on, vec!["impl".to_string()]);
        assert_eq!(mobile_node.verify_commands, cmds);
        assert_eq!(mobile_node.timeout_sec, Some(30 * 60));
        assert_eq!(mobile_node.auto_retry, Some(1));
        assert_eq!(
            mobile_node.mobile.as_ref().map(|m| m.platform.as_str()),
            Some("android")
        );

        for blank_platform in ["", "   "] {
            let blank = MobileVerifySpec {
                platform: blank_platform.into(),
                ..Default::default()
            };
            let defaulted = builtin_workflow("build ios", "/repo", Some(blank));
            assert_eq!(
                defaulted.nodes[1]
                    .mobile
                    .as_ref()
                    .map(|m| m.platform.as_str()),
                Some("ios")
            );
        }
    }

    #[test]
    fn mobile_and_graph_op_serde_round_trips() {
        let step = MobileStep {
            action: "tap".into(),
            label: Some("Submit".into()),
            text: None,
            x: Some(10.5),
            y: Some(20.5),
            end_x: None,
            end_y: None,
            ms: Some(100),
            timeout_ms: Some(3000),
            optional: Some(true),
        };
        let step_val = serde_json::to_value(&step).unwrap();
        assert_eq!(step_val["timeoutMs"], json!(3000));
        assert_eq!(
            serde_json::from_value::<MobileStep>(step_val).unwrap(),
            step
        );

        let ops = vec![
            GraphOp::RemoveNode {
                node_id: "n1".into(),
                rewire: Some("bypass".into()),
                force: Some(false),
            },
            GraphOp::UpdateNode {
                node_id: "n1".into(),
                patch: json!({ "title": "Updated" }),
                reset_to_pending: Some(true),
            },
            GraphOp::SetDependencies {
                node_id: "n2".into(),
                depends_on: vec!["n1".into()],
            },
            GraphOp::RetryNode {
                node_id: "n1".into(),
                include_downstream: Some(true),
            },
            GraphOp::CancelNode {
                node_id: "n1".into(),
                remove: Some(false),
            },
            GraphOp::SetMaxParallel { max_parallel: 6 },
        ];
        for op in ops {
            let encoded = serde_json::to_string(&op).unwrap();
            let decoded: GraphOp = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, op);
        }
    }
}
