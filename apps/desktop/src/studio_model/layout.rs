//! Desktop canvas layout, viewport serialization, and edge hit-testing.

use super::{
    LAYER_GAP_X, MAX_ZOOM, MIN_ZOOM, NODE_H, NODE_W, ROW_GAP_Y, StudioNodeSpec, edge_polyline,
    point_to_polyline_dist, snap_grid, topo_layers_local,
};
use serde_json::{Value, json};
use std::collections::HashMap;

pub(super) fn rects_overlap(a: (f64, f64), b: (f64, f64), margin: f64) -> bool {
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
    let max_x = positions.values().map(|p| p.0).fold(0.0f64, f64::max);
    (snap_grid(max_x + LAYER_GAP_X), snap_grid(desired.1))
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
        for layer in layers.iter_mut().skip(1) {
            let mut scored: Vec<(f64, usize, String)> = Vec::new();
            for (ii, id) in layer.iter().enumerate() {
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
            *layer = new_layer;
        }
        for li in (0..layers.len().saturating_sub(1)).rev() {
            let next_layer = &layers[li + 1];
            let mut scored: Vec<(f64, usize, String)> = Vec::new();
            for (ii, id) in layers[li].iter().enumerate() {
                let mut sum = 0.0;
                let mut cnt = 0.0;
                for dn_id in next_layer {
                    if let Some(dn) = nodes.iter().find(|x| &x.id == dn_id)
                        && dn.depends_on.iter().any(|d| d == id)
                        && let Some(&pi) = pos_idx.get(dn_id.as_str())
                    {
                        sum += pi as f64;
                        cnt += 1.0;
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
            if dist <= max_dist && best.as_ref().map(|b| dist < b.0).unwrap_or(true) {
                best = Some((dist, d.clone(), n.id.clone()));
            }
        }
    }
    best.map(|(_, f, t)| (f, t))
}
