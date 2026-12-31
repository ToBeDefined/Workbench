use std::collections::HashMap;

pub fn minimap_jump_pan(
    positions: &HashMap<String, (f64, f64)>,
    node_w: f64,
    node_h: f64,
    local_x: f64,
    local_y: f64,
    vw: f64,
    vh: f64,
    zoom: f64,
) -> (f64, f64) {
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
