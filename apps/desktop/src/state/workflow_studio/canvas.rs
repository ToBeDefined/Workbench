use super::StudioDragState;
use crate::state::*;
use crate::studio_model as m;
use workstation_desktop_core::ModalKind;

impl Store {
    pub(super) fn studio_desired_pos_for_new(&self, anchor_ids: &[String]) -> (f64, f64) {
        let s = &self.wf_studio;
        let pos = s.positions.get();
        let anchor_pts: Vec<(f64, f64)> = anchor_ids
            .iter()
            .filter_map(|a| pos.get(a).copied())
            .collect();
        if anchor_pts.is_empty() {
            if pos.is_empty() {
                let vp = s.viewport.get();
                let z = vp.zoom.max(0.2);
                return (
                    m::snap_grid((s.viewport_w.get() * 0.35 - vp.pan_x) / z),
                    m::snap_grid((s.viewport_h.get() * 0.35 - vp.pan_y) / z),
                );
            }
            let max_x = pos.values().map(|p| p.0).fold(0.0f64, f64::max);
            let min_y = pos.values().map(|p| p.1).fold(f64::INFINITY, f64::min);
            return (max_x + m::LAYER_GAP_X, min_y.max(48.0));
        }
        let max_x = anchor_pts
            .iter()
            .map(|p| p.0)
            .fold(f64::NEG_INFINITY, f64::max);
        let avg_y = anchor_pts.iter().map(|p| p.1).sum::<f64>() / anchor_pts.len() as f64;
        (max_x + m::LAYER_GAP_X, avg_y)
    }

    pub(super) fn reveal_node_on_canvas(&self, gx: f64, gy: f64) {
        let s = &self.wf_studio;
        let vp = s.viewport.get();
        let z = vp.zoom.max(0.2);
        let vw = s.viewport_w.get();
        let vh = s.viewport_h.get();
        let pan_x = vp.pan_x;
        let pan_y = vp.pan_y;
        let mut npx = pan_x;
        let mut npy = pan_y;
        let sx = pan_x + gx * z;
        let sy = pan_y + gy * z;
        if sx + m::NODE_W * z > vw - 28.0 {
            npx = vw - (gx + m::NODE_W) * z - 36.0;
        }
        if gx * z + npx < 24.0 {
            npx = 24.0 - gx * z;
        }
        if sy + m::NODE_H * z > vh - 24.0 {
            npy = vh - (gy + m::NODE_H) * z - 32.0;
        }
        if gy * z + npy < 16.0 {
            npy = 16.0 - gy * z;
        }
        let min_gx = s
            .positions
            .get()
            .values()
            .map(|p| p.0)
            .fold(f64::INFINITY, f64::min);
        if min_gx.is_finite() && npx + min_gx * z < 16.0 {
            // Whole graph is wider than current viewport at this zoom: fit all nodes instead of cutting off leftmost cards/ports.
            self.studio_fit_canvas();
            return;
        }
        if (npx - pan_x).abs() > 0.5 || (npy - pan_y).abs() > 0.5 {
            self.studio_set_viewport_canonical(npx, npy, vp.zoom);
        }
    }

    pub fn studio_add_node_of_kind(&self, kind: &str) {
        let s = &self.wf_studio;
        self.push_studio_undo("");
        let selected = s.selected_node.get();
        let cur_nodes = s.nodes.get();
        let anchor_ids = if !selected.is_empty() && m::node_exists(&cur_nodes, &selected) {
            vec![selected.clone()]
        } else {
            m::leaf_ids(&cur_nodes)
        };
        let mut nodes = cur_nodes;
        let mut pos = s.positions.get();
        let at = self.studio_desired_pos_for_new(&anchor_ids);
        match m::add_palette_node(&mut nodes, &mut pos, kind, &anchor_ids, at) {
            Ok(new_id) => {
                let new_gxy = pos.get(&new_id).copied().unwrap_or(at);
                s.nodes.set(nodes);
                s.positions.set(pos);
                self.studio_mutate_ui(|c| {
                    c.selected_node = new_id.clone();
                    c.selected_edge = None;
                    if c.right_tab != "props" {
                        c.right_tab = "props".into();
                    }
                    c.connect_from.clear();
                });
                self.after_studio_doc_change(true);
                self.reveal_node_on_canvas(new_gxy.0, new_gxy.1);
                self.schedule_studio_layout_save();
                s.layout_dirty.set(true);
                self.sync_selected_form();
                self.set_notice(
                    format!("已添加{}节点 {}", m::node_kind_label_zh(kind), new_id),
                    "ok",
                );
            }
            Err(e) => {
                self.set_notice(e, "warn");
            }
        }
    }

