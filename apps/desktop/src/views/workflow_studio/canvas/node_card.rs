use super::StudioCardItem;
use crate::state::Store;
use crate::studio_model as m;
use crate::ui_kit as k;
use crate::ui_kit::{Metric, Paint};
use nsh_core::prelude::*;

pub(super) fn node_card(st: Store, item: ReadSignal<StudioCardItem>) -> View {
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
    .rounded(Metric::InsetPanel.points())
    .border_curve(BorderCurve::Continuous)
    .overflow_hidden()
    .bg(Paint::Panel.color())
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
            Paint::Action.color()
        } else if it.connect_src {
            Paint::Success.color()
        } else if it.has_issue_err {
            Paint::Error.color().opacity(0.7)
        } else {
            Paint::Outline.color()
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
            .left(k::Space::None.to_points())
            .top(Metric::InsetField.points())
            .bottom(Metric::InsetField.points())
            .w(Metric::InsetCompactPlus.points())
            .rounded_full()
            .bg(move || match item.get().kind.as_str() {
                "agent" => Paint::Action.color(),
                "command" => Paint::Success.color(),
                "mobile" => Paint::Status("cyan").color(),
                "gate" => Paint::Warning.color(),
                _ => Paint::Action.color(),
            }),
    )
    .child(
        view()
            .w_full()
            .min_w(k::Space::None.to_points())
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
                    .min_w(k::Space::None.to_points())
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(k::Space::Xs.to_points())
                    .child(when(
                        {
                            let s = st.wf_studio.clone();
                            move || !(s.mode.get() == "instance" && vp_sig.get().zoom < 0.48)
                        },
                        {
                            let it = item;
                            move || {
                                view()
                                    .min_w(k::Space::None.to_points())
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
                            .gap(Metric::InsetDense.points())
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
                                            .gap(k::Space::Xs.to_points())
                                            .child(
                                                view()
                                                    .size(Metric::InsetRow.points())
                                                    .rounded_full()
                                                    .flex_none()
                                                    .bg({
                                                        let it = item;
                                                        move || {
                                                            Paint::Status(&it.get().status_tone)
                                                                .color()
                                                        }
                                                    }),
                                            )
                                            .child(
                                                text({
                                                    let it = item;
                                                    move || k::sh(it.get().status_text.clone())
                                                })
                                                .text_size(Metric::TypeMicro.points())
                                                .text_color({
                                                    let it = item;
                                                    move || {
                                                        Paint::Status(&it.get().status_tone).color()
                                                    }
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
                    .text_size(Metric::TypeControl.points())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(Paint::Body.color())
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
                        .text_size(Metric::TypeTimestamp.points())
                        .font_family(if item.get().kind == "command" {
                            "SF Mono, Menlo, monospace"
                        } else {
                            "SF Pro Text, sans-serif"
                        })
                        .text_color(Paint::Hint.color())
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
                    .min_w(k::Space::None.to_points())
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(move || k::sh(item.get().meta_line.clone()))
                            .text_size(Metric::TypeMicro.points())
                            .text_color(Paint::Hint.color())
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
                        .text_size(Metric::TypeMicro.points())
                        .text_color(Paint::Hint.color())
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
            .size(Metric::InsetPanel.points())
            .rounded_full()
            .bg(move || {
                if item.get().depends_count > 0 {
                    Paint::Action.color()
                } else {
                    Paint::AlternatePanel.color()
                }
            })
            .border(Metric::StrokeFocus.points())
            .border_color(Paint::Action.color()),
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
                    Paint::Success.color()
                } else {
                    Paint::Action.color()
                }
            })
            .border(Metric::StrokeFocus.points())
            .border_color(Paint::Panel.color()),
    );

    outer.child(inner_card).child(port_in).child(port_out)
}
