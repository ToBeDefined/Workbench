use crate::model::*;
use crate::reducer::StudioSessionState;
use serde_json::Value;
use workstation_domain::diff_workflow_specs;

#[derive(Debug, Clone, PartialEq)]
pub struct BannerVm {
    pub kind_code: &'static str,
    pub text: String,
    pub show_rebase_merge: bool,
    pub show_force_draft: bool,
    pub show_sync_head: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StudioViewModel {
    pub banner: Option<BannerVm>,
    pub banner_kind_code: &'static str,
    pub banner_text: String,
    pub draft_dirty: bool,
    pub graph_dirty: bool,
    pub layout_dirty: bool,
    pub draft_saving: bool,
    pub apply_saving: bool,
    pub layout_saving: bool,
    pub draft_sync_label: String,
    pub autosave_status: String,
    pub diff_summary_text: String,
    pub diff_detail_lines: Vec<String>,
}

pub fn diff_summary_and_lines(base: &DocSnapshot, local: &DocSnapshot) -> (String, Vec<String>) {
    let v = diff_workflow_specs(&base.to_spec(), &local.to_spec());
    summary_lines_from_diff_value(&v)
}

pub fn summary_lines_from_diff_value(v: &Value) -> (String, Vec<String>) {
    let text = v
        .get("summary")
        .and_then(|s| s.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("拓扑与节点参数无变化")
        .to_string();
    let mut lines = Vec::new();
    if let Some(arr) = v.get("addedNodes").and_then(Value::as_array) {
        for id in arr.iter().filter_map(Value::as_str) {
            lines.push(format!("+ 新增节点 {}", id));
        }
    }
    if let Some(arr) = v.get("removedNodes").and_then(Value::as_array) {
        for id in arr.iter().filter_map(Value::as_str) {
            lines.push(format!("- 移除节点 {}", id));
        }
    }
    if let Some(arr) = v.get("modifiedNodes").and_then(Value::as_array) {
        for m in arr {
            let id = m.get("id").and_then(Value::as_str).unwrap_or("");
            let fields: Vec<&str> = m
                .get("fields")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            lines.push(format!("~ 修改 {}（{}）", id, fields.join(", ")));
        }
    }
    if let Some(arr) = v.get("addedEdges").and_then(Value::as_array) {
        for e in arr.iter().filter_map(Value::as_str) {
            lines.push(format!("+ 连线 {}", e));
        }
    }
    if let Some(arr) = v.get("removedEdges").and_then(Value::as_array) {
        for e in arr.iter().filter_map(Value::as_str) {
            lines.push(format!("- 连线 {}", e));
        }
    }
    if lines.is_empty() {
        lines.push("当前与基准图一致，无差异项".to_string());
    }
    (text, lines)
}

pub fn to_view_model(state: &StudioSessionState) -> StudioViewModel {
    let banner = state.banner.as_ref().map(|b| {
        let (rebase, force_draft, sync_head) = match &b.kind {
            BannerKind::InstanceConflict { .. } | BannerKind::InstanceRemoteAhead { .. } => {
                (true, false, false)
            }
            BannerKind::DraftConflict { .. } => (false, true, false),
            BannerKind::TemplateHeadConflict { .. } => (false, false, true),
            _ => (false, false, false),
        };
        BannerVm {
            kind_code: b.kind.code(),
            text: b.text.clone(),
            show_rebase_merge: rebase,
            show_force_draft: force_draft,
            show_sync_head: sync_head,
        }
    });
    let draft_sync_label = if state.draft_conflict.is_some() {
        "Conflict · 草稿冲突待处理".to_string()
    } else if state.draft_saving() && state.draft_dirty() {
        "Saving · 在途有新输入将自动补发".to_string()
    } else if state.draft_saving() {
        "Saving · 草稿保存中".to_string()
    } else if state.draft_dirty() {
        "Dirty · 有未保存草稿修改".to_string()
    } else {
        "Clean · 草稿已同步".to_string()
    };
    let (diff_summary_text, diff_detail_lines) = diff_summary_and_lines(&state.base, &state.local);
    StudioViewModel {
        banner_kind_code: state.banner_kind_code(),
        banner_text: banner.as_ref().map(|b| b.text.clone()).unwrap_or_default(),
        banner,
        draft_dirty: state.draft_dirty(),
        graph_dirty: state.graph_dirty(),
        layout_dirty: state.layout_needs_save(),
        draft_saving: state.draft_saving(),
        apply_saving: state.apply_saving(),
        layout_saving: state.layout_saving(),
        draft_sync_label,
        autosave_status: state.autosave_status.clone(),
        diff_summary_text,
        diff_detail_lines,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;
    use workstation_domain::WorkflowNodeSpec;

    fn node(id: &str, cmd: &str) -> WorkflowNodeSpec {
        WorkflowNodeSpec {
            id: id.into(),
            title: id.into(),
            kind: "command".into(),
            goal: None,
            cwd: None,
            driver_kind: None,
            isolation_mode: None,
            verify_commands: vec![],
            command: Some(cmd.into()),
            mobile: None,
            depends_on: vec![],
            optional: None,
            timeout_sec: Some(60),
            autonomy_profile: None,
            protected_paths: vec![],
            locked: None,
            origin: None,
            notes: None,
            auto_retry: None,
            on_failure: None,
        }
    }

    #[test]
    fn summary_lines_from_diff_value_handles_empty_and_all_change_sections() {
        let (summary, lines) = summary_lines_from_diff_value(&json!({}));
        assert_eq!(summary, "拓扑与节点参数无变化");
        assert_eq!(lines, vec!["当前与基准图一致，无差异项"]);

        let v = json!({
            "summary": { "text": "新增 1 · 移除 1 · 修改 1" },
            "addedNodes": ["n_add"],
            "removedNodes": ["n_rm"],
            "modifiedNodes": [
                { "id": "n_mod", "fields": ["command", "timeoutSec"] }
            ],
            "addedEdges": ["a->n_add"],
            "removedEdges": ["a->n_rm"]
        });
        let (summary2, lines2) = summary_lines_from_diff_value(&v);
        assert_eq!(summary2, "新增 1 · 移除 1 · 修改 1");
        assert_eq!(
            lines2,
            vec![
                "+ 新增节点 n_add",
                "- 移除节点 n_rm",
                "~ 修改 n_mod（command, timeoutSec）",
                "+ 连线 a->n_add",
                "- 连线 a->n_rm",
            ]
        );
    }

    #[test]
    fn diff_summary_and_lines_detects_identical_and_changed_snapshots() {
        let base = DocSnapshot {
            nodes: vec![node("a", "echo 1")],
            positions: HashMap::new(),
            name: "demo".into(),
            max_parallel: Some(2),
            graph_version: 1,
            updated_at: 10,
        };
        let (same_summary, same_lines) = diff_summary_and_lines(&base, &base);
        assert!(!same_summary.is_empty());
        assert_eq!(same_lines, vec!["当前与基准图一致，无差异项"]);

        let mut local = base.clone();
        local.nodes[0].command = Some("echo 2".into());
        local.nodes.push(node("b", "echo b"));
        let (_, changed_lines) = diff_summary_and_lines(&base, &local);
        assert!(changed_lines.iter().any(|l| l == "+ 新增节点 b"));
        assert!(changed_lines.iter().any(|l| l.starts_with("~ 修改 a")));
    }

    #[test]
    fn to_view_model_maps_all_banner_kinds_and_draft_sync_labels() {
        let mut s = StudioSessionState::new("vm-test");
        s.mode = "template".into();
        s.doc_key = "tpl_1".into();
        let base = DocSnapshot {
            nodes: vec![node("a", "echo 1")],
            positions: HashMap::from([("a".into(), (0.0, 0.0))]),
            name: "demo".into(),
            max_parallel: Some(3),
            graph_version: 1,
            updated_at: 100,
        };
        s.base = base.clone();
        s.local = base.clone();

        // Clean state, no banner
        let vm = to_view_model(&s);
        assert!(vm.banner.is_none());
        assert_eq!(vm.banner_kind_code, "");
        assert_eq!(vm.banner_text, "");
        assert!(!vm.draft_dirty);
        assert_eq!(vm.draft_sync_label, "Clean · 草稿已同步");

        // Dirty state + InstanceConflict banner
        s.local.nodes[0].command = Some("echo 2".into());
        s.banner = Some(BannerState {
            kind: BannerKind::InstanceConflict {
                base_version: 1,
                remote_version: 2,
            },
            text: "conflict".into(),
        });
        let vm_dirty = to_view_model(&s);
        assert!(vm_dirty.draft_dirty);
        assert_eq!(vm_dirty.draft_sync_label, "Dirty · 有未保存草稿修改");
        let b = vm_dirty.banner.expect("banner present");
        assert_eq!(b.kind_code, "instance_conflict");
        assert!(b.show_rebase_merge);
        assert!(!b.show_force_draft);
        assert!(!b.show_sync_head);

        // Saving + dirty + DraftConflict banner
        s.draft_inflight.push(InFlightSave {
            request_id: 1,
            sent: s.local.clone(),
            sent_local_rev: 1,
            silent: false,
            force: false,
            start: false,
            opts: None,
        });
        s.banner = Some(BannerState {
            kind: BannerKind::DraftConflict {
                expected: 100,
                actual: 200,
            },
            text: "draft conflict".into(),
        });
        let vm_saving_dirty = to_view_model(&s);
        assert_eq!(
            vm_saving_dirty.draft_sync_label,
            "Saving · 在途有新输入将自动补发"
        );
        let b2 = vm_saving_dirty.banner.expect("banner present");
        assert!(!b2.show_rebase_merge);
        assert!(b2.show_force_draft);
        assert!(!b2.show_sync_head);

        // Saving only (clean) + TemplateHeadConflict banner
        s.local = s.base.clone();
        s.banner = Some(BannerState {
            kind: BannerKind::TemplateHeadConflict {
                expected: 1,
                actual: 2,
            },
            text: "head conflict".into(),
        });
        let vm_saving = to_view_model(&s);
        assert_eq!(vm_saving.draft_sync_label, "Saving · 草稿保存中");
        let b3 = vm_saving.banner.expect("banner present");
        assert!(!b3.show_rebase_merge);
        assert!(!b3.show_force_draft);
        assert!(b3.show_sync_head);

        // Conflict label overrides saving/dirty + LegacyInfo banner has no action buttons
        s.draft_conflict = Some((100, 200));
        s.banner = Some(BannerState {
            kind: BannerKind::LegacyInfo("info".into()),
            text: "info".into(),
        });
        let vm_conflict = to_view_model(&s);
        assert_eq!(vm_conflict.draft_sync_label, "Conflict · 草稿冲突待处理");
        let b4 = vm_conflict.banner.expect("banner present");
        assert!(!b4.show_rebase_merge);
        assert!(!b4.show_force_draft);
        assert!(!b4.show_sync_head);
    }
}
