use super::format_min_sec;
use crate::state::Store;
use crate::studio_model as m;
use crate::theme as t;
use crate::types::status_tone;
use crate::ui_kit as k;
use nsh_core::prelude::*;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
struct MinimapJumpItem {
    id: String,
    title: String,
    selected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StudioCardItem {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub kind_label: String,
    pub subline: String,
    pub meta_line: String,
    pub depends_count: usize,
    pub selected: bool,
    pub connect_src: bool,
    pub status_text: String,
    pub status_tone: String,
    pub has_issue_err: bool,
    pub has_issue_warn: bool,
}

fn edge_color_for_node(pal: &t::Palette, from_status: &str, is_selected: bool) -> Hsla {
    if is_selected {
        return t::hsla(pal.accent);
    }
    match from_status {
        "done" => t::hsla_op(pal.ok, 0.78),
        "waiting_gate" => t::hsla_op(pal.warn, 0.85),
        "failed" => t::hsla_op(pal.bad, 0.85),
        _ => t::hsla_op(pal.accent, 0.52),
    }
}

fn paint_one_edge(
    pal: &t::Palette,
    p_in: Painter,
    from: (f64, f64),
    to: (f64, f64),
    is_sel: bool,
    from_status: &str,
) -> Painter {
    let (x1, y1) = from;
    let (x2, y2) = to;
    let mut p = p_in;
    let sx = (x1 + m::NODE_W) as f32;
    let sy = (y1 + m::NODE_H * 0.5) as f32;
    let tx = x2 as f32;
    let ty = (y2 + m::NODE_H * 0.5) as f32;
    let (c1, c2) = m::bezier_controls(
        x1 + m::NODE_W,
        y1 + m::NODE_H * 0.5,
        x2,
        y2 + m::NODE_H * 0.5,
    );
    let col = edge_color_for_node(pal, from_status, is_sel);

    if is_sel {
        p = p
            .begin_path()
            .move_to(sx, sy)
            .bezier_curve_to(
                point(px(c1.0 as f32), px(c1.1 as f32)),
                point(px(c2.0 as f32), px(c2.1 as f32)),
                point(px(tx), px(ty)),
            )
            .stroke_color(t::hsla_op(pal.accent, 0.2))
            .line_width(10.0)
            .stroke();
    }

    let dashed = from_status == "waiting_gate";
    p = p.begin_path().move_to(sx, sy).bezier_curve_to(
        point(px(c1.0 as f32), px(c1.1 as f32)),
        point(px(c2.0 as f32), px(c2.1 as f32)),
        point(px(tx), px(ty)),
    );
    if dashed {
        p = p.line_dash(&[px(7.0), px(5.0)]);
    }
    p = p
        .stroke_color(col)
        .line_width(if is_sel { 2.8 } else { 1.9 })
        .stroke();
    if dashed {
        p = p.line_dash(&[]);
    }

    let dx = (tx - c2.0 as f32).max(1.0);
    let dy = ty - c2.1 as f32;
    let len = (dx * dx + dy * dy).sqrt().max(1.0);
    let ux = dx / len;
    let uy = dy / len;
    let tip_x = tx - ux * 2.0;
    let tip_y = ty - uy * 2.0;
    let base_x = tip_x - ux * 9.5;
    let base_y = tip_y - uy * 9.5;
    let left_x = base_x - uy * 4.6;
    let left_y = base_y + ux * 4.6;
    let right_x = base_x + uy * 4.6;
    let right_y = base_y - ux * 4.6;
    p.begin_path()
        .move_to(tip_x, tip_y)
        .line_to(left_x, left_y)
        .line_to(right_x, right_y)
        .close_path()
        .fill_color(col)
        .fill()
}

fn studio_grid_painter(st: Store) -> Painter {
    let s = st.wf_studio.clone();
    let pal = t::current();
    let vp = s.viewport.get();
    let pan_x = vp.pan_x;
    let pan_y = vp.pan_y;
    let z = vp.zoom.max(0.2) as f32;
    let vw = s.viewport_w.get() as f32;
    let vh = s.viewport_h.get() as f32;

    let mut step = 28.0 * z;
    while step < 18.0 {
        step *= 2.0;
    }
    let ox = (pan_x as f32).rem_euclid(step);
    let oy = (pan_y as f32).rem_euclid(step);

    let mut p = Painter::new()
        .stroke_color(t::hsla_op(
            pal.border,
            if pal.is_light { 0.85 } else { 0.9 },
        ))
        .line_width(2.0)
        .line_dash(&[px(2.0), px(step - 2.0)]);

    if ox < vw {
        let mut gy = oy;
        while gy < vh {
            let y = gy + 1.0;
            p = p.begin_path().move_to(ox, y).line_to(vw, y).stroke();
            gy += step;
        }
    }
    p
}

fn studio_edges_painter(st: Store) -> Painter {
    let s = st.wf_studio.clone();
    let pal = t::current();
    let vp = s.viewport.get();
    let pan_x = vp.pan_x;
    let pan_y = vp.pan_y;
    let z = vp.zoom.max(0.2) as f32;
    let positions = s.positions.get();
    let nodes = s.nodes.get();
    let selected_edge = s.selected_edge.get();
    let connect_from = s.connect_from.get();
    let cursor_g = s.cursor_g.get();
    let is_instance = s.mode.get() == "instance";
    let rt = s.runtime_map.get();

    let mut p = Painter::new()
        .save()
        .translate(pan_x as f32, pan_y as f32)
        .scale(z, z);

    for n in &nodes {
        for d in &n.depends_on {
            let Some(&(x1, y1)) = positions.get(d.as_str()) else {
                continue;
            };
            let Some(&(x2, y2)) = positions.get(&n.id) else {
                continue;
            };
            let is_sel = selected_edge
                .as_ref()
                .map(|(a, b)| a == d && b == &n.id)
                .unwrap_or(false);
            let from_st = if is_instance {
                rt.get(d.as_str()).map(|r| r.status.as_str()).unwrap_or("")
            } else {
                ""
            };
            p = paint_one_edge(&pal, p, (x1, y1), (x2, y2), is_sel, from_st);
        }
    }

    // Live connect preview dashed bezier from source port to cursor.
    if !connect_from.is_empty()
        && let Some(&(x1, y1)) = positions.get(&connect_from)
    {
        let sx = (x1 + m::NODE_W) as f32;
        let sy = (y1 + m::NODE_H * 0.5) as f32;
        let ex = cursor_g.0 as f32;
        let ey = cursor_g.1 as f32;
        let (c1, c2) =
            m::bezier_controls(x1 + m::NODE_W, y1 + m::NODE_H * 0.5, cursor_g.0, cursor_g.1);
        p = p
            .begin_path()
            .move_to(sx, sy)
            .bezier_curve_to(
                point(px(c1.0 as f32), px(c1.1 as f32)),
                point(px(c2.0 as f32), px(c2.1 as f32)),
                point(px(ex), px(ey)),
            )
            .line_dash(&[px(6.0), px(4.0)])
            .stroke_color(t::hsla(pal.accent))
            .line_width(2.2)
            .stroke()
            .line_dash(&[]);
        p = p
            .begin_path()
            .arc(ex, ey, 5.0, 0.0, std::f32::consts::TAU)
            .fill_color(t::hsla(pal.accent))
            .fill();
    }

    p.restore()
}

fn minimap_painter(st: Store) -> Painter {
    let s = st.wf_studio.clone();
    let pal = t::current();
    let positions = s.positions.get();
    let nodes = s.nodes.get();
    let mut p = Painter::new();

    // Compute graph bounds of all nodes and map into a 136x76 box.
    let mut min_x = 0.0f64;
    let mut min_y = 0.0f64;
    let mut max_x = 400.0f64;
    let mut max_y = 300.0f64;
    for &(x, y) in positions.values() {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x + m::NODE_W);
        max_y = max_y.max(y + m::NODE_H);
    }
    let bw = (max_x - min_x).max(1.0);
    let bh = (max_y - min_y).max(1.0);
    let sc = (136.0 / bw).min(76.0 / bh) as f32;
    let off_x = (136.0 - (bw as f32) * sc) * 0.5 - (min_x as f32) * sc;
    let off_y = (76.0 - (bh as f32) * sc) * 0.5 - (min_y as f32) * sc;

