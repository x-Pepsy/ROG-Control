//! Elementi grafici riutilizzati dalle pagine.

mod card;
mod controls;
mod curve;
mod gauge;
mod leds;
mod level;
mod trend;

pub use card::Card;
pub use controls::{Toggle, heading, strip};
pub use curve::{CurveEvent, CurvePlot};
pub use gauge::Gauge;
pub use leds::{leds, paint};
pub use level::Level;
pub use trend::{Series, Sparkline, Trend};

use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::*;

/// Sotto questa larghezza della finestra le colonne laterali scendono in fondo.
pub const WIDE: Pixels = px(1180.);

pub fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// Etichetta breve con un'icona.
pub fn pill(icon: impl Into<Icon>, text: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .h(px(30.))
        .px_3()
        .gap_2()
        .flex_shrink_0()
        .rounded(cx.theme().radius)
        .bg(cx.theme().secondary)
        .text_sm()
        .child(icon.into().small().text_color(cx.theme().muted_foreground))
        .child(text.into())
}

/// Quadratino di stato, accanto a un testo che dice la stessa cosa.
pub fn dot(color: Hsla) -> Div {
    div()
        .size(px(7.))
        .flex_shrink_0()
        .rounded(px(1.5))
        .bg(color)
}

/// Riga con nome a sinistra e valore a destra.
pub fn row(name: impl Into<SharedString>, value: impl IntoElement, cx: &App) -> Div {
    h_flex()
        .justify_between()
        .gap_3()
        .text_sm()
        .child(
            div()
                .flex_shrink_0()
                .text_color(cx.theme().muted_foreground)
                .child(name.into()),
        )
        .child(div().min_w_0().truncate().child(value))
}

/// Barra con nome e valore; `fraction` va da 0 a 1.
pub fn meter(
    name: impl Into<SharedString>,
    value: impl Into<SharedString>,
    fraction: f32,
    color: Hsla,
    cx: &App,
) -> Div {
    v_flex()
        .gap(px(6.))
        .child(row(name, value.into(), cx))
        .child(bar(fraction, color, cx))
}

pub fn bar(fraction: f32, color: Hsla, cx: &App) -> Div {
    div()
        .relative()
        .w_full()
        .h(px(4.))
        .rounded_full()
        .bg(cx.theme().muted)
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(color)
                .w(relative(fraction.clamp(0., 1.))),
        )
}
