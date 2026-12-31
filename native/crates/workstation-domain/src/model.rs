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
        self.timeout_sec
            .unwrap_or(if self.kind == "agent" { 2700 } else { 900 })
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