    p = p.fill_color(t::hsla_op(pal.accent, 0.55));
    for n in &nodes {
        if let Some(&(x, y)) = positions.get(&n.id) {
            let rx = x as f32 * sc + off_x;
            let ry = y as f32 * sc + off_y;
            p = p.fill_rect(
                rx,
                ry,
                (m::NODE_W as f32 * sc).max(2.0),
                (m::NODE_H as f32 * sc).max(2.0),
            );
        }
    }
    p
}

fn minimap_jump(st: &Store, local_x: f32, local_y: f32) {
    st.studio_minimap_jump_at(local_x as f64, local_y as f64);
}

pub(super) fn canvas_area(st: Store) -> View {
    let s = st.wf_studio.clone();

    let items_src = {
        let s = s.clone();
        move || {
            let nodes = s.nodes.get();
            let sel = s.selected_node.get();
            let cf = s.connect_from.get();
            let is_inst = s.mode.get() == "instance";
            let rt = s.runtime_map.get();
            let val = s.validation.get();
            let mut err_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
            let mut warn_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
            for e in &val.errors {
                if let Some(id) = &e.node_id {
                    err_ids.insert(id.clone());
                }
            }
            for w in &val.warnings {
                if let Some(id) = &w.node_id {
                    warn_ids.insert(id.clone());
                }
            }

            nodes
                .iter()
                .map(|n| {
                    let subline = match n.kind.as_str() {
                        "command" => {
                            if let Some(c) = n.command.as_deref().filter(|s| !s.trim().is_empty()) {
                                format!("$ {}", c.replace('\n', " "))
                            } else if !n.verify_commands.is_empty() {
                                format!("$ {}", n.verify_commands[0])
                            } else {
                                "继承父任务验收命令".to_string()
                            }
                        }
                        "agent" => n
                            .goal
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .map(|g| g.lines().next().unwrap_or("").to_string())
                            .unwrap_or_else(|| "完成节点职责".into()),
                        "mobile" => {
                            let plat = m::mobile_str(&n.mobile, "platform");
                            let steps_n = n
                                .mobile
                                .as_ref()
                                .and_then(|x| x.get("steps"))
                                .and_then(Value::as_array)
                                .map(|a| a.len())
                                .unwrap_or(0);
                            format!(
                                "{} · {} 步 UI 断言",
                                if plat == "android" { "Android" } else { "iOS" },
                                steps_n
                            )
                        }
                        _ => n
                            .goal
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or("人工审批卡点")
                            .lines()
                            .next()
                            .unwrap_or("人工审批卡点")
                            .to_string(),
                    };
                    let meta_line = {
                        let mut parts = vec![format!("{}m", n.effective_timeout_sec() / 60)];
                        let ar = n.effective_auto_retry();
                        if ar > 0 {
                            parts.push(format!("↻{}", ar));
                        }
                        if n.is_locked_flag() {
                            parts.push("锁定".into());
                        }
                        if n.is_optional() {
                            parts.push("可选".into());
                        }
                        parts.join(" · ")
                    };
                    let (status_text, status_tone) = if is_inst {
                        if let Some(r) = rt.get(&n.id) {
                            if r.blocked_by_child_gate {
                                ("子门禁待裁决".to_string(), "warn".to_string())
                            } else if n.kind == "gate" && r.status == "waiting_gate" {
                                ("待审批".to_string(), "warn".to_string())
                            } else {
                                (
                                    crate::state::node_status_zh(&r.status),
                                    status_tone(&r.status).to_string(),
                                )
                            }
                        } else {
                            ("待执行".to_string(), "muted".to_string())
                        }
                    } else {
                        (String::new(), String::new())
                    };
                    StudioCardItem {
                        id: n.id.clone(),
                        title: if n.title.trim().is_empty() {
                            n.id.clone()
                        } else {
                            n.title.clone()
                        },
                        kind: n.kind.clone(),
                        kind_label: m::node_kind_label_zh(&n.kind).to_string(),
                        subline,
                        meta_line,
                        depends_count: n.depends_on.len(),
                        selected: sel == n.id,
                        connect_src: cf == n.id,
                        status_text,
                        status_tone,
                        has_issue_err: err_ids.contains(&n.id),
                        has_issue_warn: !err_ids.contains(&n.id) && warn_ids.contains(&n.id),
                    }
                })
                .collect::<Vec<StudioCardItem>>()
        }
    };

    view()
        .flex_1()
        .h_full()
        .flex_col()
        .overflow_hidden()
        .bg(t::bg())
        .child(
            view()
                .flex_1()
                .w_full()
                .relative()
                .overflow_hidden()
                .test_id("studio-canvas-area")
                .on_layout({
                    let st_v = st.clone();
                    move |b: &Bounds<Points>| {
                        let w = b.size.width.0 as f64;
                        let h = b.size.height.0 as f64;
                        st_v.studio_set_studio_viewport(w, h);
                    }
                })
                .on_mouse_move({
                    let st_m = st.clone();
                    move |e: &MouseEvent| {
                        st_m.studio_mouse_move(
                            e.page_position.x.0 as f64,
                            e.page_position.y.0 as f64,
                            e.position.x.0 as f64,
                            e.position.y.0 as f64,
                            e.modifiers.shift,
                        );
                    }
                })
                .on_mouse_up({
                    let st_m = st.clone();
                    move |_e: &MouseEvent| st_m.studio_drag_end()
                })
                .on_press_up({
                    let st_m = st.clone();
                    move |_e: &PressEvent| st_m.studio_drag_end()
                })
                .on_wheel({
                    let st_w = st.clone();
                    move |e: &WheelEvent| {
                        let d = e.delta.points(px(20.0));
                        st_w.studio_wheel(
                            d.x.0,
                            d.y.0,
                            e.modifiers.ctrl || e.modifiers.cmd,
                            e.position.x.0 as f64,
                            e.position.y.0 as f64,
                        );
                    }
                })
                .on_drop({
                    let st_d = st.clone();
                    move |e: &DragEvent| {
                        if let Some(kind) = e.value.downcast_ref::<String>() {
                            st_d.studio_drop_palette_on_canvas(
                                kind,
                                e.position.x.0 as f64,
                                e.position.y.0 as f64,
                            );
                        }
                    }
                })
                .child(
                    canvas({
                        let st_g = st.clone();
                        move || studio_grid_painter(st_g.clone())
                    })
                    .absolute()
                    .inset(px(0.0))
                    .w_full()
                    .h_full()
                    .test_id("studio-canvas-grid"),
                )
                .child(
                    canvas({
                        let st_p = st.clone();
                        move || studio_edges_painter(st_p.clone())
                    })
                    .absolute()
                    .inset(px(0.0))
                    .w_full()
                    .h_full()
                    .test_id("studio-canvas-drawing")
                    .role(AccessibilityRole::Region)
                    .label(k::sh("工作流编排画布"))
                    .on_press({
                        let st_c = st.clone();
                        move |e: &PressEvent| {
                            st_c.studio_canvas_press(e.position.x.0 as f64, e.position.y.0 as f64)
                        }
                    })
                    .on_press_down({
                        let st_c = st.clone();
                        move |e: &PressEvent| {
                            st_c.studio_begin_canvas_pan(
                                e.page_position.x.0 as f64,
                                e.page_position.y.0 as f64,
                            )
                        }
                    }),
                )
                .child(each(items_src, |item: &StudioCardItem| item.id.clone(), {
                    let st_cards = st.clone();
                    move |item: ReadSignal<StudioCardItem>, _| -> AnyElement {
                        node_card(st_cards.clone(), item).into_element()
                    }
                }))
                .child(when(
                    {
                        let sig = s.minimap_open;
                        move || sig.get() && !s.positions.get().is_empty()
                    },
                    {
                        let cb = st.clone();
                        move || {
                            let st_mm = cb.clone();
                            let st_cv = cb.clone();
                            let st_fit = cb.clone();
                            let jump_items_src = {
                                let s = cb.wf_studio.clone();
                                move || {
                                    let sel = s.selected_node.get();
                                    s.nodes
                                        .get()
                                        .into_iter()
                                        .map(|n| {
                                            let title = if n.title.trim().is_empty() {
                                                n.id.clone()
                                            } else {
                                                n.title
                                            };
                                            MinimapJumpItem {
                                                selected: sel == n.id,
                                                id: n.id,
                                                title,
                                            }
                                        })
                                        .collect::<Vec<MinimapJumpItem>>()
                                }
                            };
                            view()
                                .absolute()
                                .right(px(14.0))
                                .bottom(px(14.0))
                                .p(px(6.0))
                                .rounded(px(10.0))
                                .bg(t::card())
                                .border(px(1.0))
                                .border_color(t::border())
                                .shadow_sm()
                                .flex_row()
                                .items_stretch()
                                .gap(px(6.0))
                                .test_id("studio-minimap-overlay")
                                .role(AccessibilityRole::Region)
                                .label(k::sh("工作流缩略图与节点跳转"))
                                .child(
                                    view()
                                        .w(px(112.0))
                                        .h(px(76.0))
                                        .flex_col()
                                        .gap(px(2.0))
                                        .overflow_hidden()
                                        .child(
                                            view()
                                                .w_full()
                                                .flex_none()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(2.0))
                                                .child(
                                                    text("缩略图")
                                                        .text_size(px(10.0))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(t::text_muted())
                                                        .number_of_lines(1),
                                                )
                                                .child(
                                                    k::icon_button(
                                                        None,
                                                        "适应",
                                                        "缩略图适应画布",
                                                        k::BtnKind::Ghost,
                                                        "studio-minimap-fit",
                                                        move || st_fit.studio_fit_canvas(),
                                                    )
                                                    .px(px(4.0))
                                                    .py(px(1.0)),
                                                ),
                                        )
                                        .child(
                                            scroll()
                                                .flex_1()
                                                .w_full()
                                                .child(
                                                    view()
                                                        .w_full()
                                                        .flex_col()
                                                        .gap(px(2.0))
                                                        .role(AccessibilityRole::Group)
                                                        .label(k::sh("缩略图节点跳转列表"))
                                                        .child(each(
                                                            jump_items_src,
                                                            |item: &MinimapJumpItem| {
                                                                item.id.clone()
                                                            },
                                                            {
                                                                let st_jump = cb.clone();
                                                                move |item: ReadSignal<
                                                                    MinimapJumpItem,
                                                                >,
                                                                      _|
                                                                      -> AnyElement {
                                                                    let nid = item.get().id.clone();
                                                                    let st_j = st_jump.clone();
                                                                    k::interactive_row(
                                                                        &format!(
                                                                            "studio-minimap-jump-{}",
                                                                            nid
                                                                        ),
                                                                        move || {
                                                                            st_j.studio_focus_node_on_canvas(
                                                                                &nid,
                                                                            )
                                                                        },
                                                                    )
                                                                    .w_full()
                                                                    .px(px(4.0))
                                                                    .py(px(1.5))
                                                                    .rounded(px(4.0))
                                                                    .bg(move || {
                                                                        if item.get().selected {
                                                                            t::seg_active()
                                                                        } else {
                                                                            t::hover_tint(0.0)
                                                                        }
                                                                    })
                                                                    .border(px(1.0))
                                                                    .border_color(move || {
                                                                        if item.get().selected {
                                                                            t::accent_soft()
                                                                        } else {
                                                                            t::hover_tint(0.0)
                                                                        }
                                                                    })
                                                                    .selected(move || {
                                                                        item.get().selected
                                                                    })
                                                                    .accessibility_label(
                                                                        move || {
                                                                            Some(k::sh(format!(
                                                                                "定位到节点 {}",
                                                                                item.get().title
                                                                            )))
                                                                        },
                                                                    )
                                                                    .child(
                                                                        text(move || {
                                                                            k::sh(
                                                                                item.get()
                                                                                    .title
                                                                                    .clone(),
                                                                            )
                                                                        })
                                                                        .text_size(px(9.5))
                                                                        .text_color(move || {
                                                                            if item.get().selected {
                                                                                t::accent_soft()
                                                                            } else {
                                                                                t::text_sec()
                                                                            }
                                                                        })
                                                                        .truncate()
                                                                        .whitespace_nowrap()
                                                                        .number_of_lines(1),
                                                                    )
                                                                    .into_element()
                                                                }
                                                            },
                                                        )),
                                                ),
                                        ),
                                )
                                .child(
                                    canvas(move || minimap_painter(st_cv.clone()))
                                        .w(px(136.0))
                                        .h(px(76.0))
                                        .cursor_pointer()
                                        .test_id("studio-minimap")
                                        .role(AccessibilityRole::Image)
                                        .label(k::sh("工作流画布缩略图"))
                                        .on_press(move |e: &PressEvent| {
                                            minimap_jump(&st_mm, e.position.x.0, e.position.y.0);
                                        }),
                                )
                                .into_element()
                        }
                    },
                )),
        )
        .child(canvas_bottom_strip(st.clone()))
}

