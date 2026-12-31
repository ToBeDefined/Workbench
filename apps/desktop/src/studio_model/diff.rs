//! Thin desktop diff adapter over `workstation_domain::planner` with Chinese UI labels.

use super::StudioNodeSpec;
use std::collections::HashMap;
use workstation_domain::planner::{
    ModifiedNodeDiff, changed_node_fields, diff_workflow_nodes,
    exec_params_changed as domain_exec_params_changed,
};

pub type ModifiedNodeInfo = ModifiedNodeDiff;

pub fn changed_fields(a: &StudioNodeSpec, b: &StudioNodeSpec) -> Vec<String> {
    let mut fields = changed_node_fields(&a.to_domain(), &b.to_domain());
    reconcile_raw_mobile_field(&mut fields, a, b);
    fields
}

pub fn exec_params_changed(a: &StudioNodeSpec, b: &StudioNodeSpec) -> bool {
    domain_exec_params_changed(&a.to_domain(), &b.to_domain()) || a.mobile != b.mobile
}

fn reconcile_raw_mobile_field(fields: &mut Vec<String>, a: &StudioNodeSpec, b: &StudioNodeSpec) {
    let raw_changed = a.mobile != b.mobile;
    let has_mobile = fields.iter().any(|f| f == "mobile");
    if raw_changed && !has_mobile {
        fields.push("mobile".to_string());
    } else if !raw_changed && has_mobile {
        fields.retain(|f| f != "mobile");
    }
}

pub fn field_label_zh(f: &str) -> &'static str {
    match f {
        "title" => "标题",
        "kind" => "类型",
        "goal" => "目标/说明",
        "cwd" => "工作目录",
        "driverKind" => "驱动 Harness",
        "isolationMode" => "隔离模式",
        "verifyCommands" => "验收命令",
        "command" => "执行命令",
        "mobile" => "移动端参数",
        "optional" => "可选标记",
        "timeoutSec" => "超时时间",
        "autonomyProfile" => "自治档位",
        "protectedPaths" => "保护文件",
        "locked" => "锚点锁定",
        "notes" => "备注要点",
        "autoRetry" => "自动重试",
        "onFailure" => "失败策略",
        "dependsOn" => "前置依赖",
        _ => "配置",
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct StudioDiff {
    pub added_nodes: Vec<String>,
    pub removed_nodes: Vec<String>,
    pub modified: Vec<ModifiedNodeInfo>,
    pub added_edges: Vec<String>,
    pub removed_edges: Vec<String>,
}

impl StudioDiff {
    pub fn is_empty(&self) -> bool {
        self.added_nodes.is_empty()
            && self.removed_nodes.is_empty()
            && self.modified.is_empty()
            && self.added_edges.is_empty()
            && self.removed_edges.is_empty()
    }

    pub fn summary_text(&self) -> String {
        if self.is_empty() {
            return "与基准图一致（无拓扑或参数变化）".to_string();
        }
        let mut parts = Vec::new();
        if !self.added_nodes.is_empty() {
            parts.push(format!("新增 {} 节点", self.added_nodes.len()));
        }
        if !self.removed_nodes.is_empty() {
            parts.push(format!("移除 {} 节点", self.removed_nodes.len()));
        }
        if !self.modified.is_empty() {
            parts.push(format!("修改 {} 节点", self.modified.len()));
        }
        if !self.added_edges.is_empty() || !self.removed_edges.is_empty() {
            parts.push(format!(
                "连线 +{}/-{}",
                self.added_edges.len(),
                self.removed_edges.len()
            ));
        }
        parts.join(" · ")
    }

    pub fn detail_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for id in &self.added_nodes {
            lines.push(format!("+ 新增节点 {}", id));
        }
        for id in &self.removed_nodes {
            lines.push(format!("− 移除节点 {}", id));
        }
        for m in &self.modified {
            let labels: Vec<&str> = m.fields.iter().map(|f| field_label_zh(f)).collect();
            lines.push(format!("~ {}（{}）：{}", m.title, m.id, labels.join("、")));
        }
        for e in &self.added_edges {
            lines.push(format!("+ 连线 {}", e.replace("->", " → ")));
        }
        for e in &self.removed_edges {
            lines.push(format!("− 连线 {}", e.replace("->", " → ")));
        }
        if lines.is_empty() {
            lines.push("无差异".to_string());
        }
        lines
    }
}

pub fn compute_local_diff(
    base_nodes: &[StudioNodeSpec],
    target_nodes: &[StudioNodeSpec],
) -> StudioDiff {
    let base_domain: Vec<_> = base_nodes.iter().map(StudioNodeSpec::to_domain).collect();
    let target_domain: Vec<_> = target_nodes.iter().map(StudioNodeSpec::to_domain).collect();
    let mut diff = diff_workflow_nodes(&base_domain, &target_domain);

    let base_map: HashMap<&str, &StudioNodeSpec> =
        base_nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    for t in target_nodes {
        if let Some(b) = base_map.get(t.id.as_str()) {
            let raw_mobile_diff = b.mobile != t.mobile;
            if let Some(entry) = diff.modified_nodes.iter_mut().find(|m| m.id == t.id) {
                reconcile_raw_mobile_field(&mut entry.fields, b, t);
            } else if raw_mobile_diff {
                diff.modified_nodes.push(ModifiedNodeDiff {
                    id: t.id.clone(),
                    title: t.title.clone(),
                    fields: vec!["mobile".to_string()],
                });
            }
        }
    }
    diff.modified_nodes.retain(|m| !m.fields.is_empty());

    StudioDiff {
        added_nodes: diff.added_nodes,
        removed_nodes: diff.removed_nodes,
        modified: diff.modified_nodes,
        added_edges: diff.added_edges,
        removed_edges: diff.removed_edges,
    }
}