    pub fn studio_drop_palette_on_canvas(&self, kind: &str, local_x: f64, local_y: f64) {
        let s = &self.wf_studio;
        self.push_studio_undo("");
        let vp = s.viewport.get();
        let pan_x = vp.pan_x;
        let pan_y = vp.pan_y;
        let z = vp.zoom.max(0.2);
        let gx = (local_x - pan_x) / z - m::NODE_W * 0.5;
        let gy = (local_y - pan_y) / z - m::NODE_H * 0.5;
        let selected = s.selected_node.get();
        let cur_nodes = s.nodes.get();
        let anchor_ids = if !selected.is_empty() && m::node_exists(&cur_nodes, &selected) {
            vec![selected]
        } else {
            Vec::new()
        };
        let mut nodes = cur_nodes;
        let mut pos = s.positions.get();
        match m::add_palette_node(&mut nodes, &mut pos, kind, &anchor_ids, (gx, gy)) {
            Ok(new_id) => {
                s.nodes.set(nodes);
                s.positions.set(pos);
                self.studio_mutate_ui(|c| {
                    c.selected_node = new_id;
                    c.selected_edge = None;
                    c.connect_from.clear();
                });
                self.after_studio_doc_change(true);
                s.layout_dirty.set(true);
                self.schedule_studio_layout_save();
                self.sync_selected_form();
            }
            Err(e) => {
                self.infra.studio_history.lock().unwrap().undo.pop();
                self.set_notice(e, "warn");
            }
        }
    }

    pub fn studio_insert_pattern(&self, pattern_id: &str) {
        let s = &self.wf_studio;
        self.push_studio_undo("");
        let selected = s.selected_node.get();
        let mut nodes = s.nodes.get();
        let mut pos = s.positions.get();
        let anchor_ids = if !selected.is_empty() && m::node_exists(&nodes, &selected) {
            vec![selected]
        } else {
            m::leaf_ids(&nodes)
        };
        match m::insert_pattern(&mut nodes, &mut pos, pattern_id, &anchor_ids) {
            Ok(added) => {
                s.nodes.set(nodes);
                s.positions.set(pos);
                self.studio_mutate_ui(|c| {
                    if let Some(last) = added.last() {
                        c.selected_node = last.clone();
                    }
                    c.selected_edge = None;
                    c.connect_from.clear();
                    c.right_tab = "props".into();
                });
                self.after_studio_doc_change(true);
                s.layout_dirty.set(true);
                self.schedule_studio_layout_save();
                self.sync_selected_form();
                self.set_notice(
                    format!(
                        "已插入编排积木（新增 {} 个节点，可继续微调后保存）",
                        added.len()
                    ),
                    "ok",
                );
            }
            Err(e) => {
                self.infra.studio_history.lock().unwrap().undo.pop();
                self.set_notice(e, "warn");
            }
        }
    }

    pub fn studio_node_press(&self, id: &str) {
        let s = &self.wf_studio;
        let from = s.connect_from.get();
        if !from.is_empty() {
            if from == id {
                self.studio_mutate_ui(|c| c.connect_from.clear());
                return;
            }
            self.studio_connect_nodes_action(&from, id);
            return;
        }
        self.flush_studio_local_validation_if_pending();
        self.studio_mutate_ui(|c| {
            c.selected_node = id.to_string();
            c.selected_edge = None;
            c.right_tab = "props".into();
        });
        self.sync_selected_form();
    }

