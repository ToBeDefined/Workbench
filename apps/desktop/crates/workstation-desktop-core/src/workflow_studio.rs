use crate::geometry::{LAYER_GAP_X, NODE_H, NODE_W, snap_grid};
use crate::studio_bridge::{StudioNodeSpec, dedup_strings};
use serde_json::{Value, json};
use std::collections::HashMap;

pub const STUDIO_UNDO_COALESCE_WINDOW_MS: u64 = 1000;
pub const STUDIO_UNDO_MAX_ENTRIES: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RevealOutcome {
    NoChange,
    Pan { pan_x: f64, pan_y: f64 },
    FitCanvas,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct StudioRuntimeRow {
    pub status: String,
    pub attempt: i64,
    pub summary: String,
    pub child_task_id: String,
    pub child_status: Option<String>,
    pub child_open_gates: i64,
    pub blocked_by_child_gate: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct StudioSnapshot {
    pub nodes: Vec<StudioNodeSpec>,
    pub positions: HashMap<String, (f64, f64)>,
    pub name: String,
    pub max_parallel: String,
}

#[derive(Debug, Default)]
pub struct StudioUndoHistory {
    pub undo: Vec<StudioSnapshot>,
    pub redo: Vec<StudioSnapshot>,
    coalesce_tag: String,
    coalesce_at_ms: u64,
}

impl StudioUndoHistory {
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.reset_coalesce();
    }

    pub fn reset_coalesce(&mut self) {
        self.coalesce_tag.clear();
        self.coalesce_at_ms = 0;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Push a snapshot onto the undo stack, coalescing consecutive `"field:*"` edits
    /// with the same tag within `STUDIO_UNDO_COALESCE_WINDOW_MS`.
    /// Returns `true` if a new snapshot was pushed, or `false` if coalesced.
    pub fn push(&mut self, tag: &str, now_ms: u64, snap: StudioSnapshot) -> bool {
        if tag.starts_with("field:") {
            if self.coalesce_tag == tag
                && now_ms.saturating_sub(self.coalesce_at_ms) < STUDIO_UNDO_COALESCE_WINDOW_MS
            {
                self.coalesce_at_ms = now_ms;
                return false;
            }
            self.coalesce_tag = tag.to_string();
            self.coalesce_at_ms = now_ms;
        } else {
            self.reset_coalesce();
        }
        self.undo.push(snap);
        if self.undo.len() > STUDIO_UNDO_MAX_ENTRIES {
            self.undo.remove(0);
        }
        self.redo.clear();
        true
    }

    pub fn undo(&mut self, current: StudioSnapshot) -> Option<StudioSnapshot> {
        let prev = self.undo.pop()?;
        self.redo.push(current);
        self.reset_coalesce();
        Some(prev)
    }

    pub fn redo(&mut self, current: StudioSnapshot) -> Option<StudioSnapshot> {
        let next = self.redo.pop()?;
        self.undo.push(current);
        self.reset_coalesce();
        Some(next)
    }
}

pub fn filter_selection_after_snapshot(
    nodes: &[StudioNodeSpec],
    selected_node: &str,
    selected_edge: Option<&(String, String)>,
) -> (String, Option<(String, String)>) {
    let next_node = if !selected_node.is_empty() && nodes.iter().any(|n| n.id == selected_node) {
        selected_node.to_string()
    } else {
        String::new()
    };
    let next_edge = selected_edge.and_then(|(f, t)| {
        let still = nodes.iter().any(|n| n.id == *t && n.depends_on.contains(f));
        if still {
            Some((f.clone(), t.clone()))
        } else {
            None
        }
    });
    (next_node, next_edge)
}

pub fn is_studio_doc_dirty(
    nodes: &[StudioNodeSpec],
    base_nodes: &[StudioNodeSpec],
    name: &str,
    base_name: &str,
    max_parallel: &str,
    base_max_parallel: &str,
) -> bool {
    nodes != base_nodes || name != base_name || max_parallel != base_max_parallel
}

pub fn desired_pos_for_new_node(
    positions: &HashMap<String, (f64, f64)>,
    anchor_ids: &[String],
    pan_x: f64,
    pan_y: f64,
    zoom: f64,
    viewport_w: f64,
    viewport_h: f64,
) -> (f64, f64) {
    let anchor_pts: Vec<(f64, f64)> = anchor_ids
        .iter()
        .filter_map(|a| positions.get(a).copied())
        .collect();
    if anchor_pts.is_empty() {
        if positions.is_empty() {
            let z = zoom.max(0.2);
            return (
                snap_grid((viewport_w * 0.35 - pan_x) / z),
                snap_grid((viewport_h * 0.35 - pan_y) / z),
            );
        }
        let max_x = positions.values().map(|p| p.0).fold(0.0f64, f64::max);
        let min_y = positions
            .values()
            .map(|p| p.1)
            .fold(f64::INFINITY, f64::min);
        return (max_x + LAYER_GAP_X, min_y.max(48.0));
    }
    let max_x = anchor_pts
        .iter()
        .map(|p| p.0)
        .fold(f64::NEG_INFINITY, f64::max);
    let avg_y = anchor_pts.iter().map(|p| p.1).sum::<f64>() / anchor_pts.len() as f64;
    (max_x + LAYER_GAP_X, avg_y)
}

#[allow(clippy::too_many_arguments)]
pub fn compute_reveal_node_outcome(
    gx: f64,
    gy: f64,
    positions: &HashMap<String, (f64, f64)>,
    pan_x: f64,
    pan_y: f64,
    zoom: f64,
    viewport_w: f64,
    viewport_h: f64,
) -> RevealOutcome {
    let z = zoom.max(0.2);
    let mut npx = pan_x;
    let mut npy = pan_y;
    let sx = pan_x + gx * z;
    let sy = pan_y + gy * z;
    if sx + NODE_W * z > viewport_w - 28.0 {
        npx = viewport_w - (gx + NODE_W) * z - 36.0;
    }
    if gx * z + npx < 24.0 {
        npx = 24.0 - gx * z;
    }
    if sy + NODE_H * z > viewport_h - 24.0 {
        npy = viewport_h - (gy + NODE_H) * z - 32.0;
    }
    if gy * z + npy < 16.0 {
        npy = 16.0 - gy * z;
    }
    let min_gx = positions
        .values()
        .map(|p| p.0)
        .fold(f64::INFINITY, f64::min);
    if min_gx.is_finite() && npx + min_gx * z < 16.0 {
        return RevealOutcome::FitCanvas;
    }
    if (npx - pan_x).abs() > 0.5 || (npy - pan_y).abs() > 0.5 {
        RevealOutcome::Pan {
            pan_x: npx,
            pan_y: npy,
        }
    } else {
        RevealOutcome::NoChange
    }
}

pub fn build_studio_spec_value(
    nodes: &[StudioNodeSpec],
    graph_name: &str,
    fallback_name: &str,
    max_parallel: &str,
) -> Value {
    let mp = max_parallel.trim().parse::<i64>().unwrap_or(3).clamp(1, 16);
    let name = if graph_name.trim().is_empty() {
        fallback_name.to_string()
    } else {
        graph_name.to_string()
    };
    let mut clean_nodes: Vec<StudioNodeSpec> = nodes
        .iter()
        .cloned()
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
        "graphVersion": 1,
        "nodes": clean_nodes,
    })
}

