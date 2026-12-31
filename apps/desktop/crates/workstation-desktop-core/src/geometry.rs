use std::collections::HashMap;

pub const NODE_W: f64 = 228.0;
pub const NODE_H: f64 = 112.0;
pub const LAYER_GAP_X: f64 = 284.0;
pub const ROW_GAP_Y: f64 = 150.0;
pub const GRID_SNAP: f64 = 12.0;
pub const MIN_ZOOM: f64 = 0.6;
pub const MAX_ZOOM: f64 = 1.6;

pub fn snap_grid(v: f64) -> f64 {
    (v / GRID_SNAP).round() * GRID_SNAP
}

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

pub fn minimap_jump_pan(
    positions: &HashMap<String, (f64, f64)>,
    node_size: (f64, f64),
    local: (f64, f64),
    viewport: (f64, f64),
    zoom: f64,
) -> (f64, f64) {
    let (node_w, node_h) = node_size;
    let (local_x, local_y) = local;
    let (vw, vh) = viewport;
    if positions.is_empty() {
        return (vw * 0.5, vh * 0.5);
    }
    let mut min_x = 0.0f64;
    let mut min_y = 0.0f64;
    let mut max_x = 400.0f64;
    let mut max_y = 300.0f64;
    for (x, y) in positions.values() {
        min_x = min_x.min(*x);
        min_y = min_y.min(*y);
        max_x = max_x.max(*x + node_w);
        max_y = max_y.max(*y + node_h);
    }
    let bw = (max_x - min_x).max(1.0);
    let bh = (max_y - min_y).max(1.0);
    let sc = (136.0_f64 / bw).min(76.0_f64 / bh);
    let off_x = (136.0 - bw * sc) * 0.5 - min_x * sc;
    let off_y = (76.0 - bh * sc) * 0.5 - min_y * sc;
    let gx = (local_x - off_x) / sc;
    let gy = (local_y - off_y) / sc;
    (vw * 0.5 - gx * zoom, vh * 0.5 - gy * zoom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_focus_fit_and_snap_math() {
        assert_eq!(snap_grid(19.0), 24.0);
        let (px, py, z) = zoom_at(100.0, 50.0, 1.0, 1.25, 300.0, 200.0);
        assert!(((300.0 - px) / z - 200.0).abs() < 1e-9);
        assert!(((200.0 - py) / z - 150.0).abs() < 1e-9);
        assert!((z - 1.25).abs() < 1e-9);

        let (fpx, fpy) = focus_pan(0.0, 0.0, 800.0, 600.0, 1.0);
        assert!(((NODE_W / 2.0) + fpx - 400.0).abs() < 1e-9);
        assert!(((NODE_H / 2.0) + fpy - 300.0).abs() < 1e-9);

        let one = HashMap::from([("only".into(), (500.0, 500.0))]);
        let (ox, oy, oz) = fit_viewport(&one, 800.0, 600.0);
        assert!(((500.0 + NODE_W / 2.0) * oz + ox - 400.0).abs() < 1e-6);
        assert!(((500.0 + NODE_H / 2.0) * oz + oy - 300.0).abs() < 1e-6);
    }
}