    pub fn studio_select_node_silent(&self, id: &str) {
        self.flush_studio_local_validation_if_pending();
        self.studio_mutate_ui(|c| {
            c.selected_node = id.to_string();
            c.selected_edge = None;
            c.right_tab = "props".into();
        });
        self.sync_selected_form();
    }

    pub fn studio_port_out_press(&self, id: &str) {
        let s = &self.wf_studio;
        if s.connect_from.get() == id {
            self.studio_mutate_ui(|c| c.connect_from.clear());
            return;
        }
        self.studio_mutate_ui(|c| {
            c.connect_from = id.to_string();
            c.selected_edge = None;
        });
        self.set_notice(
            format!(
                "连线起点：「{}」→ 请点击目标节点或其左侧圆点完成连线（Esc 取消）",
                id
            ),
            "info",
        );
    }

    pub fn studio_port_in_press(&self, id: &str) {
        let s = &self.wf_studio;
        if s.connect_from.get().is_empty() {
            self.flush_studio_local_validation_if_pending();
            self.studio_mutate_ui(|c| {
                c.selected_node = id.to_string();
                c.selected_edge = None;
            });
            self.sync_selected_form();
            return;
        }
        let from = s.connect_from.get();
        self.studio_connect_nodes_action(&from, id);
    }

    pub fn studio_connect_nodes_action(&self, from: &str, to: &str) {
        let s = &self.wf_studio;
        let mut nodes = s.nodes.get();
        match m::connect_nodes(&mut nodes, from, to) {
            Ok(()) => {
                self.push_studio_undo("");
                s.nodes.set(nodes);
                self.studio_mutate_ui(|c| {
                    c.connect_from.clear();
                    c.selected_node = to.to_string();
                    c.selected_edge = None;
                    c.right_tab = "props".into();
                });
                self.after_studio_doc_change(true);
                self.sync_selected_form();
                self.set_notice(
                    format!("已连线 {} → {}（{}）", from, to, "保存/发布后生效"),
                    "ok",
                );
            }
            Err(msg) => {
                self.studio_mutate_ui(|c| c.connect_from = from.to_string());
                self.set_notice(msg, "warn");
            }
        }
    }

    pub fn studio_remove_edge(&self, from: &str, to: &str) {
        let s = &self.wf_studio;
        let mut nodes = s.nodes.get();
        if m::disconnect_nodes(&mut nodes, from, to) {
            self.push_studio_undo("");
            s.nodes.set(nodes);
            if s.selected_edge.get().as_ref() == Some(&(from.to_string(), to.to_string())) {
                self.studio_mutate_ui(|c| c.selected_edge = None);
            }
            self.after_studio_doc_change(true);
        }
    }

    pub fn studio_delete_selected_edge(&self) {
        if let Some((f, t)) = self.wf_studio.selected_edge.get() {
            self.studio_remove_edge(&f, &t);
            self.set_notice(format!("已删除连线 {} → {}", f, t), "ok");
        }
    }

    pub fn studio_canvas_press(&self, local_x: f64, local_y: f64) {
        let s = &self.wf_studio;
        if !s.connect_from.get().is_empty() {
            self.studio_mutate_ui(|c| c.connect_from.clear());
            return;
        }
        let vp = s.viewport.get();
        let pan_x = vp.pan_x;
        let pan_y = vp.pan_y;
        let z = vp.zoom.max(0.2);
        let gx = (local_x - pan_x) / z;
        let gy = (local_y - pan_y) / z;
        let hit = m::hit_test_edge(&s.positions.get(), &s.nodes.get(), gx, gy, 9.0 / z);
        if let Some((f, t)) = hit {
            self.studio_mutate_ui(|c| {
                c.selected_edge = Some((f, t));
                c.selected_node.clear();
                c.right_tab = "props".into();
            });
        } else {
            self.studio_mutate_ui(|c| {
                c.selected_edge = None;
                c.selected_node.clear();
            });
        }
    }

    pub fn studio_escape_action(&self) -> bool {
        self.studio_escape_action_in_window("main")
    }

