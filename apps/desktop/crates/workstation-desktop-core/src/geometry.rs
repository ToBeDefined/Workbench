use std::collections::HashMap;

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

    fn approx_eq(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "expected {a} ≈ {b}");
    }

    #[test]
    fn minimap_jump_pan_empty_positions_centers_viewport() {
        let positions = HashMap::new();
        let (px, py) = minimap_jump_pan(
            &positions,
            (200.0, 100.0),
            (50.0, 20.0),
            (800.0, 600.0),
            1.0,
        );
        approx_eq(px, 400.0);
        approx_eq(py, 300.0);
    }

    #[test]
    fn minimap_jump_pan_positive_coordinates_centers_clicked_graph_point() {
        // Bounding box stays at default [0..400] x [0..300] when nodes fit within it
        let positions = HashMap::from([("a".to_string(), (100.0, 50.0))]);
        // bw=400, bh=300 => sc = min(136/400, 76/300) = 76/300
        // Clicking the exact center of the minimap (68, 38) maps to graph center (200, 150)
        let (px, py) = minimap_jump_pan(
            &positions,
            (200.0, 100.0),
            (68.0, 38.0),
            (800.0, 600.0),
            1.0,
        );
        approx_eq(px, 400.0 - 200.0);
        approx_eq(py, 300.0 - 150.0);
    }

    #[test]
    fn minimap_jump_pan_handles_negative_coordinates() {
        let positions = HashMap::from([("neg".to_string(), (-200.0, -100.0))]);
        // min_x=-200, max_x=400 => bw=600, center_x=100
        // min_y=-100, max_y=300 => bh=400, center_y=100
        // Clicking minimap center (68, 38) should map to graph center (100, 100)
        let (px, py) = minimap_jump_pan(
            &positions,
            (200.0, 100.0),
            (68.0, 38.0),
            (800.0, 600.0),
            1.0,
        );
        approx_eq(px, 400.0 - 100.0);
        approx_eq(py, 300.0 - 100.0);
    }

    #[test]
    fn minimap_jump_pan_scales_offset_with_zoom() {
        let positions = HashMap::from([("a".to_string(), (100.0, 50.0))]);
        let (px_z1, py_z1) = minimap_jump_pan(
            &positions,
            (200.0, 100.0),
            (68.0, 38.0),
            (800.0, 600.0),
            1.0,
        );
        let (px_z2, py_z2) = minimap_jump_pan(
            &positions,
            (200.0, 100.0),
            (68.0, 38.0),
            (800.0, 600.0),
            1.5,
        );
        approx_eq(px_z1, 200.0);
        approx_eq(py_z1, 150.0);
        approx_eq(px_z2, 400.0 - 200.0 * 1.5);
        approx_eq(py_z2, 300.0 - 150.0 * 1.5);
    }
}