pub fn build_studio_layout_value(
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

pub fn normalize_max_parallel_input(mp: &str) -> Option<String> {
    let trimmed = mp.trim();
    let v = trimmed.parse::<usize>().ok()?;
    if (1..=16).contains(&v) {
        Some(trimmed.to_string())
    } else {
        None
    }
}

pub fn normalize_optional_text(v: &str) -> Option<String> {
    if v.trim().is_empty() {
        None
    } else {
        Some(v.to_string())
    }
}

pub fn insert_goal_placeholder(cur: &str) -> String {
    if cur.trim().is_empty() {
        "{{goal}}".to_string()
    } else {
        format!("{}\n任务目标：{{{{goal}}}}", cur.trim_end())
    }
}

pub fn is_timeout_input_invalid(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return false;
    }
    match t.parse::<u64>() {
        Ok(v) => !(10..=14_400).contains(&v),
        Err(_) => true,
    }
}

pub fn clamp_auto_retry_input(val: &str) -> Option<u32> {
    val.trim().parse::<u32>().ok().map(|v| v.min(5))
}

pub fn is_valid_on_failure(val: &str) -> bool {
    matches!(val, "gate" | "skip" | "fail")
}

pub fn instance_graph_display_name(name: &str, graph_version: i64) -> String {
    if name.trim().is_empty() {
        format!("任务工作流（图 v{graph_version}）")
    } else {
        name.to_string()
    }
}

pub fn instance_max_parallel_str(max_parallel: usize) -> String {
    if max_parallel > 0 {
        max_parallel.to_string()
    } else {
        "3".to_string()
    }
}

