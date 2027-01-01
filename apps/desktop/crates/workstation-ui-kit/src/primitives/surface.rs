use crate::tokens as t;
use nsh_core::prelude::*;

pub fn card() -> View {
    view()
        .bg(t::card())
        .border(px(1.0))
        .border_color(t::border())
        .rounded(px(t::radii::CARD))
        .border_curve(BorderCurve::Continuous)
        .shadow_sm()
}

pub fn flat_card() -> View {
    view()
        .bg(t::card())
        .border(px(1.0))
        .border_color(t::hairline())
        .rounded(px(t::radii::CARD_SM))
        .border_curve(BorderCurve::Continuous)
}

pub fn well() -> View {
    view()
        .bg(t::well())
        .border(px(1.0))
        .border_color(t::hairline())
        .rounded(px(t::radii::CONTROL))
}

pub fn divider() -> View {
    view().w_full().h(px(1.0)).bg(t::border())
}