fn canvas_bottom_strip(st: Store) -> View {
    let s = st.wf_studio.clone();
    view()
        .w_full()
        .h(px(36.0))
        .flex_none()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .px(px(8.0))
        .test_id("studio-canvas-bottom-strip")
        .bg(t::bg_side())
        .border_t(px(1.0))
        .border_color(t::hairline())
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(when(
                    {
                        let sig = s.connect_from;
                        move || !sig.get().is_empty()
                    },
                    {
                        let c = st.clone();
                        move || {
                            let sc = c.clone();
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(view().flex_none().child(k::pill("连线模式", "accent")))
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .overflow_hidden()
                                        .child(
                                            text({
                                                let s = c.wf_studio.clone();
                                                move || {
                                                    let from = s.connect_from.get();
                                                    let title = s
                                                        .nodes
                                                        .get()
                                                        .into_iter()
                                                        .find(|n| n.id == from)
                                                        .map(|n| n.title)
                                                        .unwrap_or(from);
                                                    k::sh(format!(
                                                        "从「{}」→ 点击目标节点或左圆点完成",
                                                        title
                                                    ))
                                                }
                                            })
                                            .text_size(px(11.0))
                                            .text_color(t::accent_soft())
                                            .truncate()
                                            .whitespace_nowrap()
                                            .number_of_lines(1),
                                        ),
                                )
                                .child(
                                    k::btn_small(
                                        "取消 (Esc)",
                                        k::BtnKind::Ghost,
                                        "studio-cancel-connect",
                                        move || sc.studio_cancel_connect(),
                                    )
                                    .flex_none(),
                                )
                                .into_element()
                        }
                    },
                ))
                .child(when(
                    {
                        let sig = s.connect_from;
                        let esig = s.selected_edge;
                        move || sig.get().is_empty() && esig.get().is_some()
                    },
                    {
                        let c = st.clone();
                        move || {
                            let sc = c.clone();
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(view().flex_none().child(k::pill("已选连线", "accent")))
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .overflow_hidden()
                                        .child(
                                            text({
                                                let esig = c.wf_studio.selected_edge;
                                                move || {
                                                    esig.get()
                                                        .map(|(f, t)| {
                                                            k::sh(format!("{} → {}", f, t))
                                                        })
                                                        .unwrap_or_else(|| k::sh(""))
                                                }
                                            })
                                            .text_size(px(11.0))
                                            .text_color(t::text_sec())
                                            .truncate()
                                            .whitespace_nowrap()
                                            .number_of_lines(1),
                                        ),
                                )
                                .child(
                                    k::btn_small(
                                        "删除连线 (Del)",
                                        k::BtnKind::Danger,
                                        "studio-delete-edge-btn",
                                        move || sc.studio_delete_selected_edge(),
                                    )
                                    .flex_none(),
                                )
                                .into_element()
                        }
                    },
                ))
                .child(when(
                    {
                        let s = s.clone();
                        move || s.connect_from.get().is_empty() && s.selected_edge.get().is_none()
                    },
                    {
                        let s = s.clone();
                        move || {
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    text({
                                        let s = s.clone();
                                        move || {
                                            let v = s.validation.get();
                                            k::sh(format!(
                                                "{} 节点 · {} 连线 · {} 层 · 关键路径 {} · 链路超时上限 {}",
                                                v.stats.node_count,
                                                v.stats.edge_count,
                                                v.stats.layer_count,
                                                v.stats.critical_path_length,
                                                format_min_sec(v.stats.estimated_timeout_sec),
                                            ))
                                        }
                                    })
                                    .text_size(px(10.5))
                                    .font_family("SF Mono, Menlo, monospace")
                                    .text_color(t::text_muted())
                                    .truncate()
                                    .whitespace_nowrap()
                                    .number_of_lines(1),
                                )
                                .into_element()
                        }
                    },
                )),
        )
        .child(
            view()
                .flex_none()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(
                    view()
                        .flex_none()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .role(AccessibilityRole::Group)
                        .label(k::sh("画布平移控制"))
                        .child(
                            k::icon_button(
                                None,
                                "←",
                                "向左平移画布",
                                k::BtnKind::Ghost,
                                "btn-studio-pan-left",
                                {
                                    let c = st.clone();
                                    move || c.studio_pan_by(64.0, 0.0)
                                },
                            )
                            .px(px(4.0))
                            .py(px(2.0)),
                        )
                        .child(
                            k::icon_button(
                                None,
                                "↑",
                                "向上平移画布",
                                k::BtnKind::Ghost,
                                "btn-studio-pan-up",
                                {
                                    let c = st.clone();
                                    move || c.studio_pan_by(0.0, 64.0)
                                },
                            )
                            .px(px(4.0))
                            .py(px(2.0)),
                        )
                        .child(
                            k::icon_button(
                                None,
                                "↓",
                                "向下平移画布",
                                k::BtnKind::Ghost,
                                "btn-studio-pan-down",
                                {
                                    let c = st.clone();
                                    move || c.studio_pan_by(0.0, -64.0)
                                },
                            )
                            .px(px(4.0))
                            .py(px(2.0)),
                        )
                        .child(
                            k::icon_button(
                                None,
                                "→",
                                "向右平移画布",
                                k::BtnKind::Ghost,
                                "btn-studio-pan-right",
                                {
                                    let c = st.clone();
                                    move || c.studio_pan_by(-64.0, 0.0)
                                },
                            )
                            .px(px(4.0))
                            .py(px(2.0)),
                        )
                        .child(
                            k::icon_button(
                                None,
                                "◎",
                                "居中适应画布",
                                k::BtnKind::Ghost,
                                "btn-studio-pan-fit",
                                {
                                    let c = st.clone();
                                    move || c.studio_fit_canvas()
                                },
                            )
                            .px(px(4.0))
                            .py(px(2.0)),
                        ),
                )
                .child(
                    view()
                        .flex_none()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .role(AccessibilityRole::Group)
                        .label(k::sh("连线切换控制"))
                        .child(
                            k::icon_button(
                                None,
                                "‹",
                                "上一条连线",
                                k::BtnKind::Ghost,
                                "btn-studio-edge-prev",
                                {
                                    let c = st.clone();
                                    move || c.studio_cycle_edge(-1)
                                },
                            )
                            .px(px(4.0))
                            .py(px(2.0)),
                        )
                        .child(
                            k::icon_button(
                                None,
                                "›",
                                "下一条连线",
                                k::BtnKind::Ghost,
                                "btn-studio-edge-next",
                                {
                                    let c = st.clone();
                                    move || c.studio_cycle_edge(1)
                                },
                            )
                            .px(px(4.0))
                            .py(px(2.0)),
                        ),
                )
                .child(
                    k::btn_small(
                        "缩略图",
                        k::BtnKind::Ghost,
                        "btn-studio-toggle-minimap",
                        {
                            let c = st.clone();
                            move || c.studio_toggle_minimap()
                        },
                    )
                    .flex_none(),
                ),
        )
}