pub fn instance_runtime_row_key(node_id: &str, id: &str) -> String {
    if node_id.is_empty() {
        id.to_string()
    } else {
        node_id.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec_node(id: &str, kind: &str, deps: &[&str]) -> StudioNodeSpec {
        StudioNodeSpec {
            id: id.into(),
            title: id.into(),
            kind: kind.into(),
            depends_on: deps.iter().map(|s| (*s).to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn desired_pos_for_new_node_covers_empty_unanchored_and_anchored_cases() {
        let empty = HashMap::new();
        let (x, y) = desired_pos_for_new_node(&empty, &[], 20.0, 10.0, 1.0, 1000.0, 600.0);
        assert_eq!((x, y), (snap_grid(330.0), snap_grid(200.0)));

        // Non-empty canvas with no valid anchors places to the right of max_x and at max(min_y, 48.0).
        let pos = HashMap::from([("a".into(), (100.0, 20.0)), ("b".into(), (300.0, 120.0))]);
        let (x2, y2) =
            desired_pos_for_new_node(&pos, &["missing".into()], 0.0, 0.0, 1.0, 1000.0, 600.0);
        assert_eq!(x2, 300.0 + LAYER_GAP_X);
        assert_eq!(y2, 48.0);

        // Anchored placement uses max_x of anchors + LAYER_GAP_X and average y of anchors.
        let (x3, y3) = desired_pos_for_new_node(
            &pos,
            &["a".into(), "b".into()],
            0.0,
            0.0,
            1.0,
            1000.0,
            600.0,
        );
        assert_eq!(x3, 300.0 + LAYER_GAP_X);
        assert_eq!(y3, 70.0);
    }

    #[test]
    fn compute_reveal_node_outcome_handles_no_change_pan_and_fit_canvas_fallback() {
        let pos = HashMap::from([("root".into(), (40.0, 40.0))]);
        // Already visible inside viewport -> NoChange.
        assert_eq!(
            compute_reveal_node_outcome(40.0, 40.0, &pos, 24.0, 24.0, 1.0, 1000.0, 700.0),
            RevealOutcome::NoChange
        );

        // Off-screen to the right while root still stays >= 16px after panning -> Pan.
        let wide_pos = HashMap::from([
            ("root".into(), (300.0, 40.0)),
            ("leaf".into(), (900.0, 40.0)),
        ]);
        let outcome =
            compute_reveal_node_outcome(900.0, 40.0, &wide_pos, 0.0, 0.0, 1.0, 1000.0, 700.0);
        match outcome {
            RevealOutcome::Pan { pan_x, pan_y } => {
                assert!((pan_x - (1000.0 - (900.0 + NODE_W) - 36.0)).abs() < 1e-6);
                assert!((pan_y - 0.0).abs() < 1e-6);
            }
            other => panic!("expected Pan, got {other:?}"),
        }

        // Graph wider than viewport -> FitCanvas fallback so leftmost node is not cut off.
        let overflow_pos =
            HashMap::from([("root".into(), (0.0, 40.0)), ("far".into(), (1200.0, 40.0))]);
        assert_eq!(
            compute_reveal_node_outcome(1200.0, 40.0, &overflow_pos, 24.0, 24.0, 1.0, 800.0, 600.0),
            RevealOutcome::FitCanvas
        );
    }

    #[test]
    fn undo_history_coalescing_boundaries_truncation_and_selection_filtering() {
        let mut h = StudioUndoHistory::default();
        assert!(!h.can_undo());
        assert!(!h.can_redo());

        let s0 = StudioSnapshot {
            name: "s0".into(),
            ..Default::default()
        };
        let s1 = StudioSnapshot {
            name: "s1".into(),
            ..Default::default()
        };
        let s2 = StudioSnapshot {
            name: "s2".into(),
            ..Default::default()
        };

        // First field edit pushes.
        assert!(h.push("field:title", 1000, s0.clone()));
        // Same field tag within 999 ms coalesces (returns false, updates timestamp).
        assert!(!h.push("field:title", 1999, s1.clone()));
        assert_eq!(h.undo.len(), 1);
        // Exactly 1000 ms after last coalesced timestamp pushes a new entry.
        assert!(h.push("field:title", 2999, s1.clone()));
        assert_eq!(h.undo.len(), 2);
        // Different field tag pushes immediately.
        assert!(h.push("field:goal", 3010, s2.clone()));
        assert_eq!(h.undo.len(), 3);

        // Undo & redo roundtrip.
        let cur = StudioSnapshot {
            name: "cur".into(),
            ..Default::default()
        };
        let popped = h.undo(cur.clone()).unwrap();
        assert_eq!(popped.name, "s2");
        assert!(h.can_redo());
        let redone = h.redo(popped).unwrap();
        assert_eq!(redone.name, "cur");
        assert!(!h.can_redo());

        // 50-entry truncation cap.
        for i in 0..60 {
            h.push(
                "",
                4000 + i,
                StudioSnapshot {
                    name: format!("n{i}"),
                    ..Default::default()
                },
            );
        }
        assert_eq!(h.undo.len(), STUDIO_UNDO_MAX_ENTRIES);
        assert_eq!(h.undo.first().unwrap().name, "n10");
        assert_eq!(h.undo.last().unwrap().name, "n59");

        // Selection filtering drops missing nodes and broken edges.
        let nodes = vec![
            spec_node("a", "command", &[]),
            spec_node("b", "command", &["a"]),
        ];
        assert_eq!(
            filter_selection_after_snapshot(&nodes, "a", Some(&("a".into(), "b".into()))),
            ("a".into(), Some(("a".into(), "b".into())))
        );
        assert_eq!(
            filter_selection_after_snapshot(&nodes, "gone", Some(&("a".into(), "gone".into()))),
            (String::new(), None)
        );

        // Dirty checks.
        assert!(!is_studio_doc_dirty(&nodes, &nodes, "w", "w", "3", "3"));
        assert!(is_studio_doc_dirty(&nodes, &nodes, "w2", "w", "3", "3"));
        assert!(is_studio_doc_dirty(&nodes, &nodes, "w", "w", "4", "3"));
        assert!(is_studio_doc_dirty(&nodes, &nodes[..1], "w", "w", "3", "3"));
    }

    #[test]
    fn build_studio_spec_and_layout_normalize_nodes_and_clamp_parallelism() {
        let mut gate = spec_node("  g1 ", "gate", &[" a ", "a", "", "b"]);
        gate.auto_retry = Some(4);
        let cmd = spec_node(" a ", "command", &[]);
        let spec = build_studio_spec_value(&[cmd.clone(), gate], "   ", "Fallback", "99");
        assert_eq!(spec["name"], "Fallback");
        assert_eq!(spec["maxParallel"], 16);
        assert_eq!(spec["graphVersion"], 1);
        let nodes = spec["nodes"].as_array().unwrap();
        assert_eq!(nodes[0]["id"], "a");
        assert_eq!(nodes[1]["id"], "g1");
        assert_eq!(nodes[1]["dependsOn"], json!(["a", "b"]));
        assert_eq!(nodes[1]["autoRetry"], 0);

        let low = build_studio_spec_value(&[], "Named", "Ignored", "0");
        assert_eq!(low["name"], "Named");
        assert_eq!(low["maxParallel"], 1);

        let invalid = build_studio_spec_value(&[], "Named", "Ignored", "abc");
        assert_eq!(invalid["maxParallel"], 3);

        let pos = HashMap::from([("a".into(), (12.0, 24.0)), ("orphan".into(), (99.0, 99.0))]);
        let layout =
            build_studio_layout_value(&pos, &[spec_node("a", "command", &[])], 10.0, 20.0, 0.8);
        assert_eq!(layout["panX"], 10.0);
        assert_eq!(layout["panY"], 20.0);
        assert_eq!(layout["zoom"], 0.8);
        assert_eq!(layout["nodes"]["a"], json!({"x": 12.0, "y": 24.0}));
        assert!(layout["nodes"].get("orphan").is_none());
    }

    #[test]
    fn inspector_normalization_and_instance_row_helpers() {
        assert_eq!(normalize_max_parallel_input(" 4 "), Some("4".into()));
        assert_eq!(normalize_max_parallel_input("0"), None);
        assert_eq!(normalize_max_parallel_input("17"), None);
        assert_eq!(normalize_max_parallel_input("abc"), None);

        assert_eq!(normalize_optional_text("   "), None);
        assert_eq!(normalize_optional_text(" run "), Some(" run ".into()));

        assert_eq!(insert_goal_placeholder("  "), "{{goal}}");
        assert_eq!(
            insert_goal_placeholder("Step 1  "),
            "Step 1\n任务目标：{{goal}}"
        );

        assert!(!is_timeout_input_invalid(""));
        assert!(!is_timeout_input_invalid("10"));
        assert!(!is_timeout_input_invalid("14400"));
        assert!(is_timeout_input_invalid("9"));
        assert!(is_timeout_input_invalid("14401"));
        assert!(is_timeout_input_invalid("xyz"));

        assert_eq!(clamp_auto_retry_input("2"), Some(2));
        assert_eq!(clamp_auto_retry_input("99"), Some(5));
        assert_eq!(clamp_auto_retry_input("bad"), None);

        assert!(is_valid_on_failure("gate"));
        assert!(is_valid_on_failure("skip"));
        assert!(is_valid_on_failure("fail"));
        assert!(!is_valid_on_failure("retry"));

        assert_eq!(instance_graph_display_name("", 3), "任务工作流（图 v3）");
        assert_eq!(instance_graph_display_name("Custom", 3), "Custom");
        assert_eq!(instance_max_parallel_str(0), "3");
        assert_eq!(instance_max_parallel_str(6), "6");
        assert_eq!(instance_runtime_row_key("", "id_1"), "id_1");
        assert_eq!(instance_runtime_row_key("node_1", "id_1"), "node_1");
    }
}
