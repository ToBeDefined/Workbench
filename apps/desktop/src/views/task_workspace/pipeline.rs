use crate::state::Store;
use crate::ui_kit as k;
use crate::ui_kit::{Metric, Paint};
use nsh_core::prelude::*;

pub(crate) fn pipeline_now(st: &Store) -> [crate::store_logic::StageState; 4] {
    let l = st.ledger().get();
    let sel = st.selected_id().get();
    let status_owned;
    let status: &str = if !l.task.status.is_empty() {
        &l.task.status
    } else {
        let ov = st.overview().get();
        status_owned = ov
            .missions
            .iter()
            .find(|m| m.id == sel)
            .map(|m| m.status.clone())
            .unwrap_or_default();
        &status_owned
    };
    let effective_plan_phase = if l.open_gates.iter().any(|g| g.kind == "plan_approval") {
        Some("awaiting_plan_approval")
    } else {
        l.task.plan_phase.as_deref()
    };
    if let Some(g) = l.open_gates.first() {
        let mut hint =
            String::with_capacity(l.phase_text.len() + g.title.len() + g.summary.len() + 2);
        hint.push_str(&l.phase_text);
        hint.push(' ');
        hint.push_str(&g.title);
        hint.push(' ');
        hint.push_str(&g.summary);
        crate::store_logic::mission_pipeline_with_plan(status, &hint, effective_plan_phase)
    } else {
        crate::store_logic::mission_pipeline_with_plan(status, &l.phase_text, effective_plan_phase)
    }
}

fn node_colors(
    s: crate::store_logic::StageState,
) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor, String) {
    use crate::store_logic::StageState::*;
    match s {
        Done => (
            Paint::Success.color().opacity(0.14),
            Paint::Success.color().opacity(0.5),
            Paint::Status("ok").color(),
            "✓".to_string(),
        ),
        Active => (
            Paint::Action.color(),
            Paint::Action.color(),
            Paint::OnAction.color(),
            String::new(),
        ),
        Failed => (
            Paint::Error.color().opacity(0.14),
            Paint::Error.color().opacity(0.5),
            Paint::Status("bad").color(),
            "!".to_string(),
        ),
        Blocked => (
            Paint::Warning.color().opacity(0.14),
            Paint::Warning.color().opacity(0.6),
            Paint::Warning.color(),
            "◆".to_string(),
        ),
        Pending => (
            Paint::InsetPanel.color(),
            Paint::Outline.color(),
            Paint::Hint.color(),
            String::new(),
        ),
    }
}

pub(super) fn pipeline_rail(st: Store) -> View {
    use crate::store_logic::{PIPELINE_STAGE_LABELS, StageState};
    let mut row = view().flex_row().items_center();
    for (i, label) in PIPELINE_STAGE_LABELS.iter().enumerate() {
        if i > 0 {
            let st_conn = st.clone();
            row = row.child(
                view()
                    .w(Metric::HeightStatusStrip.points())
                    .h(k::Space::Xxs.to_points())
                    .rounded_full()
                    .mx(k::Space::Md.to_points())
                    .bg(move || {
                        if pipeline_now(&st_conn)[i - 1] == StageState::Done {
                            Paint::Success.color().opacity(0.55)
                        } else {
                            Paint::Outline.color()
                        }
                    }),
            );
        }
        let st_nb = st.clone();
        let st_nbg = st.clone();
        let st_nt = st.clone();
        let st_ntc = st.clone();
        let st_lbl = st.clone();
        row = row.child(
            view()
                .flex_row()
                .items_center()
                .gap(k::Space::Sm.to_points())
                .child(
                    view()
                        .w(k::Space::Xxl.to_points())
                        .h(k::Space::Xxl.to_points())
                        .rounded_full()
                        .items_center()
                        .justify_center()
                        .bg(move || node_colors(pipeline_now(&st_nbg)[i]).0)
                        .border(Metric::StrokeOutline.points())
                        .border_color(move || node_colors(pipeline_now(&st_nb)[i]).1)
                        .child(
                            text(move || match pipeline_now(&st_nt)[i] {
                                StageState::Done => k::sh("✓"),
                                StageState::Failed => k::sh("!"),
                                StageState::Blocked => k::sh("◆"),
                                _ => k::sh(format!("{}", i + 1)),
                            })
                            .text_size(Metric::InsetLabel.points())
                            .font_weight(FontWeight::BOLD)
                            .text_color(move || node_colors(pipeline_now(&st_ntc)[i]).2),
                        ),
                )
                .child(
                    text((*label).to_string())
                        .text_size(Metric::TypeSmall.points())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || match pipeline_now(&st_lbl)[i] {
                            StageState::Active => Paint::ActionSurface.color(),
                            StageState::Done => Paint::Secondary.color(),
                            StageState::Blocked => Paint::Warning.color(),
                            StageState::Failed => Paint::Status("bad").color(),
                            StageState::Pending => Paint::Hint.color(),
                        }),
                ),
        );
    }
    row
}