fn node_card(st: Store, item: ReadSignal<StudioCardItem>) -> View {
    let id = item.get().id.clone();
    let id_in = id.clone();
    let id_out = id.clone();

    let kind_tone = match item.get().kind.as_str() {
        "agent" => "accent",
        "command" => "ok",
        "mobile" => "ok",
        "gate" => "warn",
        _ => "accent",
    };

    let s = st.wf_studio.clone();
    let vp_sig = s.viewport;
    let pos_sig = s.positions;

    let outer = view()
        .absolute()
        .left({
            let nid = id.clone();
            move || {
                let vp = vp_sig.get();
                let gx = pos_sig.get().get(&nid).map(|p| p.0).unwrap_or(40.0);
                px((vp.pan_x + gx * vp.zoom) as f32)
            }
        })
        .top({
            let nid = id.clone();
            move || {
                let vp = vp_sig.get();
                let gy = pos_sig.get().get(&nid).map(|p| p.1).unwrap_or(40.0);
                px((vp.pan_y + gy * vp.zoom) as f32)
            }
        })
        .w(move || px((m::NODE_W * vp_sig.get().zoom) as f32))
        .h(move || px((m::NODE_H * vp_sig.get().zoom) as f32))
        .on_press_down({
            let stc = st.clone();
            let nid = id.clone();
            move |e: &PressEvent| {
                stc.studio_begin_node_drag(
                    &nid,
                    e.page_position.x.0 as f64,
                    e.page_position.y.0 as f64,
                )
            }
        });

    let inner_card = k::interactive_row(&format!("studio-node-{}", id), {
        let stc = st.clone();
        let nid = id.clone();
        move || stc.studio_node_press(&nid)
    })
    .relative()
    .w_full()
    .h_full()
    .rounded(px(11.0))
    .border_curve(BorderCurve::Continuous)
    .overflow_hidden()
    .bg(t::card())
    .border(move || {
        px(if item.get().selected || item.get().connect_src {
            1.8
        } else {
            1.0
        })
    })
    .border_color(move || {
        let it = item.get();
        if it.selected {
            t::accent()
        } else if it.connect_src {
            t::ok()
        } else if it.has_issue_err {
            t::bad().opacity(0.7)
        } else {
            t::border()
        }
    })
    .shadow_sm()
    .selected(move || item.get().selected)
    .accessibility_label(move || {
        let it = item.get();
        Some(k::sh(format!("节点 {} ({})", it.title, it.kind_label)))
    })
    // Left kind color bar (inside rounded card, non-interactive).
    .child(
        view()
            .absolute()
            .left(px(0.0))
            .top(px(10.0))
            .bottom(px(10.0))
            .w(px(3.5))
            .rounded_full()
            .bg(move || match item.get().kind.as_str() {
                "agent" => t::accent(),
                "command" => t::ok(),
                "mobile" => t::cyan(),
                "gate" => t::warn(),
                _ => t::accent(),
            }),
    )
    .child(
        view()
            .w_full()
            .min_w(px(0.0))
            .flex_col()
            .pl(move || {
                let z = vp_sig.get().zoom;
                px(if z < 0.55 {
                    8.0
                } else if z < 0.8 {
                    11.0
                } else {
                    14.0
                })
            })
            .pr(move || {
                let z = vp_sig.get().zoom;
                px(if z < 0.55 {
                    6.0
                } else if z < 0.8 {
                    8.0
                } else {
                    10.0
                })
            })
            .pt(move || {
                let z = vp_sig.get().zoom;
                px(if z < 0.55 {
                    4.0
                } else if z < 0.8 {
                    6.0
                } else {
                    9.0
                })
            })
            .pb(move || {
                let z = vp_sig.get().zoom;
                px(if z < 0.55 {
                    3.0
                } else if z < 0.8 {
                    5.0
                } else {
                    8.0
                })
            })
            .gap(move || {
                let z = vp_sig.get().zoom;
                px(if z < 0.55 {
                    2.0
                } else if z < 0.8 {
                    3.0
                } else {
                    4.0
                })
            })
            .child(
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(4.0))
                    .child(when(
                        {
                            let s = st.wf_studio.clone();
                            move || !(s.mode.get() == "instance" && vp_sig.get().zoom < 0.48)
                        },
                        {
                            let it = item;
                            move || {
                                view()
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .child(k::pill(
                                        move || k::sh(it.get().kind_label.clone()),
                                        kind_tone,
                                    ))
                                    .into_element()
                            }
                        },
                    ))
                    .child(
                        view()
                            .flex_none()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .child(when(
                                {
                                    let it = item;
                                    move || it.get().has_issue_err
                                },
                                || k::pill("错误", "bad").into_element(),
                            ))
                            .child(when(
                                {
                                    let it = item;
                                    move || !it.get().has_issue_err && it.get().has_issue_warn
                                },
                                || k::pill("提示", "warn").into_element(),
                            ))
                            .child(when(
                                {
                                    let s = st.wf_studio.clone();
                                    move || s.mode.get() == "instance"
                                },
                                {
                                    move || {
                                        view()
                                            .flex_none()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(
                                                view().size(px(6.5)).rounded_full().flex_none().bg(
                                                    {
                                                        let it = item;
                                                        move || t::tone_color(&it.get().status_tone)
                                                    },
                                                ),
                                            )
                                            .child(
                                                text({
                                                    let it = item;
                                                    move || k::sh(it.get().status_text.clone())
                                                })
                                                .text_size(px(10.0))
                                                .text_color({
                                                    let it = item;
                                                    move || t::tone_color(&it.get().status_tone)
                                                })
                                                .whitespace_nowrap()
                                                .number_of_lines(1),
                                            )
                                            .into_element()
                                    }
                                },
                            )),
                    ),
            )
            .child(
                text(move || k::sh(item.get().title.clone()))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t::text())
                    .truncate()
                    .whitespace_nowrap()
                    .max_w(move || {
                        let z = vp_sig.get().zoom;
                        let pad = if z < 0.55 {
                            14.0
                        } else if z < 0.8 {
                            20.0
                        } else {
                            26.0
                        };
                        px(((m::NODE_W * z) as f32 - pad).max(40.0))
                    }),
            )
            .child(when(
                move || vp_sig.get().zoom >= 0.8,
                move || {
                    text(move || k::sh(item.get().subline.clone()))
                        .text_size(px(10.8))
                        .font_family(if item.get().kind == "command" {
                            "SF Mono, Menlo, monospace"
                        } else {
                            "SF Pro Text, sans-serif"
                        })
                        .text_color(t::text_muted())
                        .truncate()
                        .whitespace_nowrap()
                        .max_w(move || {
                            let z = vp_sig.get().zoom;
                            px(((m::NODE_W * z) as f32 - 26.0).max(40.0))
                        })
                        .into_element()
                },
            ))
            .child(
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(move || k::sh(item.get().meta_line.clone()))
                            .text_size(px(10.0))
                            .text_color(t::text_muted())
                            .number_of_lines(1),
                    )
                    .child(
                        text(move || {
                            let c = item.get().depends_count;
                            if c == 0 {
                                k::sh("起点")
                            } else {
                                k::sh(format!("依赖 {}", c))
                            }
                        })
                        .text_size(px(10.0))
                        .text_color(t::text_muted())
                        .number_of_lines(1),
                    ),
            ),
    );

    // Ports positioned so their centers sit exactly on the card's left/right edge midpoints.
    let _ = kind_tone;
    let port_size = k::MIN_POINTER_TARGET_PX;
    let port_half = port_size * 0.5;

    let port_in = k::icon_btn("输入连接端口", &format!("studio-port-in-{}", id_in), {
        let stc = st.clone();
        move || stc.studio_port_in_press(&id_in)
    })
    .absolute()
    .left(px(-port_half))
    .top(move || px((m::NODE_H * vp_sig.get().zoom) as f32 * 0.5 - port_half))
    .size(px(port_size))
    .items_center()
    .justify_center()
    .child(
        view()
            .size(px(11.0))
            .rounded_full()
            .bg(move || {
                if item.get().depends_count > 0 {
                    t::accent()
                } else {
                    t::card_alt()
                }
            })
            .border(px(2.0))
            .border_color(t::accent()),
    );

    let port_out = k::icon_btn(
        "输出连接端口",
        &format!("studio-port-out-{}", id_out),
        {
            let stc = st.clone();
            move || stc.studio_port_out_press(&id_out)
        },
    )
    .absolute()
    .right(px(-port_half))
    .top(move || px((m::NODE_H * vp_sig.get().zoom) as f32 * 0.5 - port_half))
    .size(px(port_size))
    .items_center()
    .justify_center()
    .child(
        view()
            .size(move || px(if item.get().connect_src { 14.0 } else { 11.0 }))
            .rounded_full()
            .bg(move || {
                if item.get().connect_src {
                    t::ok()
                } else {
                    t::accent()
                }
            })
            .border(px(2.0))
            .border_color(t::card()),
    );

    outer.child(inner_card).child(port_in).child(port_out)
}