    pub fn studio_has_blocking_modal(&self) -> bool {
        self.studio_has_blocking_modal_in_window(&self.studio_window_hint())
    }

    pub fn studio_shortcut_delete(&self) {
        self.studio_shortcut_delete_in_window("main");
    }

    pub fn studio_request_remove_node(&self, id: &str) {
        let s = &self.wf_studio;
        let nodes = s.nodes.get();
        if !m::node_exists(&nodes, id) {
            self.set_notice("该节点已不在画布中", "warn");
            return;
        }
        s.remove_node_id.set(id.to_string());
        s.remove_node_preview
            .set(m::remove_node_preview_text(&nodes, id));
        self.studio_open_modal_core(ModalKind::RemoveNode);
    }

    pub fn studio_confirm_remove_node(&self) {
        let s = &self.wf_studio;
        let id = s.remove_node_id.get();
        let mut nodes = s.nodes.get();
        let mut pos = s.positions.get();
        self.push_studio_undo("");
        match m::remove_node_bypass(&mut nodes, &mut pos, &id, true) {
            Ok(_) => {
                s.nodes.set(nodes);
                s.positions.set(pos);
                let cleared_node = s.selected_node.get() == id;
                self.studio_mutate_ui(|c| {
                    if c.selected_node == id {
                        c.selected_node.clear();
                    }
                    if let Some((f, t)) = &c.selected_edge
                        && (f == &id || t == &id)
                    {
                        c.selected_edge = None;
                    }
                    if c.connect_from == id {
                        c.connect_from.clear();
                    }
                });
                if cleared_node {
                    self.sync_selected_form();
                }
                self.studio_close_modal_core(ModalKind::RemoveNode);
                self.after_studio_doc_change(true);
                s.layout_dirty.set(true);
                self.schedule_studio_layout_save();
                self.set_notice(
                    format!("已从画布移除节点 {}（应用/发布后线上生效）", id),
                    "ok",
                );
            }
            Err(e) => {
                self.infra.studio_history.lock().unwrap().undo.pop();
                self.studio_close_modal_core(ModalKind::RemoveNode);
                self.set_notice(e, "warn");
            }
        }
    }

    pub fn studio_auto_layout_nodes(&self) {
        self.push_studio_undo("");
        let s = &self.wf_studio;
        let new_pos = m::auto_layout(&s.nodes.get());
        s.positions.set(new_pos);
        self.recompute_studio_dirty();
        self.studio_on_local_doc_edited(true);
        if s.mode.get() == "template"
            && !s.current_tpl_builtin.get()
            && !s.current_tpl_id.get().is_empty()
        {
            self.infra
                .studio_autosave_due_ms
                .store(now_ms() + 1200, Ordering::SeqCst);
        }
        s.layout_dirty.set(true);
        self.schedule_studio_layout_save();
        self.studio_fit_canvas();
        self.set_notice("已按依赖层级自动排版（连线拓扑不变）", "ok");
    }

    pub fn studio_zoom_step(&self, factor: f64) {
        let s = &self.wf_studio;
        let vp = s.viewport.get();
        let (px, py, z) = m::zoom_at(
            vp.pan_x,
            vp.pan_y,
            vp.zoom,
            factor,
            s.viewport_w.get() * 0.5,
            s.viewport_h.get() * 0.5,
        );
        self.studio_set_viewport_canonical(px, py, z);
    }

    pub fn studio_zoom_reset(&self) {
        let s = &self.wf_studio;
        let z = s.viewport.get().zoom;
        if z.abs() < 1e-6 {
            return;
        }
        self.studio_zoom_step(1.0 / z);
    }

    pub fn studio_zoom_to(&self, target: f64) {
        let s = &self.wf_studio;
        let z = s.viewport.get().zoom.max(0.05);
        self.studio_zoom_step(target / z);
    }

