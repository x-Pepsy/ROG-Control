use std::f32::consts::TAU;

use gpui_kit::base::plot::shape::{Arc, ArcData};
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::*;

/// Ampiezza dell'arco: tre quarti di giro, aperto in basso.
const SWEEP: f32 = 0.75 * TAU;
const START: f32 = 0.625 * TAU;

/// Indicatore ad arco con il valore al centro.
#[derive(IntoElement)]
pub struct Gauge {
    size: Pixels,
    fraction: f32,
    color: Hsla,
    value: SharedString,
    unit: SharedString,
}

impl Gauge {
    pub fn new(fraction: f32, color: Hsla) -> Self {
        Self {
            size: px(116.),
            fraction: fraction.clamp(0., 1.),
            color,
            value: "—".into(),
            unit: SharedString::default(),
        }
    }

    pub fn value(mut self, value: impl Into<SharedString>, unit: impl Into<SharedString>) -> Self {
        self.value = value.into();
        self.unit = unit.into();
        self
    }
}

impl RenderOnce for Gauge {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (track, color, fraction) = (cx.theme().muted, self.color, self.fraction);
        div()
            .relative()
            .flex_shrink_0()
            .size(self.size)
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let outer = bounds.size.width.as_f32() / 2.;
                        let arc = Arc::new().inner_radius(outer - 5.).outer_radius(outer);
                        let mut paint = |fraction: f32, color: Hsla| {
                            let end = START + SWEEP * fraction;
                            arc.paint(
                                &ArcData::new(&(), 0, fraction, START, end),
                                color,
                                &bounds,
                                window,
                            );
                        };
                        paint(1., track);
                        if fraction > 0. {
                            paint(fraction, color);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(
                v_flex()
                    .absolute()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .text_3xl()
                            .line_height(relative(1.1))
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.value),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(self.unit),
                    ),
            )
    }
}
