//! Pure workflow studio graph model, layout, local preflight, diff and canvas geometry.
//! Zero NSH / UI / RPC imports: every function is deterministic and unit-testable in plain Rust.

use crate::types::{ValidationIssue, WorkflowNode, WorkflowStats, WorkflowValidation};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};

pub const NODE_W: f64 = 228.0;
pub const NODE_H: f64 = 112.0;
pub const LAYER_GAP_X: f64 = 284.0;
pub const ROW_GAP_Y: f64 = 150.0;
pub const GRID_SNAP: f64 = 12.0;
pub const MIN_ZOOM: f64 = 0.6;
pub const MAX_ZOOM: f64 = 1.6;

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
    pub fn from_workflow_node(n: &WorkflowNode) -> Self {
        Self {
            id: if n.node_id.is_empty() {
                n.id.clone()
            } else {
                n.node_id.clone()
            },
            title: n.title.clone(),
            kind: if n.kind.is_empty() {
                "command".into()
            } else {
                n.kind.clone()
            },
            goal: n.goal.clone(),
            cwd: n.cwd.clone(),
            driver_kind: n.driver_kind.clone(),
            isolation_mode: n.isolation_mode.clone(),
            verify_commands: n.verify_commands.clone(),
            command: n.command.clone(),
            mobile: n.mobile.clone(),
            depends_on: n.depends_on.clone(),
            optional: Some(n.optional),
            timeout_sec: n.timeout_sec,
            autonomy_profile: n.autonomy_profile.clone(),
            protected_paths: n.protected_paths.clone(),
            locked: Some(n.locked),
            origin: n.origin.clone(),
            notes: n.notes.clone(),
            auto_retry: n.auto_retry,
            on_failure: n.on_failure.clone(),
        }
    }

    pub fn is_optional(&self) -> bool {
        self.optional.unwrap_or(false)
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

pub fn node_kind_label_zh(kind: &str) -> &'static str {
    match kind {
        "agent" => "智能体实现",
        "command" => "命令验证",
        "mobile" => "移动端验收",
        "gate" => "审批门禁",
        _ => "节点",
    }
}

