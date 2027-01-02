use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyPrecheckError {
    NoInstanceLoaded,
    ValidationFailed { error_count: usize },
}

impl ApplyPrecheckError {
    pub fn notice_message(&self) -> String {
        match self {
            Self::NoInstanceLoaded => "请先加载一个工作流任务实例".to_string(),
            Self::ValidationFailed { error_count } => format!(
                "预检存在 {} 个错误，请先修复后再运行（也可点「仅保存图」）",
                error_count
            ),
        }
    }
}

pub fn check_apply_preconditions(
    instance_task_id: &str,
    start: bool,
    validation_ok: bool,
    error_count: usize,
) -> Result<(), ApplyPrecheckError> {
    if instance_task_id.is_empty() {
        return Err(ApplyPrecheckError::NoInstanceLoaded);
    }
    if start && !validation_ok {
        return Err(ApplyPrecheckError::ValidationFailed { error_count });
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyModifiedNode {
    pub id: String,
    pub exec_params_changed: bool,
    pub depends_on_changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ApplyImpactInput {
    pub removed_nodes: Vec<String>,
    pub removed_edges_count: usize,
    pub modified: Vec<ApplyModifiedNode>,
    pub locked_node_ids: HashSet<String>,
    pub runtime_statuses: HashMap<String, String>,
    pub diff_summary_text: String,
    pub diff_detail_lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyImpactAnalysis {
    pub running_impacted: Vec<String>,
    pub locked_removed: Vec<String>,
    pub done_modified: Vec<String>,
    pub needs_confirm: bool,
    pub summary_text: String,
}

pub fn analyze_apply_impact(input: &ApplyImpactInput) -> ApplyImpactAnalysis {
    let status_of_rt = |id: &str| -> &str {
        input
            .runtime_statuses
            .get(id)
            .map(String::as_str)
            .unwrap_or("pending")
    };

    let mut running_impacted: Vec<String> = Vec::new();
    let mut locked_removed: Vec<String> = Vec::new();
    let mut done_modified: Vec<String> = Vec::new();

    for rid in &input.removed_nodes {
        if status_of_rt(rid) == "running" {
            running_impacted.push(rid.clone());
        }
        if input.locked_node_ids.contains(rid) {
            locked_removed.push(rid.clone());
        }
    }
    for mnode in &input.modified {
        let st = status_of_rt(&mnode.id);
        if st == "running" && (mnode.exec_params_changed || mnode.depends_on_changed) {
            running_impacted.push(mnode.id.clone());
        }
        if mnode.exec_params_changed && matches!(st, "done" | "skipped") {
            done_modified.push(mnode.id.clone());
        }
    }

    let needs_confirm = !input.removed_nodes.is_empty()
        || !running_impacted.is_empty()
        || !locked_removed.is_empty()
        || !done_modified.is_empty()
        || input.removed_edges_count > 2;

    let mut lines = vec![format!("变更摘要：{}", input.diff_summary_text)];
    lines.extend(input.diff_detail_lines.iter().take(20).cloned());
    if !running_impacted.is_empty() {
        lines.push(format!(
            "\n⚠ 以下正在运行的节点将被取消并应用新状态：{}",
            running_impacted.join("、")
        ));
    }
    if !locked_removed.is_empty() {
        lines.push(format!(
            "\n⚠ 以下 locked 关键锚点将被移除：{}",
            locked_removed.join("、")
        ));
    }
    if !done_modified.is_empty() {
        lines.push(format!(
            "\n提示：以下已完成节点的执行参数有调整：{}（可在下方选择是否重跑）",
            done_modified.join("、")
        ));
    }

    ApplyImpactAnalysis {
        running_impacted,
        locked_removed,
        done_modified,
        needs_confirm,
        summary_text: lines.join("\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_apply_preconditions_guards_empty_task_and_start_validation() {
        assert_eq!(
            check_apply_preconditions("", true, true, 0),
            Err(ApplyPrecheckError::NoInstanceLoaded)
        );
        assert_eq!(
            ApplyPrecheckError::NoInstanceLoaded.notice_message(),
            "请先加载一个工作流任务实例"
        );
        assert_eq!(
            check_apply_preconditions("task_1", true, false, 3),
            Err(ApplyPrecheckError::ValidationFailed { error_count: 3 })
        );
        assert_eq!(
            ApplyPrecheckError::ValidationFailed { error_count: 3 }.notice_message(),
            "预检存在 3 个错误，请先修复后再运行（也可点「仅保存图」）"
        );
        // Save-only (start == false) bypasses validation failure
        assert_eq!(check_apply_preconditions("task_1", false, false, 3), Ok(()));
        assert_eq!(check_apply_preconditions("task_1", true, true, 0), Ok(()));
    }

    #[test]
    fn benign_change_does_not_require_confirmation() {
        let input = ApplyImpactInput {
            removed_nodes: vec![],
            removed_edges_count: 2,
            modified: vec![ApplyModifiedNode {
                id: "n_pending".into(),
                exec_params_changed: true,
                depends_on_changed: false,
            }],
            locked_node_ids: HashSet::new(),
            runtime_statuses: HashMap::from([("n_pending".into(), "pending".into())]),
            diff_summary_text: "修改 1 节点".into(),
            diff_detail_lines: vec!["~ Build（n_pending）：执行命令".into()],
        };
        let res = analyze_apply_impact(&input);
        assert!(!res.needs_confirm);
        assert!(res.running_impacted.is_empty());
        assert!(res.locked_removed.is_empty());
        assert!(res.done_modified.is_empty());
    }

    #[test]
    fn removing_more_than_two_edges_requires_confirmation() {
        let input = ApplyImpactInput {
            removed_edges_count: 3,
            diff_summary_text: "连线 +0/-3".into(),
            diff_detail_lines: vec!["− 连线 a → b".into()],
            ..Default::default()
        };
        let res = analyze_apply_impact(&input);
        assert!(res.needs_confirm);
        assert!(res.summary_text.starts_with("变更摘要：连线 +0/-3"));
    }

    #[test]
    fn detects_running_locked_and_done_or_skipped_impacts_with_warnings() {
        let input = ApplyImpactInput {
            removed_nodes: vec!["n_run_rm".into(), "n_lock_rm".into()],
            removed_edges_count: 0,
            modified: vec![
                ApplyModifiedNode {
                    id: "n_run_dep".into(),
                    exec_params_changed: false,
                    depends_on_changed: true,
                },
                ApplyModifiedNode {
                    id: "n_run_locked_only".into(),
                    exec_params_changed: false,
                    depends_on_changed: false,
                },
                ApplyModifiedNode {
                    id: "n_done_exec".into(),
                    exec_params_changed: true,
                    depends_on_changed: false,
                },
                ApplyModifiedNode {
                    id: "n_skip_exec".into(),
                    exec_params_changed: true,
                    depends_on_changed: false,
                },
                ApplyModifiedNode {
                    id: "n_done_dep_only".into(),
                    exec_params_changed: false,
                    depends_on_changed: true,
                },
            ],
            locked_node_ids: HashSet::from(["n_lock_rm".into()]),
            runtime_statuses: HashMap::from([
                ("n_run_rm".into(), "running".into()),
                ("n_lock_rm".into(), "pending".into()),
                ("n_run_dep".into(), "running".into()),
                ("n_run_locked_only".into(), "running".into()),
                ("n_done_exec".into(), "done".into()),
                ("n_skip_exec".into(), "skipped".into()),
                ("n_done_dep_only".into(), "done".into()),
            ]),
            diff_summary_text: "移除 2 节点 · 修改 5 节点".into(),
            diff_detail_lines: (0..25).map(|i| format!("line-{i}")).collect(),
        };

        let res = analyze_apply_impact(&input);
        assert!(res.needs_confirm);
        assert_eq!(res.running_impacted, vec!["n_run_rm", "n_run_dep"]);
        assert_eq!(res.locked_removed, vec!["n_lock_rm"]);
        assert_eq!(res.done_modified, vec!["n_done_exec", "n_skip_exec"]);

        // Detail lines are capped at 20
        assert!(res.summary_text.contains("line-19"));
        assert!(!res.summary_text.contains("line-20"));
        assert!(
            res.summary_text
                .contains("\n⚠ 以下正在运行的节点将被取消并应用新状态：n_run_rm、n_run_dep")
        );
        assert!(
            res.summary_text
                .contains("\n⚠ 以下 locked 关键锚点将被移除：n_lock_rm")
        );
        assert!(res.summary_text.contains(
            "\n提示：以下已完成节点的执行参数有调整：n_done_exec、n_skip_exec（可在下方选择是否重跑）"
        ));
    }
}
