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