    pub fn studio_wheel(&self, dx: f32, dy: f32, is_zoom: bool, local_x: f64, local_y: f64) {
        let s = &self.wf_studio;
        let vp = s.viewport.get();
        if is_zoom {
            let factor = (-(dy as f64) * 0.004).exp().clamp(0.82, 1.22);
            let (px, py, z) = m::zoom_at(vp.pan_x, vp.pan_y, vp.zoom, factor, local_x, local_y);
            self.studio_set_viewport_canonical(px, py, z);
        } else if dx != 0.0 || dy != 0.0 {
            self.studio_set_viewport_canonical(vp.pan_x - dx as f64, vp.pan_y - dy as f64, vp.zoom);
        }
    }

    pub fn studio_begin_node_drag(&self, id: &str, page_x: f64, page_y: f64) {
        let s = &self.wf_studio;
        let vp = s.viewport.get();
        let (ox, oy) = s.positions.get().get(id).copied().unwrap_or((0.0, 0.0));
        *self.infra.studio_drag.lock().unwrap() = Some(StudioDragState {
            node_id: id.to_string(),
            is_pan: false,
            start_px: page_x,
            start_py: page_y,
            last_px: page_x,
            last_py: page_y,
            orig_x: ox,
            orig_y: oy,
            orig_pan_x: vp.pan_x,
            orig_pan_y: vp.pan_y,
            moved: false,
            pushed_undo: false,
        });
    }

    pub fn studio_begin_canvas_pan(&self, page_x: f64, page_y: f64) {
        let s = &self.wf_studio;
        let vp = s.viewport.get();
        *self.infra.studio_drag.lock().unwrap() = Some(StudioDragState {
            node_id: String::new(),
            is_pan: true,
            start_px: page_x,
            start_py: page_y,
            last_px: page_x,
            last_py: page_y,
            orig_x: 0.0,
            orig_y: 0.0,
            orig_pan_x: vp.pan_x,
            orig_pan_y: vp.pan_y,
            moved: false,
            pushed_undo: false,
        });
    }

    pub fn studio_mouse_move(
        &self,
        page_x: f64,
        page_y: f64,
        local_x: f64,
        local_y: f64,
        shift: bool,
    ) {
        let s = &self.wf_studio;
        let vp = s.viewport.get();
        let pan_x = vp.pan_x;
        let pan_y = vp.pan_y;
        let z = vp.zoom.max(0.2);
        if !s.connect_from.get().is_empty() {
            s.cursor_g
                .set(((local_x - pan_x) / z, (local_y - pan_y) / z));
        }
        let mut drag_opt = self.infra.studio_drag.lock().unwrap();
        let Some(d) = drag_opt.as_mut() else { return };
        d.last_px = page_x;
        d.last_py = page_y;
        if d.is_pan {
            let nx = d.orig_pan_x + (page_x - d.start_px);
            let ny = d.orig_pan_y + (page_y - d.start_py);
            if (nx - d.orig_pan_x).abs() + (ny - d.orig_pan_y).abs() > 3.0 {
                d.moved = true;
            }
            if (nx - pan_x).abs() > 1e-6 || (ny - pan_y).abs() > 1e-6 {
                self.studio_set_viewport_canonical(nx, ny, vp.zoom);
            }
        } else if !d.node_id.is_empty() {
            let dx = page_x - d.start_px;
            let dy = page_y - d.start_py;
            if dx.abs() + dy.abs() < 2.5 {
                return;
            }
            let gx = if shift {
                d.orig_x + dx / z
            } else {
                m::snap_grid(d.orig_x + dx / z)
            };
            let gy = if shift {
                d.orig_y + dy / z
            } else {
                m::snap_grid(d.orig_y + dy / z)
            };
            let unchanged = s
                .positions
                .get()
                .get(&d.node_id)
                .map(|&(cx, cy)| (cx - gx).abs() < 1e-6 && (cy - gy).abs() < 1e-6)
                .unwrap_or(false);
            if unchanged {
                return;
            }
            d.moved = true;
            if !d.pushed_undo {
                d.pushed_undo = true;
                self.push_studio_undo("");
            }
            let nid = d.node_id.clone();
            s.positions.update(|map| {
                map.insert(nid, (gx, gy));
            });
            if s.mode.get() == "instance" {
                if !s.layout_dirty.get() {
                    s.layout_dirty.set(true);
                }
            } else if !s.draft_dirty.get() {
                s.draft_dirty.set(true);
            }
        }
    }