pub fn valid_node_id(id: &str) -> bool {
    let t = id.trim();
    !t.is_empty()
        && t.len() <= 64
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

pub fn valid_node_kind(kind: &str) -> bool {
    matches!(kind, "agent" | "command" | "mobile" | "gate")
}

pub fn dedup_strings(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in list {
        let t = s.trim();
        if !t.is_empty() && !out.iter().any(|x| x == t) {
            out.push(t.to_string());
        }
    }
    out
}

pub fn split_commands_text(text: &str) -> Vec<String> {
    text.split(['\n', ';'])
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

pub fn norm_opt(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

pub fn snap_grid(v: f64) -> f64 {
    (v / GRID_SNAP).round() * GRID_SNAP
}

pub fn make_starter_node(id: &str, kind: &str) -> StudioNodeSpec {
    let (title, timeout, auto_retry, mobile) = match kind {
        "agent" => ("智能体节点", 2700, 0, None),
        "mobile" => (
            "移动端验收",
            2400,
            1,
            Some(json!({ "platform": "ios", "steps": [] })),
        ),
        "gate" => ("人工审批门禁", 3600, 0, None),
        _ => ("命令验证", 900, 1, None),
    };
    StudioNodeSpec {
        id: id.to_string(),
        title: title.to_string(),
        kind: kind.to_string(),
        goal: if kind == "gate" {
            Some("请确认前置成果满足放行标准后继续下游".into())
        } else if kind == "agent" {
            Some("{{goal}}".into())
        } else {
            None
        },
        timeout_sec: Some(timeout),
        auto_retry: Some(auto_retry),
        mobile,
        origin: Some("user".into()),
        ..Default::default()
    }
}

pub fn unique_node_id(nodes: &[StudioNodeSpec], kind: &str) -> String {
    let base = match kind {
        "agent" => "agent",
        "mobile" => "mobile",
        "gate" => "approval",
        _ => "cmd",
    };
    let existing: HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    if !existing.contains(base) {
        return base.to_string();
    }
    for i in 2..1000 {
        let cand = format!("{}_{}", base, i);
        if !existing.contains(cand.as_str()) {
            return cand;
        }
    }
    format!("{}_{}", base, nodes.len() + 1)
}

pub fn node_exists(nodes: &[StudioNodeSpec], id: &str) -> bool {
    nodes.iter().any(|n| n.id == id)
}

pub fn pos_of_node(nodes: &[StudioNodeSpec], id: &str) -> Option<usize> {
    nodes.iter().position(|n| n.id == id)
}

pub fn leaf_ids(nodes: &[StudioNodeSpec]) -> Vec<String> {
    let depended: HashSet<&str> = nodes
        .iter()
        .flat_map(|n| n.depends_on.iter().map(|s| s.as_str()))
        .filter(|d| *d != "")
        .collect();
    nodes
        .iter()
        .filter(|n| !depended.contains(n.id.as_str()))
        .map(|n| n.id.clone())
        .collect()
}

pub fn reachable_upstream_from(nodes: &[StudioNodeSpec], start: &str, target: &str) -> bool {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut q: VecDeque<&str> = VecDeque::new();
    if let Some(idx) = pos_of_node(nodes, start) {
        for d in &nodes[idx].depends_on {
            q.push_back(d.as_str());
        }
    }
    while let Some(cur) = q.pop_front() {
        if cur == target {
            return true;
        }
        if !seen.insert(cur) {
            continue;
        }
        if let Some(idx) = pos_of_node(nodes, cur) {
            for d in &nodes[idx].depends_on {
                if !seen.contains(d.as_str()) {
                    q.push_back(d.as_str());
                }
            }
        }
    }
    false
}

pub fn downstream_closure_local(nodes: &[StudioNodeSpec], start: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert(start.to_string());
    let mut q: VecDeque<String> = VecDeque::new();
    q.push_back(start.to_string());
    while let Some(cur) = q.pop_front() {
        for n in nodes {
            if n.depends_on.iter().any(|d| d == &cur) && seen.insert(n.id.clone()) {
                out.push(n.id.clone());
                q.push_back(n.id.clone());
            }
        }
    }
    out
}

fn rects_overlap(a: (f64, f64), b: (f64, f64), margin: f64) -> bool {
    a.0 < b.0 + NODE_W + margin
        && a.0 + NODE_W + margin > b.0
        && a.1 < b.1 + NODE_H + margin
        && a.1 + NODE_H + margin > b.1
}

/// Find a non-overlapping position near desired; cascade downward into a free parallel slot.
pub fn find_free_pos(positions: &HashMap<String, (f64, f64)>, desired: (f64, f64)) -> (f64, f64) {
    let mut cand = (snap_grid(desired.0), snap_grid(desired.1));
    for _ in 0..80 {
        if !positions
            .values()
            .any(|&other| rects_overlap(cand, other, 18.0))
        {
            return cand;
        }
        cand.1 = snap_grid(cand.1 + ROW_GAP_Y);
    }
    // Fallback: far right of current bounding box.
    let max_x = positions.values().map(|p| p.0).fold(0.0f64, f64::max);
    (snap_grid(max_x + LAYER_GAP_X), snap_grid(desired.1))
}

pub fn add_palette_node(
    nodes: &mut Vec<StudioNodeSpec>,
    positions: &mut HashMap<String, (f64, f64)>,
    kind: &str,
    anchor_ids: &[String],
    at_xy: (f64, f64),
) -> Result<String, String> {
    if nodes.len() >= 64 {
        return Err("单个工作流最多 64 个节点".into());
    }
    let kind = if valid_node_kind(kind) {
        kind
    } else {
        "command"
    };
    let id = unique_node_id(nodes, kind);
    let mut n = make_starter_node(&id, kind);
    let anchors: Vec<String> = dedup_strings(anchor_ids)
        .into_iter()
        .filter(|a| node_exists(nodes, a) && a != &id)
        .collect();
    n.depends_on = anchors;
    let free = find_free_pos(positions, at_xy);
    nodes.push(n);
    positions.insert(id.clone(), (snap_grid(free.0), snap_grid(free.1)));
    Ok(id)
}

pub fn connect_nodes(nodes: &mut [StudioNodeSpec], from: &str, to: &str) -> Result<(), String> {
    let from = from.trim();
    let to = to.trim();
    if from.is_empty() || to.is_empty() {
        return Err("连线两端节点不能为空".into());
    }
    if from == to {
        return Err("不能连接节点自身（禁止自环）".into());
    }
    if !node_exists(nodes, from) {
        return Err(format!("源节点不存在: {}", from));
    }
    let to_idx = pos_of_node(nodes, to).ok_or_else(|| format!("目标节点不存在: {}", to))?;
    if nodes[to_idx].depends_on.iter().any(|d| d == from) {
        return Err(format!("连线 {} → {} 已存在，无需重复连接", from, to));
    }
    if reachable_upstream_from(nodes, from, to) {
        return Err(format!(
            "该连线会形成循环依赖（{} 已在上游依赖链中可达 {}），已阻止成环",
            to, from
        ));
    }
    if nodes[to_idx].depends_on.len() >= 32 {
        return Err("单节点前置依赖过多（上限 32），建议通过汇聚节点整理".into());
    }
    nodes[to_idx].depends_on.push(from.to_string());
    nodes[to_idx].depends_on = dedup_strings(&nodes[to_idx].depends_on);
    Ok(())
}

pub fn disconnect_nodes(nodes: &mut [StudioNodeSpec], from: &str, to: &str) -> bool {
    if let Some(idx) = pos_of_node(nodes, to) {
        let before = nodes[idx].depends_on.len();
        nodes[idx].depends_on.retain(|d| d != from);
        return nodes[idx].depends_on.len() != before;
    }
    false
}

pub fn remove_node_preview_text(nodes: &[StudioNodeSpec], remove_id: &str) -> String {
    let Some(target) = nodes.iter().find(|n| n.id == remove_id) else {
        return "目标节点已不在当前画布中。".into();
    };
    let ups: Vec<String> = target
        .depends_on
        .iter()
        .filter(|u| node_exists(nodes, u) && u.as_str() != remove_id)
        .cloned()
        .collect();
    let mut lines = vec![format!("• 从画布移除「{}」（{}）", target.title, target.id)];
    if target.is_locked_flag() {
        lines.push("• 注意：该节点为 locked 关键锚点，本次将强制移除。".to_string());
    }
    let mut affected = 0;
    for n in nodes {
        if n.id == remove_id || !n.depends_on.iter().any(|d| d == remove_id) {
            continue;
        }
        affected += 1;
        let mut nd: Vec<String> = Vec::new();
        for d in &n.depends_on {
            if d == remove_id {
                for u in &ups {
                    if !nd.contains(u) && u != &n.id {
                        nd.push(u.clone());
                    }
                }
            } else if !nd.contains(d) {
                nd.push(d.clone());
            }
        }
        let dep_txt = if nd.is_empty() {
            "无（转为并行起点）".to_string()
        } else {
            nd.join("、")
        };
        lines.push(format!("• {} 的新依赖将变为：{}", n.title, dep_txt));
    }
    if affected == 0 {
        lines.push("• 当前没有其他节点依赖它，移除不影响其它节点接线。".to_string());
    }
    lines.push("• 画布操作：确认后先在本地画布移除，点击「保存并运行 / 仅保存图」（实例模式）或「发布版本」（模板模式）后生效。".into());
    lines.join("\n")
}

impl StudioNodeSpec {
    pub fn is_locked_flag(&self) -> bool {
        self.locked.unwrap_or(false)
    }
}

pub fn remove_node_bypass(
    nodes: &mut Vec<StudioNodeSpec>,
    positions: &mut HashMap<String, (f64, f64)>,
    remove_id: &str,
    force_locked: bool,
) -> Result<Vec<String>, String> {
    let idx = pos_of_node(nodes, remove_id).ok_or_else(|| format!("节点不存在: {}", remove_id))?;
    if nodes.len() <= 1 {
        return Err("画布至少需要保留 1 个节点；如需清空请新建空白模板".into());
    }
    if nodes[idx].is_locked_flag() && !force_locked {
        return Err(format!(
            "节点 {} 标记为关键锚点（locked），需确认后强制移除",
            remove_id
        ));
    }
    let removed = nodes.remove(idx);
    positions.remove(remove_id);
    let removed_deps: Vec<String> = removed
        .depends_on
        .iter()
        .filter(|d| node_exists(nodes, d) && d.as_str() != remove_id)
        .cloned()
        .collect();
    for n in nodes.iter_mut() {
        if !n.depends_on.iter().any(|d| d == remove_id) {
            continue;
        }
        let mut nd: Vec<String> = Vec::new();
        for d in &n.depends_on {
            if d == remove_id {
                for u in &removed_deps {
                    if !nd.contains(u) && u != &n.id {
                        nd.push(u.clone());
                    }
                }
            } else if !nd.contains(d) && d != &n.id {
                nd.push(d.clone());
            }
        }
        n.depends_on = nd;
    }
    Ok(removed_deps)
}

pub fn rename_node(nodes: &mut [StudioNodeSpec], old_id: &str, new_id: &str) -> Result<(), String> {
    let new_id = new_id.trim();
    if old_id == new_id {
        return Ok(());
    }
    if !valid_node_id(new_id) {
        return Err("新节点 ID 非法（仅允许 1..=64 位字母、数字与 _ . -）".into());
    }
    if node_exists(nodes, new_id) {
        return Err(format!("节点 ID 已被占用: {}", new_id));
    }
    let idx = pos_of_node(nodes, old_id).ok_or_else(|| format!("节点不存在: {}", old_id))?;
    nodes[idx].id = new_id.to_string();
    for n in nodes.iter_mut() {
        for d in n.depends_on.iter_mut() {
            if d == old_id {
                *d = new_id.to_string();
            }
        }
        n.depends_on = dedup_strings(&n.depends_on);
    }
    Ok(())
}

pub fn topo_layers_local(nodes: &[StudioNodeSpec]) -> Vec<Vec<String>> {
    let known: HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    let mut done: HashSet<String> = HashSet::new();
    let mut remaining: Vec<&StudioNodeSpec> = nodes.iter().collect();
    let mut layers = Vec::new();
    while !remaining.is_empty() {
        let (ready, next): (Vec<&StudioNodeSpec>, Vec<&StudioNodeSpec>) =
            remaining.into_iter().partition(|n| {
                n.depends_on
                    .iter()
                    .filter(|d| known.contains(d.as_str()))
                    .all(|d| done.contains(d.as_str()))
            });
        if ready.is_empty() {
            break;
        }
        let ids: Vec<String> = ready.iter().map(|n| n.id.clone()).collect();
        for id in &ids {
            done.insert(id.clone());
        }
        layers.push(ids);
        remaining = next;
    }
    layers
}

/// Longest-path layering + 2 barycenter sweeps to reduce edge crossings, layers vertically centered.
pub fn auto_layout(nodes: &[StudioNodeSpec]) -> HashMap<String, (f64, f64)> {
    let mut layers = topo_layers_local(nodes);
    if layers.is_empty() {
        return HashMap::new();
    }
    let mut pos_idx: HashMap<String, usize> = HashMap::new();
    for layer in &layers {
        for (i, id) in layer.iter().enumerate() {
            pos_idx.insert(id.clone(), i);
        }
    }
    for _ in 0..2 {
        // Forward sweep by upstream barycenter.
        for li in 1..layers.len() {
            let mut scored: Vec<(f64, usize, String)> = Vec::new();
            for (ii, id) in layers[li].iter().enumerate() {
                let n = nodes.iter().find(|x| &x.id == id);
                let mut sum = 0.0;
                let mut cnt = 0.0;
                if let Some(n) = n {
                    for d in &n.depends_on {
                        if let Some(&pi) = pos_idx.get(d.as_str()) {
                            sum += pi as f64;
                            cnt += 1.0;
                        }
                    }
                }
                let bc = if cnt > 0.0 { sum / cnt } else { ii as f64 };
                scored.push((bc, ii, id.clone()));
            }
            scored.sort_by(|a, b| {
                a.0.partial_cmp(&b.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(a.1.cmp(&b.1))
            });
            let new_layer: Vec<String> = scored.into_iter().map(|x| x.2).collect();
            for (i, id) in new_layer.iter().enumerate() {
                pos_idx.insert(id.clone(), i);
            }
            layers[li] = new_layer;
        }
        // Backward sweep by downstream barycenter.
        for li in (0..layers.len().saturating_sub(1)).rev() {
            let next_layer = &layers[li + 1];
            let mut scored: Vec<(f64, usize, String)> = Vec::new();
            for (ii, id) in layers[li].iter().enumerate() {
                let mut sum = 0.0;
                let mut cnt = 0.0;
                for dn_id in next_layer {
                    if let Some(dn) = nodes.iter().find(|x| &x.id == dn_id) {
                        if dn.depends_on.iter().any(|d| d == id) {
                            if let Some(&pi) = pos_idx.get(dn_id.as_str()) {
                                sum += pi as f64;
                                cnt += 1.0;
                            }
                        }
                    }
                }
                let bc = if cnt > 0.0 { sum / cnt } else { ii as f64 };
                scored.push((bc, ii, id.clone()));
            }
            scored.sort_by(|a, b| {
                a.0.partial_cmp(&b.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(a.1.cmp(&b.1))
            });
            let new_layer: Vec<String> = scored.into_iter().map(|x| x.2).collect();
            for (i, id) in new_layer.iter().enumerate() {
                pos_idx.insert(id.clone(), i);
            }
            layers[li] = new_layer;
        }
    }

    let max_rows = layers.iter().map(|l| l.len()).max().unwrap_or(1);
    let mut out = HashMap::new();
    for (li, layer) in layers.iter().enumerate() {
        let x = 48.0 + (li as f64) * LAYER_GAP_X;
        let y_offset = 56.0 + (max_rows.saturating_sub(layer.len()) as f64) * (ROW_GAP_Y / 2.0);
        for (ii, id) in layer.iter().enumerate() {
            let y = y_offset + (ii as f64) * ROW_GAP_Y;
            out.insert(id.clone(), (x, y));
        }
    }
    out
}

pub fn positions_from_layout(
    nodes: &[StudioNodeSpec],
    layout: &Value,
) -> HashMap<String, (f64, f64)> {
    let auto = auto_layout(nodes);
    let mut out = HashMap::new();
    let empty = Value::Object(serde_json::Map::new());
    let saved = layout.get("nodes").unwrap_or(&empty);
    for n in nodes {
        let pos = saved.get(&n.id);
        let x = pos
            .and_then(|p| p.get("x"))
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite());
        let y = pos
            .and_then(|p| p.get("y"))
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite());
        let fallback = auto.get(&n.id).copied().unwrap_or((48.0, 56.0));
        out.insert(
            n.id.clone(),
            (x.unwrap_or(fallback.0), y.unwrap_or(fallback.1)),
        );
    }
    out
}

pub fn pan_zoom_from_layout(layout: &Value) -> (f64, f64, f64) {
    let pan_x = layout
        .get("panX")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .unwrap_or(24.0)
        .clamp(-100_000.0, 100_000.0);
    let pan_y = layout
        .get("panY")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .unwrap_or(24.0)
        .clamp(-100_000.0, 100_000.0);
    let zoom = layout
        .get("zoom")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .unwrap_or(1.0)
        .clamp(MIN_ZOOM, MAX_ZOOM);
    (pan_x, pan_y, zoom)
}

pub fn layout_value(
    positions: &HashMap<String, (f64, f64)>,
    nodes: &[StudioNodeSpec],
    pan_x: f64,
    pan_y: f64,
    zoom: f64,
) -> Value {
    let mut map = serde_json::Map::new();
    for n in nodes {
        if let Some((x, y)) = positions.get(&n.id) {
            map.insert(n.id.clone(), json!({ "x": x, "y": y }));
        }
    }
    json!({ "nodes": Value::Object(map), "panX": pan_x, "panY": pan_y, "zoom": zoom })
}

pub fn insert_pattern(
    nodes: &mut Vec<StudioNodeSpec>,
    positions: &mut HashMap<String, (f64, f64)>,
    pattern_id: &str,
    anchor_ids: &[String],
) -> Result<Vec<String>, String> {
    if nodes.len() + 5 > 64 {
        return Err("插入该积木会超过单图 64 节点上限".into());
    }
    let anchors: Vec<String> = dedup_strings(anchor_ids)
        .into_iter()
        .filter(|a| node_exists(nodes, a))
        .collect();
    let anchor_pts: Vec<(f64, f64)> = anchors
        .iter()
        .filter_map(|a| positions.get(a).copied())
        .collect();
    let (base_x, base_y) = if anchor_pts.is_empty() {
        if positions.is_empty() {
            (48.0, 56.0)
        } else {
            let max_x = positions.values().map(|p| p.0).fold(0.0f64, f64::max);
            let min_y = positions
                .values()
                .map(|p| p.1)
                .fold(f64::INFINITY, f64::min);
            (max_x + LAYER_GAP_X, min_y.max(32.0))
        }
    } else {
        let mx = anchor_pts
            .iter()
            .map(|p| p.0)
            .fold(f64::NEG_INFINITY, f64::max);
        let avg_y = anchor_pts.iter().map(|p| p.1).sum::<f64>() / anchor_pts.len() as f64;
        (mx + LAYER_GAP_X, avg_y.max(32.0))
    };

    let mut added_ids: Vec<String> = Vec::new();
    let mut mk = |kind: &str,
                  title: &str,
                  goal: Option<&str>,
                  cmd: Option<&str>,
                  deps: Vec<String>,
                  optional: bool|
     -> String {
        let id = unique_node_id(nodes, kind);
        let mut n = make_starter_node(&id, kind);
        n.title = title.to_string();
        n.goal = goal.map(|s| s.to_string());
        n.command = cmd.map(|s| s.to_string());
        n.depends_on = dedup_strings(&deps);
        n.optional = if optional { Some(true) } else { None };
        nodes.push(n);
        added_ids.push(id.clone());
        id
    };

    match pattern_id {
        "repair" => {
            let a = mk(
                "agent",
                "复现与根因诊断",
                Some("复现并定位以下问题的真实根因，输出证据链：\n{{goal}}"),
                None,
                anchors,
                false,
            );
            let b = mk(
                "agent",
                "根因修复实现",
                Some("基于诊断结论做最小修复并补回归测试（背景：{{goal}}）"),
                None,
                vec![a],
                false,
            );
            let c = mk("command", "独立回归复验", None, None, vec![b], false);
            positions.insert(added_ids[0].clone(), (base_x, base_y));
            positions.insert(added_ids[1].clone(), (base_x + LAYER_GAP_X, base_y));
            positions.insert(added_ids[2].clone(), (base_x + 2.0 * LAYER_GAP_X, base_y));
            let _ = c;
        }
        "fanout" => {
            let a = mk(
                "command",
                "并行单测复验",
                None,
                None,
                anchors.clone(),
                false,
            );
            let b = mk(
                "agent",
                "并行代码审查",
                Some("只读审查本次改动的正确性、边界与并发安全（背景：{{goal}}）"),
                None,
                anchors,
                true,
            );
            let join_deps = vec![a.clone(), b.clone()];
            let c = mk("command", "汇合总验收", None, None, join_deps, false);
            positions.insert(a, (base_x, base_y - 60.0));
            positions.insert(b, (base_x, base_y + 110.0));
            positions.insert(c, (base_x + LAYER_GAP_X, base_y + 25.0));
        }
        "release" => {
            let a = mk(
                "agent",
                "交付摘要与变更说明",
                Some("汇总本次工作流改动、测试结果与风险点，生成可读的交付摘要（背景：{{goal}}）"),
                None,
                anchors,
                false,
            );
            let b = mk(
                "gate",
                "发布前人工确认",
                Some("请审阅上游交付摘要与验收证据，确认是否放行最终交付。"),
                None,
                vec![a],
                false,
            );
            let c = mk("command", "放行后最终复验", None, None, vec![b], false);
            positions.insert(added_ids[0].clone(), (base_x, base_y));
            positions.insert(added_ids[1].clone(), (base_x + LAYER_GAP_X, base_y));
            positions.insert(added_ids[2].clone(), (base_x + 2.0 * LAYER_GAP_X, base_y));
            let _ = c;
        }
        _ => return Err(format!("未知编排积木: {}", pattern_id)),
    }
    Ok(added_ids)
}

fn norm_opt_str_eq(a: &Option<String>, b: &Option<String>) -> bool {
    norm_opt(a) == norm_opt(b)
}

pub fn changed_fields(a: &StudioNodeSpec, b: &StudioNodeSpec) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |k: &str, c: bool| {
        if c {
            out.push(k.to_string());
        }
    };
    push("title", a.title != b.title);
    push("kind", a.kind != b.kind);
    push("goal", !norm_opt_str_eq(&a.goal, &b.goal));
    push("cwd", !norm_opt_str_eq(&a.cwd, &b.cwd));
    push(
        "driverKind",
        !norm_opt_str_eq(&a.driver_kind, &b.driver_kind),
    );
    push(
        "isolationMode",
        !norm_opt_str_eq(&a.isolation_mode, &b.isolation_mode),
    );
    push("verifyCommands", a.verify_commands != b.verify_commands);
    push("command", !norm_opt_str_eq(&a.command, &b.command));
    push("mobile", a.mobile != b.mobile);
    push("optional", a.is_optional() != b.is_optional());
    push("timeoutSec", a.timeout_sec != b.timeout_sec);
    push(
        "autonomyProfile",
        !norm_opt_str_eq(&a.autonomy_profile, &b.autonomy_profile),
    );
    push("protectedPaths", a.protected_paths != b.protected_paths);
    push("locked", a.is_locked_flag() != b.is_locked_flag());
    push("notes", !norm_opt_str_eq(&a.notes, &b.notes));
    push(
        "autoRetry",
        a.effective_auto_retry() != b.effective_auto_retry(),
    );
    push(
        "onFailure",
        a.effective_on_failure() != b.effective_on_failure(),
    );
    let sa: HashSet<&str> = a.depends_on.iter().map(|s| s.as_str()).collect();
    let sb: HashSet<&str> = b.depends_on.iter().map(|s| s.as_str()).collect();
    push("dependsOn", sa != sb);
    out
}

pub fn exec_params_changed(a: &StudioNodeSpec, b: &StudioNodeSpec) -> bool {
    changed_fields(a, b)
        .into_iter()
        .any(|f| f != "dependsOn" && f != "locked")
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
pub struct ModifiedNodeInfo {
    pub id: String,
    pub title: String,
    pub fields: Vec<String>,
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
    let base_map: HashMap<&str, &StudioNodeSpec> =
        base_nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let target_ids: HashSet<&str> = target_nodes.iter().map(|n| n.id.as_str()).collect();
    let base_ids: HashSet<&str> = base_nodes.iter().map(|n| n.id.as_str()).collect();

    let added_nodes: Vec<String> = target_nodes
        .iter()
        .filter(|n| !base_ids.contains(n.id.as_str()))
        .map(|n| n.id.clone())
        .collect();
    let removed_nodes: Vec<String> = base_nodes
        .iter()
        .filter(|n| !target_ids.contains(n.id.as_str()))
        .map(|n| n.id.clone())
        .collect();
    let mut modified = Vec::new();
    for t in target_nodes {
        if let Some(b) = base_map.get(t.id.as_str()) {
            let fields = changed_fields(b, t);
            if !fields.is_empty() {
                modified.push(ModifiedNodeInfo {
                    id: t.id.clone(),
                    title: t.title.clone(),
                    fields,
                });
            }
        }
    }
    let mut be: HashSet<(String, String)> = HashSet::new();
    for n in base_nodes {
        for d in &n.depends_on {
            be.insert((d.clone(), n.id.clone()));
        }
    }
    let mut te: HashSet<(String, String)> = HashSet::new();
    for n in target_nodes {
        for d in &n.depends_on {
            te.insert((d.clone(), n.id.clone()));
        }
    }
    let mut added_edges: Vec<String> = te
        .difference(&be)
        .map(|(f, t)| format!("{}->{}", f, t))
        .collect();
    let mut removed_edges: Vec<String> = be
        .difference(&te)
        .map(|(f, t)| format!("{}->{}", f, t))
        .collect();
    added_edges.sort();
    removed_edges.sort();
    StudioDiff {
        added_nodes,
        removed_nodes,
        modified,
        added_edges,
        removed_edges,
    }
}

fn v_issue(code: &str, node_id: Option<&str>, message: impl Into<String>) -> ValidationIssue {
    ValidationIssue {
        code: code.to_string(),
        node_id: node_id.map(|s| s.to_string()),
        message: message.into(),
    }
}

fn node_exec_cwd_local(node_cwd: Option<&str>, base_cwd: &str) -> String {
    let raw = node_cwd.map(str::trim).filter(|s| !s.is_empty());
    let p = match raw {
        Some(c) => {
            let pb = std::path::PathBuf::from(c);
            if pb.is_absolute() {
                pb
            } else {
                std::path::PathBuf::from(base_cwd).join(pb)
            }
        }
        None => std::path::PathBuf::from(base_cwd),
    };
    std::fs::canonicalize(&p)
        .unwrap_or(p)
        .to_string_lossy()
        .into_owned()
}

/// Local instant preflight mirroring server rules (same codes & severities).
#[allow(clippy::too_many_arguments)]
pub fn local_validate(
    nodes: &[StudioNodeSpec],
    max_parallel: usize,
    base_cwd: &str,
    parent_verify: &[String],
    detected_cmds: &[String],
    _parent_has_mobile: bool,
    mode: &str,
) -> WorkflowValidation {
    let mut errors: Vec<ValidationIssue> = Vec::new();
    let mut warnings: Vec<ValidationIssue> = Vec::new();
    let mut hints: Vec<ValidationIssue> = Vec::new();

    if nodes.is_empty() {
        errors.push(v_issue("empty_graph", None, "工作流至少需要一个节点"));
    }
    if nodes.len() > 64 {
        errors.push(v_issue(
            "too_many_nodes",
            None,
            format!("节点数 {} 超过上限 64", nodes.len()),
        ));
    }
    if !(1..=16).contains(&max_parallel) {
        errors.push(v_issue(
            "invalid_max_parallel",
            None,
            "maxParallel 必须在 1..=16 之间",
        ));
    } else if max_parallel > 8 {
        warnings.push(v_issue(
            "high_parallelism",
            None,
            format!(
                "maxParallel={} 较高，注意 CPU/内存/设备资源争抢",
                max_parallel
            ),
        ));
    }

    let mut seen: HashSet<&str> = HashSet::new();
    for n in nodes {
        if !valid_node_id(&n.id) {
            errors.push(v_issue(
                "invalid_node_id",
                Some(&n.id),
                format!("节点 id 非法: 「{}」", n.id),
            ));
        }
        if !seen.insert(n.id.as_str()) {
            errors.push(v_issue(
                "duplicate_node_id",
                Some(&n.id),
                format!("节点 id 重复: {}", n.id),
            ));
        }
        if !valid_node_kind(&n.kind) {
            errors.push(v_issue(
                "invalid_kind",
                Some(&n.id),
                format!("节点 {} 类型非法: {}", n.id, n.kind),
            ));
        }
        if let Some(t) = n.timeout_sec {
            if !(10..=14_400).contains(&t) {
                errors.push(v_issue(
                    "invalid_timeout",
                    Some(&n.id),
                    format!("节点「{}」超时需在 10..=14400 秒之间", n.title),
                ));
            }
        }
        if n.effective_auto_retry() > 5 {
            errors.push(v_issue(
                "invalid_auto_retry",
                Some(&n.id),
                format!("节点「{}」自动重试次数需在 0..=5 之间", n.title),
            ));
        }
        if let Some(of) = n.on_failure.as_deref() {
            if !matches!(of, "gate" | "skip" | "fail") {
                errors.push(v_issue(
                    "invalid_on_failure",
                    Some(&n.id),
                    format!("节点「{}」onFailure 必须是 gate/skip/fail", n.title),
                ));
            }
        }
        let mut local_d: HashSet<&str> = HashSet::new();
        for d in &n.depends_on {
            if !local_d.insert(d.as_str()) {
                continue;
            }
            if d == &n.id {
                errors.push(v_issue(
                    "self_dependency",
                    Some(&n.id),
                    format!("节点「{}」不能依赖自身", n.title),
                ));
            }
        }
    }

    let known: HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    let mut edge_count = 0usize;
    for n in nodes {
        let uniq: HashSet<&str> = n.depends_on.iter().map(|s| s.as_str()).collect();
        for d in &uniq {
            if *d == n.id || !known.contains(d) {
                errors.push(v_issue(
                    "dangling_dependency",
                    Some(&n.id),
                    format!("节点「{}」依赖了不存在或自身的节点 {}", n.title, d),
                ));
            } else {
                edge_count += 1;
            }
        }
    }

    let layers = topo_layers_local(nodes);
    let layered_count: usize = layers.iter().map(|l| l.len()).sum();
    let has_cycle = layered_count < uniq_count(nodes);
    if has_cycle {
        let involved: Vec<String> = nodes
            .iter()
            .filter(|n| !layers.iter().any(|l| l.contains(&n.id)))
            .map(|n| n.id.clone())
            .collect();
        errors.push(v_issue(
            "cycle_dependency",
            involved.first().map(|s| s.as_str()),
            format!("存在循环依赖，涉及节点: {}", involved.join(", ")),
        ));
    }

    for n in nodes {
        match n.kind.as_str() {
            "command" => {
                let direct = n
                    .command
                    .as_deref()
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false)
                    || !n.verify_commands.is_empty();
                let inherited = !parent_verify.is_empty() || !detected_cmds.is_empty();
                if !direct && !inherited {
                    if mode == "template" {
                        hints.push(v_issue(
                            "command_inherits_verify",
                            Some(&n.id),
                            format!(
                                "命令节点「{}」未写死命令：运行时继承父任务验收命令或目录自动探测",
                                n.title
                            ),
                        ));
                    } else {
                        errors.push(v_issue("command_missing_command", Some(&n.id), format!("命令节点「{}」未配置命令，且当前任务无验收命令可用，执行时会失败；请填写 command 或验收命令", n.title)));
                    }
                } else if !direct && inherited {
                    hints.push(v_issue(
                        "command_inherits_verify",
                        Some(&n.id),
                        format!("命令节点「{}」将继承任务验收命令或自动探测命令", n.title),
                    ));
                }
            }
            "agent" => {
                if n.goal.as_deref().unwrap_or("").trim().is_empty() {
                    hints.push(v_issue(
                        "agent_goal_default",
                        Some(&n.id),
                        format!(
                            "智能体节点「{}」goal 为空，将用节点标题作为默认目标",
                            n.title
                        ),
                    ));
                }
            }
            "mobile" => {
                if n.mobile
                    .as_ref()
                    .and_then(|m| m.get("steps"))
                    .and_then(Value::as_array)
                    .map(|a| a.is_empty())
                    .unwrap_or(true)
                {
                    hints.push(v_issue(
                        "mobile_no_steps",
                        Some(&n.id),
                        format!(
                            "移动端节点「{}」未配置 steps 断言，默认验证构建/安装/启动",
                            n.title
                        ),
                    ));
                }
            }
            "gate" => {
                if n.goal.as_deref().unwrap_or("").trim().is_empty() {
                    hints.push(v_issue(
                        "approval_no_notes",
                        Some(&n.id),
                        format!("审批节点「{}」建议填写放行标准说明", n.title),
                    ));
                }
            }
            _ => {}
        }
    }

    let anchors = nodes
        .iter()
        .filter(|n| matches!(n.kind.as_str(), "command" | "mobile") && !n.is_optional())
        .count();
    if !nodes.is_empty() && anchors == 0 {
        warnings.push(v_issue(
            "no_independent_verify",
            None,
            "缺少非可选的 command/mobile 独立验收节点（交付将主要依赖 Agent 自报）",
        ));
    }

    // Components (union-find).
    let uniq_ids: Vec<&str> = seen.into_iter().collect();
    let idx_of: HashMap<&str, usize> = uniq_ids.iter().enumerate().map(|(i, s)| (*s, i)).collect();
    let mut uf: Vec<usize> = (0..uniq_ids.len()).collect();
    fn find_root(uf: &mut Vec<usize>, mut i: usize) -> usize {
        while uf[i] != i {
            uf[i] = uf[uf[i]];
            i = uf[i];
        }
        i
    }
    for n in nodes {
        if let Some(&ui) = idx_of.get(n.id.as_str()) {
            for d in &n.depends_on {
                if let Some(&di) = idx_of.get(d.as_str()) {
                    let (a, b) = (find_root(&mut uf, ui), find_root(&mut uf, di));
                    if a != b {
                        uf[a] = b;
                    }
                }
            }
        }
    }
    let mut roots = HashSet::new();
    for i in 0..uniq_ids.len() {
        let r = find_root(&mut uf, i);
        roots.insert(r);
    }
    let components = roots.len().max(if nodes.is_empty() { 0 } else { 1 });
    if components > 1 {
        warnings.push(v_issue(
            "disconnected_graph",
            None,
            format!(
                "存在 {} 个互不相连的子图，请确认是否为独立并行编排",
                components
            ),
        ));
    }

    let mut est_timeout = 0u64;
    if !has_cycle {
        let mut weight: HashMap<&str, u64> = HashMap::new();
        for layer in &layers {
            for id in layer {
                if let Some(n) = nodes.iter().find(|x| &x.id == id) {
                    let mut up = 0u64;
                    for d in dedup_strings(&n.depends_on) {
                        if let Some(&w) = weight.get(d.as_str()) {
                            if w > up {
                                up = w;
                            }
                        }
                    }
                    let w = up.saturating_add(n.effective_timeout_sec());
                    if w > est_timeout {
                        est_timeout = w;
                    }
                    weight.insert(n.id.as_str(), w);
                }
            }
        }
        let mut cwd_warned = 0;
        for i in 0..nodes.len() {
            for j in (i + 1)..nodes.len() {
                if cwd_warned >= 8 {
                    break;
                }
                let (a, b) = (&nodes[i], &nodes[j]);
                if reachable_upstream_from(nodes, &a.id, &b.id)
                    || reachable_upstream_from(nodes, &b.id, &a.id)
                {
                    continue;
                }
                if node_exec_cwd_local(a.cwd.as_deref(), base_cwd)
                    == node_exec_cwd_local(b.cwd.as_deref(), base_cwd)
                {
                    cwd_warned += 1;
                    warnings.push(v_issue(
                        "parallel_cwd_contention",
                        Some(&b.id),
                        format!(
                            "「{}」与「{}」无依赖关系但目录相同，运行时互斥串行",
                            a.title, b.title
                        ),
                    ));
                }
            }
        }
    }

    for n in nodes {
        if matches!(n.isolation_mode.as_deref(), Some("worktree") | Some("pool")) {
            warnings.push(v_issue(
                "isolated_child_workspace",
                Some(&n.id),
                format!(
                    "「{}」使用 {} 隔离目录，代码改动不会自动回流父集成目录（仅适合只读审查/扫描）",
                    n.title,
                    n.isolation_mode.as_deref().unwrap_or("")
                ),
            ));
        }
    }

    WorkflowValidation {
        ok: errors.is_empty(),
        errors,
        warnings,
        hints,
        stats: WorkflowStats {
            node_count: nodes.len(),
            edge_count,
            layer_count: if has_cycle { 0 } else { layers.len() },
            critical_path_length: if has_cycle { 0 } else { layers.len() },
            components,
            max_parallel: max_parallel.clamp(1, 16),
            estimated_timeout_sec: est_timeout,
        },
    }
}

fn uniq_count(nodes: &[StudioNodeSpec]) -> usize {
    nodes
        .iter()
        .map(|n| n.id.as_str())
        .collect::<HashSet<&str>>()
        .len()
}

fn parse_mobile_steps_text(text: &str) -> Vec<Value> {
    let mut steps = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('{') {
            if let Ok(v) = serde_json::from_str::<Value>(line) {
                steps.push(v);
            }
            continue;
        }
        if let Some((verb, arg)) = line.split_once(':') {
            let verb = verb.trim();
            let arg = arg.trim();
            match verb {
                "assert_text" | "断言" | "断言文本" => {
                    steps.push(json!({"action": "assert_text", "text": arg, "timeoutMs": 8000}))
                }
                "assert_not_text" => steps.push(json!({"action": "assert_not_text", "text": arg})),
                "tap_text" | "点击" | "点按" => {
                    steps.push(json!({"action": "tap_text", "text": arg}))
                }
                "type_text" | "输入" => steps.push(json!({"action": "type_text", "text": arg})),
                "screenshot" | "截图" => {
                    steps.push(json!({"action": "screenshot", "label": arg}))
                }
                "wait" | "等待" => {
                    steps.push(json!({"action": "wait", "ms": arg.parse::<u64>().unwrap_or(1000)}))
                }
                _ => {}
            }
        }
    }
    steps
}

pub fn mobile_steps_to_text(mobile: &Option<Value>) -> String {
    let mut lines = Vec::new();
    if let Some(arr) = mobile
        .as_ref()
        .and_then(|m| m.get("steps"))
        .and_then(Value::as_array)
    {
        for s in arr {
            let action = s.get("action").and_then(Value::as_str).unwrap_or("");
            let text = s.get("text").and_then(Value::as_str).unwrap_or("");
            let label = s.get("label").and_then(Value::as_str).unwrap_or("");
            match action {
                "assert_text"
                    if !text.is_empty()
                        && s.get("timeoutMs").and_then(Value::as_u64).unwrap_or(8000) == 8000 =>
                {
                    lines.push(format!("assert_text: {}", text));
                }
                "assert_not_text" if !text.is_empty() => {
                    lines.push(format!("assert_not_text: {}", text))
                }
                "tap_text" if !text.is_empty() => lines.push(format!("tap_text: {}", text)),
                "type_text" if !text.is_empty() => lines.push(format!("type_text: {}", text)),
                "screenshot" => lines.push(format!("screenshot: {}", label)),
                "wait" => lines.push(format!(
                    "wait: {}",
                    s.get("ms").and_then(Value::as_u64).unwrap_or(1000)
                )),
                _ => lines.push(s.to_string()),
            }
        }
    }
    lines.join("\n")
}

pub fn mobile_str(mobile: &Option<Value>, key: &str) -> String {
    mobile
        .as_ref()
        .and_then(|m| m.get(key))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

pub fn mobile_with_str(mobile: &Option<Value>, key: &str, value: &str) -> Value {
    let mut map = mobile
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_else(|| {
            let mut m = serde_json::Map::new();
            m.insert("platform".into(), json!("ios"));
            m
        });
    let v = value.trim();
    if v.is_empty() {
        map.remove(key);
    } else {
        map.insert(key.to_string(), json!(v));
    }
    Value::Object(map)
}

pub fn mobile_with_steps(mobile: &Option<Value>, steps: Vec<Value>) -> Value {
    let mut map = mobile
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_else(|| {
            let mut m = serde_json::Map::new();
            m.insert("platform".into(), json!("ios"));
            m
        });
    map.insert("steps".into(), Value::Array(steps));
    Value::Object(map)
}

pub fn mobile_steps_from_text(text: &str) -> Vec<Value> {
    parse_mobile_steps_text(text)
}

// ---------- Canvas geometry (logical graph coordinates; shared by painter and hit-test) ----------

pub fn bezier_controls(x1: f64, y1: f64, x2: f64, y2: f64) -> ((f64, f64), (f64, f64)) {
    let span = (x2 - x1).abs();
    if span > LAYER_GAP_X * 0.72 {
        // Skip-layer edge: arch cleanly through the inter-row channel above the higher row
        // (midpoint lands at base_top - 19.0, exact center of the 38px channel below the 112px-tall row above).
        let base_top = y1.min(y2) - NODE_H * 0.5;
        let cy = base_top - 44.0;
        let dx = x2 - x1;
        ((x1 + dx * 0.28, cy), (x2 - dx * 0.28, cy))
    } else {
        let dx = span.max(56.0) * 0.6;
        ((x1 + dx, y1), (x2 - dx, y2))
    }
}

pub fn cubic_point(
    p0: (f64, f64),
    c1: (f64, f64),
    c2: (f64, f64),
    p3: (f64, f64),
    t: f64,
) -> (f64, f64) {
    let u = 1.0 - t;
    let b0 = u * u * u;
    let b1 = 3.0 * u * u * t;
    let b2 = 3.0 * u * t * t;
    let b3 = t * t * t;
    (
        b0 * p0.0 + b1 * c1.0 + b2 * c2.0 + b3 * p3.0,
        b0 * p0.1 + b1 * c1.1 + b2 * c2.1 + b3 * p3.1,
    )
}

pub fn edge_polyline(x1: f64, y1: f64, x2: f64, y2: f64, segments: usize) -> Vec<(f64, f64)> {
    let (c1, c2) = bezier_controls(x1, y1, x2, y2);
    let n = segments.max(4);
    (0..=n)
        .map(|i| cubic_point((x1, y1), c1, c2, (x2, y2), i as f64 / n as f64))
        .collect()
}

fn dist_to_segment(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len2 = dx * dx + dy * dy;
    if len2 <= 1e-9 {
        return ((p.0 - a.0).powi(2) + (p.1 - a.1).powi(2)).sqrt();
    }
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0);
    let proj = (a.0 + t * dx, a.1 + t * dy);
    ((p.0 - proj.0).powi(2) + (p.1 - proj.1).powi(2)).sqrt()
}

pub fn point_to_polyline_dist(p: (f64, f64), pts: &[(f64, f64)]) -> f64 {
    let mut best = f64::INFINITY;
    for w in pts.windows(2) {
        let d = dist_to_segment(p, w[0], w[1]);
        if d < best {
            best = d;
        }
    }
    best
}

pub fn hit_test_edge(
    positions: &HashMap<String, (f64, f64)>,
    nodes: &[StudioNodeSpec],
    gx: f64,
    gy: f64,
    max_dist: f64,
) -> Option<(String, String)> {
    let mut best: Option<(f64, String, String)> = None;
    for n in nodes {
        let Some(&(x2, y2)) = positions.get(&n.id) else {
            continue;
        };
        for d in &n.depends_on {
            let Some(&(x1, y1)) = positions.get(d.as_str()) else {
                continue;
            };
            let pts = edge_polyline(x1 + NODE_W, y1 + NODE_H / 2.0, x2, y2 + NODE_H / 2.0, 32);
            let dist = point_to_polyline_dist((gx, gy), &pts);
            if dist <= max_dist {
                if best.as_ref().map(|b| dist < b.0).unwrap_or(true) {
                    best = Some((dist, d.clone(), n.id.clone()));
                }
            }
        }
    }
    best.map(|(_, f, t)| (f, t))
}

pub fn zoom_at(
    pan_x: f64,
    pan_y: f64,
    zoom: f64,
    factor: f64,
    anchor_sx: f64,
    anchor_sy: f64,
) -> (f64, f64, f64) {
    let new_zoom = (zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
    let gx = (anchor_sx - pan_x) / zoom;
    let gy = (anchor_sy - pan_y) / zoom;
    let new_pan_x = anchor_sx - gx * new_zoom;
    let new_pan_y = anchor_sy - gy * new_zoom;
    (new_pan_x, new_pan_y, new_zoom)
}

pub fn focus_pan(
    node_x: f64,
    node_y: f64,
    viewport_w: f64,
    viewport_h: f64,
    zoom: f64,
) -> (f64, f64) {
    let cx = node_x + NODE_W / 2.0;
    let cy = node_y + NODE_H / 2.0;
    (viewport_w / 2.0 - cx * zoom, viewport_h / 2.0 - cy * zoom)
}

pub fn fit_viewport(
    positions: &HashMap<String, (f64, f64)>,
    viewport_w: f64,
    viewport_h: f64,
) -> (f64, f64, f64) {
    if positions.is_empty() {
        return (24.0, 24.0, 1.0);
    }
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &(x, y) in positions.values() {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x + NODE_W);
        max_y = max_y.max(y + NODE_H);
    }
    let bw = (max_x - min_x).max(NODE_W);
    let bh = (max_y - min_y).max(NODE_H);
    let vw = viewport_w.max(200.0);
    let vh = viewport_h.max(200.0);
    let zoom = ((vw - 100.0) / bw)
        .min((vh - 100.0) / bh)
        .clamp(MIN_ZOOM, 1.0);
    let pan_x = (vw - bw * zoom) / 2.0 - min_x * zoom;
    let pan_y = (vh - bh * zoom) / 2.0 - min_y * zoom;
    (pan_x, pan_y, zoom)
}

pub fn interpolate_preview(text: &str, goal: &str, cwd: &str, id: &str, title: &str) -> String {
    text.replace("{{goal}}", goal)
        .replace("{{task.goal}}", goal)
        .replace("{{task.cwd}}", cwd)
        .replace("{{node.id}}", id)
        .replace("{{node.title}}", title)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(id: &str, kind: &str, deps: &[&str]) -> StudioNodeSpec {
        let mut s = make_starter_node(id, kind);
        s.title = format!("节点{}", id);
        s.depends_on = deps.iter().map(|s| s.to_string()).collect();
        if kind == "command" {
            s.command = Some(format!("echo {}", id));
        }
        s
    }

    #[test]
    fn connect_rejects_self_dup_and_cycle_allows_dag_branch() {
        let mut nodes = vec![
            n("a", "command", &[]),
            n("b", "command", &["a"]),
            n("c", "command", &["b"]),
        ];
        assert!(
            connect_nodes(&mut nodes, "c", "a").is_err(),
            "c->a cycle rejected"
        );
        assert!(
            connect_nodes(&mut nodes, "a", "a").is_err(),
            "self loop rejected"
        );
        assert!(
            connect_nodes(&mut nodes, "a", "b").is_err(),
            "duplicate edge rejected"
        );
        assert!(
            connect_nodes(&mut nodes, "a", "c").is_ok(),
            "transitive shortcut a->c is acyclic and allowed"
        );
        assert_eq!(nodes[2].depends_on, vec!["b".to_string(), "a".to_string()]);
        assert!(disconnect_nodes(&mut nodes, "a", "c"));
        assert!(
            !disconnect_nodes(&mut nodes, "a", "c"),
            "second remove no-op"
        );
    }

    #[test]
    fn remove_bypass_and_manual_disconnect_preserved() {
        let mut nodes = vec![
            n("a", "command", &[]),
            n("b", "command", &["a"]),
            n("c", "command", &["b"]),
        ];
        let mut pos = HashMap::from([
            ("a".into(), (0.0, 0.0)),
            ("b".into(), (200.0, 0.0)),
            ("c".into(), (400.0, 0.0)),
        ]);
        let preview = remove_node_preview_text(&nodes, "b");
        assert!(
            preview.contains("c 的新依赖将变为：a"),
            "preview: {}",
            preview
        );
        remove_node_bypass(&mut nodes, &mut pos, "b", false).unwrap();
        assert_eq!(nodes.len(), 2);
        assert_eq!(
            nodes.iter().find(|x| x.id == "c").unwrap().depends_on,
            vec!["a".to_string()]
        );
        assert!(!pos.contains_key("b"));

        let mut locked = n("lk", "command", &[]);
        locked.locked = Some(true);
        let mut nl = vec![n("a", "command", &[]), locked];
        assert!(remove_node_bypass(&mut nl, &mut pos, "lk", false).is_err());
        assert!(remove_node_bypass(&mut nl, &mut pos, "lk", true).is_ok());
    }

    #[test]
    fn rename_syncs_all_dependents_and_checks_collisions() {
        let mut nodes = vec![
            n("a", "command", &[]),
            n("b", "command", &["a"]),
            n("c", "command", &["a", "b"]),
        ];
        assert!(rename_node(&mut nodes, "a", "b").is_err());
        assert!(rename_node(&mut nodes, "a", "bad id").is_err());
        rename_node(&mut nodes, "a", "core").unwrap();
        assert_eq!(nodes[1].depends_on, vec!["core".to_string()]);
        assert_eq!(
            nodes[2].depends_on,
            vec!["core".to_string(), "b".to_string()]
        );
    }

    #[test]
    fn auto_layout_layers_and_barycenter_reduces_crossings() {
        let nodes = vec![
            n("x", "command", &[]),
            n("y", "command", &[]),
            n("m1", "command", &["x", "y"]),
            n("m2", "command", &["y"]),
            n("z", "command", &["m1", "m2"]),
        ];
        let lay = auto_layout(&nodes);
        assert_eq!(lay.len(), 5);
        let x0 = lay["x"].0;
        let x1 = lay["m1"].0;
        let x2 = lay["z"].0;
        assert!(x0 < x1 && x1 < x2, "layers strictly left to right");
        assert_eq!(
            lay["m1"].1,
            lay["m2"].1 - ROW_GAP_Y,
            "same layer vertical spacing ROW_GAP_Y"
        );
    }

    #[test]
    fn layout_positions_complete_and_drops_stale() {
        let nodes = vec![n("a", "command", &[]), n("b", "command", &["a"])];
        let v = json!({ "nodes": { "a": {"x": 333, "y": 444}, "dead": {"x": 1, "y": 2} }, "panX": 10, "panY": 20, "zoom": 0.8 });
        let pos = positions_from_layout(&nodes, &v);
        assert_eq!(pos["a"], (333.0, 444.0));
        assert!(!pos.contains_key("dead"));
        assert!(pos.contains_key("b"));
        let (px, py, z) = pan_zoom_from_layout(&v);
        assert_eq!((px, py, z), (10.0, 20.0, 0.8));
        let lv = layout_value(&pos, &nodes, px, py, z);
        assert_eq!(lv["nodes"]["a"]["x"], 333.0);
    }

    #[test]
    fn patterns_insert_acyclic_and_wire_after_anchors() {
        let mut nodes = vec![n("impl", "agent", &[])];
        let mut pos = HashMap::from([("impl".into(), (40.0, 60.0))]);
        let added = insert_pattern(&mut nodes, &mut pos, "fanout", &["impl".into()]).unwrap();
        assert_eq!(added.len(), 3);
        let v = local_validate(
            &nodes,
            3,
            "/tmp",
            &["cargo test".into()],
            &[],
            false,
            "instance",
        );
        assert!(v.ok, "pattern graph must validate: {:?}", v.errors);
        let c = nodes
            .iter()
            .find(|x| x.id == *added.last().unwrap())
            .unwrap();
        assert_eq!(c.depends_on.len(), 2);
        assert!(pos[&c.id].0 > 40.0);
        assert!(insert_pattern(&mut nodes, &mut pos, "repair", &[]).is_ok());
        assert!(insert_pattern(&mut nodes, &mut pos, "release", &[]).is_ok());
    }

    #[test]
    fn local_validate_matches_server_rule_shapes() {
        let bare = StudioNodeSpec {
            id: "c".into(),
            title: "复验".into(),
            kind: "command".into(),
            ..Default::default()
        };
        let v_tpl = local_validate(&[bare.clone()], 3, "/tmp", &[], &[], false, "template");
        assert!(
            v_tpl.ok,
            "template missing command is hint not error: {:?}",
            v_tpl.errors
        );
        assert!(
            v_tpl
                .hints
                .iter()
                .any(|h| h.code == "command_inherits_verify")
        );
        assert!(
            v_tpl.warnings.is_empty(),
            "non-optional command node IS an independent verify anchor: {:?}",
            v_tpl.warnings
        );

        let v_inst = local_validate(&[bare], 3, "/tmp", &[], &[], false, "instance");
        assert!(
            !v_inst.ok
                && v_inst
                    .errors
                    .iter()
                    .any(|e| e.code == "command_missing_command")
        );
        let v_inst_parent = local_validate(
            &[bare_cmd()],
            3,
            "/tmp",
            &["cargo test".into()],
            &[],
            false,
            "instance",
        );
        assert!(v_inst_parent.ok);

        let agent_only = vec![n("a", "agent", &[])];
        let v_ag = local_validate(
            &agent_only,
            3,
            "/tmp",
            &["cargo test".into()],
            &[],
            false,
            "instance",
        );
        assert!(
            v_ag.ok
                && v_ag
                    .warnings
                    .iter()
                    .any(|w| w.code == "no_independent_verify")
        );
    }

    fn bare_cmd() -> StudioNodeSpec {
        StudioNodeSpec {
            id: "c".into(),
            title: "复验".into(),
            kind: "command".into(),
            ..Default::default()
        }
    }

    #[test]
    fn diff_and_exec_changed_semantics() {
        let a = n("a", "command", &[]);
        let mut b = a.clone();
        b.locked = Some(true);
        assert!(changed_fields(&a, &b).contains(&"locked".to_string()));
        assert!(
            !exec_params_changed(&a, &b),
            "locked toggle alone must not require rerun"
        );
        let mut c = a.clone();
        c.command = Some("cargo test".into());
        assert!(exec_params_changed(&a, &c));
        let d = compute_local_diff(&[a], &[c]);
        assert_eq!(d.modified.len(), 1);
        assert!(d.detail_lines()[0].contains("执行命令"));
    }

    #[test]
    fn mobile_steps_roundtrip_lossless_for_supported_forms() {
        let steps = vec![
            json!({"action": "tap_text", "text": "登录"}),
            json!({"action": "assert_text", "text": "欢迎", "timeoutMs": 8000}),
            json!({"action": "wait", "ms": 1500}),
            json!({"action": "screenshot", "label": "home"}),
            json!({"action": "custom_action", "foo": 1}),
        ];
        let m = Some(json!({ "platform": "ios", "steps": steps }));
        let text = mobile_steps_to_text(&m);
        let parsed = mobile_steps_from_text(&text);
        assert_eq!(
            Value::Array(steps),
            Value::Array(parsed),
            "round trip text: {}",
            text
        );
        let m2 = mobile_with_str(&None, "scheme", "MyApp");
        assert_eq!(mobile_str(&Some(m2), "scheme"), "MyApp");
    }

    #[test]
    fn geometry_hit_test_zoom_fit_and_focus_math() {
        // Straight-ish horizontal edge from (0+NODE_W, 56) to (400, 56): y constant at 56 because c1.y==y1 and c2.y==y2.
        let positions = HashMap::from([("a".into(), (0.0, 0.0)), ("b".into(), (400.0, 0.0))]);
        let nodes = vec![n("a", "command", &[]), n("b", "command", &["a"])];
        let hit = hit_test_edge(&positions, &nodes, 260.0, 56.0 + 2.0, 8.0);
        assert_eq!(hit, Some(("a".to_string(), "b".to_string())));
        assert_eq!(
            hit_test_edge(&positions, &nodes, 260.0, 56.0 + 80.0, 8.0),
            None
        );

        let (px, py, z) = zoom_at(100.0, 50.0, 1.0, 1.25, 300.0, 200.0);
        // Point under cursor (300,200) maps to same graph point (200,150) at new zoom 1.25:
        assert!(((300.0 - px) / z - 200.0).abs() < 1e-9);
        assert!(((200.0 - py) / z - 150.0).abs() < 1e-9);
        assert!((z - 1.25).abs() < 1e-9);

        let (fpx, fpy) = focus_pan(0.0, 0.0, 800.0, 600.0, 1.0);
        assert!(((0.0 + NODE_W / 2.0) * 1.0 + fpx - 400.0).abs() < 1e-9);
        assert!(((0.0 + NODE_H / 2.0) * 1.0 + fpy - 300.0).abs() < 1e-9);

        let one = HashMap::from([("only".into(), (500.0, 500.0))]);
        let (ox, oy, oz) = fit_viewport(&one, 800.0, 600.0);
        assert!(
            ((500.0 + NODE_W / 2.0) * oz + ox - 400.0).abs() < 1e-6,
            "fit centers node horizontally"
        );
        assert!(
            ((500.0 + NODE_H / 2.0) * oz + oy - 300.0).abs() < 1e-6,
            "fit centers node vertically"
        );
    }

    #[test]
    fn cycle_unreachable_and_leaf_ids() {
        let nodes = vec![
            n("a", "command", &[]),
            n("b", "command", &["a"]),
            n("c", "command", &["a"]),
            n("d", "command", &["b", "c"]),
        ];
        assert_eq!(leaf_ids(&nodes), vec!["d".to_string()]);
        assert!(reachable_upstream_from(&nodes, "d", "a"));
        assert!(!reachable_upstream_from(&nodes, "a", "d"));
        assert_eq!(downstream_closure_local(&nodes, "a").len(), 3);
    }

    #[test]
    fn skip_layer_edge_arches_into_inter_row_channel() {
        let port_y = 56.0 + NODE_H * 0.5;
        let (c1, c2) = bezier_controls(276.0, port_y, 616.0, port_y);
        let mid = cubic_point((276.0, port_y), c1, c2, (616.0, port_y), 0.5);
        assert!(
            (mid.1 - 37.0).abs() < 1.5,
            "arch peak must sit in channel midpoint y=37 (channel 18..56), got {}",
            mid.1
        );
        let (ac1, _) = bezier_controls(276.0, port_y, 332.0, port_y);
        assert_eq!(
            ac1.1, port_y,
            "adjacent layer port-to-port span 56 stays straight S-curve without arch"
        );
        let hit = hit_test_edge(
            &HashMap::from([
                ("a".into(), (48.0, 56.0)),
                ("c".into(), (616.0, 56.0)),
                ("b".into(), (332.0, 56.0)),
            ]),
            &[
                n("a", "command", &[]),
                n("c", "command", &["a"]),
                n("b", "command", &["a"]),
            ],
            mid.0,
            mid.1,
            8.0,
        );
        assert!(hit.is_some(), "arch curve point is clickable for its edge");
    }

    #[test]
    fn find_free_pos_never_stacks_new_nodes_on_existing_children() {
        let mut pos = HashMap::from([
            ("impl".into(), (48.0, 56.0)),
            ("verify".into(), (332.0, 56.0)),
        ]);
        let f1 = find_free_pos(&pos, (332.0, 56.0));
        assert_ne!(f1, (332.0, 56.0), "colliding desired position must move");
        assert!(!rects_overlap(f1, (332.0, 56.0), 18.0));
        assert!(
            (f1.0 - 336.0).abs() < 0.01,
            "stays in same parallel column snapped to 12px grid: {}",
            f1.0
        );
        pos.insert("new".into(), f1);
        let f2 = find_free_pos(&pos, (332.0, 56.0));
        assert!(
            !rects_overlap(f2, f1, 18.0) && !rects_overlap(f2, (332.0, 56.0), 18.0),
            "multiple adds all find distinct free slots"
        );
    }

    #[test]
    fn interpolate_matches_placeholders() {
        assert_eq!(
            interpolate_preview("{{goal}}@{{task.cwd}}", "G", "/c", "i", "t"),
            "G@/c"
        );
    }
}