    pub fn studio_drag_end(&self) {
        let had = self.infra.studio_drag.lock().unwrap().take();
        if let Some(d) = had
            && d.moved
        {
            let s = &self.wf_studio;
            s.undo_epoch.update(|n| *n += 1);
            if !d.is_pan && !d.node_id.is_empty() {
                if s.selected_node.get() == d.node_id {
                    self.sync_selected_pos_inputs();
                }
                if s.mode.get() == "instance" {
                    if !s.layout_dirty.get() {
                        s.layout_dirty.set(true);
                    }
                    self.schedule_studio_layout_save();
                } else {
                    self.studio_on_local_doc_edited(true);
                    if !s.current_tpl_builtin.get() && !s.current_tpl_id.get().is_empty() {
                        self.infra
                            .studio_autosave_due_ms
                            .store(now_ms() + 1200, Ordering::SeqCst);
                    }
                }
            }
        }
    }

    pub fn studio_pan_by(&self, dx: f64, dy: f64) {
        if !dx.is_finite() || !dy.is_finite() || (dx.abs() < 1e-6 && dy.abs() < 1e-6) {
            return;
        }
        let s = &self.wf_studio;
        let vp = s.viewport.get();
        let nx = (vp.pan_x + dx).clamp(-100_000.0, 100_000.0);
        let ny = (vp.pan_y + dy).clamp(-100_000.0, 100_000.0);
        if (nx - vp.pan_x).abs() < 1e-6 && (ny - vp.pan_y).abs() < 1e-6 {
            return;
        }
        self.studio_set_viewport_canonical(nx, ny, vp.zoom);
    }

    pub(super) fn commit_selected_node_pos(
        &self,
        nx: f64,
        ny: f64,
        undo_tag: &str,
        sync_inputs: bool,
    ) {
        if !nx.is_finite() || !ny.is_finite() {
            return;
        }
        let s = &self.wf_studio;
        let id = s.selected_node.get();
        if id.is_empty() || !m::node_exists(&s.nodes.get(), &id) {
            return;
        }
        let nx = nx.clamp(-100_000.0, 100_000.0);
        let ny = ny.clamp(-100_000.0, 100_000.0);
        let unchanged = s
            .positions
            .get()
            .get(&id)
            .map(|&(cx, cy)| (cx - nx).abs() < 1e-6 && (cy - ny).abs() < 1e-6)
            .unwrap_or(false);
        if unchanged {
            if sync_inputs {
                self.sync_selected_pos_inputs();
            }
            return;
        }
        self.push_studio_undo(undo_tag);
        let nid = id.clone();
        s.positions.update(|map| {
            map.insert(nid, (nx, ny));
        });
        if s.mode.get() == "instance" {
            if !s.layout_dirty.get() {
                s.layout_dirty.set(true);
            }
            self.schedule_studio_layout_save();
        } else {
            if !s.draft_dirty.get() {
                s.draft_dirty.set(true);
            }
            if !s.layout_dirty.get() {
                s.layout_dirty.set(true);
            }
            self.studio_on_local_doc_edited(true);
            if !s.current_tpl_builtin.get() && !s.current_tpl_id.get().is_empty() {
                self.infra
                    .studio_autosave_due_ms
                    .store(now_ms() + 1200, Ordering::SeqCst);
            }
        }
        if sync_inputs {
            self.sync_selected_pos_inputs();
        }
    }

    pub fn studio_nudge_selected_node(&self, dx: f64, dy: f64, snap: bool) {
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        let s = &self.wf_studio;
        let id = s.selected_node.get();
        if id.is_empty() || !m::node_exists(&s.nodes.get(), &id) {
            return;
        }
        let (cx, cy) = s.positions.get().get(&id).copied().unwrap_or((40.0, 40.0));
        let nx = if snap { m::snap_grid(cx + dx) } else { cx + dx };
        let ny = if snap { m::snap_grid(cy + dy) } else { cy + dy };
        self.commit_selected_node_pos(nx, ny, "", true);
    }

    pub fn studio_set_selected_node_pos(&self, x: f64, y: f64) {
        self.commit_selected_node_pos(x, y, "", true);
    }

    pub fn studio_all_edges(&self) -> Vec<(String, String)> {
        let mut edges = Vec::new();
        for n in self.wf_studio.nodes.get() {
            for dep in n.depends_on {
                edges.push((dep, n.id.clone()));
            }
        }
        edges
    }

    pub fn studio_select_edge(&self, from: &str, to: &str) {
        let s = &self.wf_studio;
        let exists = s
            .nodes
            .get()
            .iter()
            .any(|n| n.id == to && n.depends_on.iter().any(|d| d == from));
        if !exists {
            return;
        }
        self.studio_mutate_ui(|c| {
            c.connect_from.clear();
            c.selected_node.clear();
            c.selected_edge = Some((from.to_string(), to.to_string()));
            c.right_tab = "props".into();
        });
        self.sync_selected_form();
    }

    pub fn studio_cycle_edge(&self, delta: isize) {
        let s = &self.wf_studio;
        let edges = self.studio_all_edges();
        if edges.is_empty() {
            self.studio_mutate_ui(|c| c.selected_edge = None);
            return;
        }
        let len = edges.len() as isize;
        let next_idx = match s.selected_edge.get() {
            Some(cur) => {
                if let Some(pos) = edges.iter().position(|e| *e == cur) {
                    (pos as isize + delta).rem_euclid(len) as usize
                } else if delta < 0 {
                    edges.len() - 1
                } else {
                    0
                }
            }
            None => {
                if delta < 0 {
                    edges.len() - 1
                } else {
                    0
                }
            }
        };
        let (from, to) = &edges[next_idx];
        self.studio_select_edge(from, to);
    }

    pub fn studio_cycle_node(&self, delta: isize) {
        let s = &self.wf_studio;
        let nodes = s.nodes.get();
        if nodes.is_empty() {
            return;
        }
        let len = nodes.len() as isize;
        let cur_id = s.selected_node.get();
        let next_idx = if cur_id.is_empty() {
            if delta < 0 { nodes.len() - 1 } else { 0 }
        } else if let Some(pos) = nodes.iter().position(|n| n.id == cur_id) {
            (pos as isize + delta).rem_euclid(len) as usize
        } else if delta < 0 {
            nodes.len() - 1
        } else {
            0
        };
        self.studio_mutate_ui(|c| c.connect_from.clear());
        let next_id = nodes[next_idx].id.clone();
        self.studio_focus_node_on_canvas(&next_id);
    }

    pub fn studio_focus_node_on_canvas(&self, id: &str) {
        let s = &self.wf_studio;
        if let Some(&(x, y)) = s.positions.get().get(id) {
            let vp = s.viewport.get();
            let (px, py) = m::focus_pan(x, y, s.viewport_w.get(), s.viewport_h.get(), vp.zoom);
            self.studio_set_viewport_canonical(px, py, vp.zoom);
        }
        self.studio_select_node_silent(id);
    }

    pub fn studio_locate_issue(&self, node_id: &str) {
        if node_id.is_empty() {
            return;
        }
        let s = &self.wf_studio;
        let focus = s.positions.get().get(node_id).copied().map(|(x, y)| {
            let vp = s.viewport.get();
            let (px, py) = m::focus_pan(x, y, s.viewport_w.get(), s.viewport_h.get(), vp.zoom);
            (px, py, vp.zoom)
        });
        self.studio_mutate_ui(|c| {
            c.selected_node = node_id.to_string();
            c.selected_edge = None;
            if let Some((px, py, z)) = focus {
                c.pan_x = px;
                c.pan_y = py;
                c.zoom = z;
            }
        });
        self.sync_selected_form();
    }
}
