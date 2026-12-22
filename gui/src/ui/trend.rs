//! Grafici dell'andamento nel tempo.

use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::history::{Point as Sample, WINDOW};
use crate::text::number;
use crate::ui::muted;

pub struct Series {
    pub name: SharedString,
    pub color: Hsla,
    pub segments: Vec<Vec<Sample>>,
}

impl Series {
    fn latest(&self) -> Option<f32> {
        let point = self.segments.last()?.last()?;
        (point.0 == 0.).then_some(point.1)
    }

    /// Valore più vicino a un certo istante.
    fn near(&self, age: f32) -> Option<Sample> {
        (self.segments.iter().flatten().copied())
            .filter(|p| (p.0 - age).abs() < 4.)
            .min_by(|a, b| (a.0 - age).abs().total_cmp(&(b.0 - age).abs()))
    }
}

/// Posizione di un campione nell'area del grafico.
fn place(sample: Sample, max: f32, bounds: Bounds<Pixels>) -> Point<Pixels> {
    let x = 1. - sample.0 / WINDOW.as_secs_f32();
    let y = 1. - (sample.1 / max).clamp(0., 1.);
    bounds.origin + point(bounds.size.width * x, bounds.size.height * y)
}

fn paint_series(series: &Series, max: f32, bounds: Bounds<Pixels>, window: &mut Window) {
    for segment in &series.segments {
        let points: Vec<_> = segment.iter().map(|s| place(*s, max, bounds)).collect();
        let (Some(first), Some(last)) = (points.first(), points.last()) else {
            continue;
        };
        let mut line = PathBuilder::stroke(px(1.75));
        let mut area = PathBuilder::fill();
        area.move_to(point(first.x, bounds.bottom()));
        area.line_to(*first);
        line.move_to(*first);
        for p in &points[1..] {
            line.line_to(*p);
            area.line_to(*p);
        }
        area.line_to(point(last.x, bounds.bottom()));
        area.close();
        if points.len() > 1 {
            if let Ok(path) = area.build() {
                let wash = linear_gradient(
                    180.,
                    linear_color_stop(series.color.opacity(0.10), 0.),
                    linear_color_stop(series.color.opacity(0.), 1.),
                );
                window.paint_path(path, wash);
            }
            if let Ok(path) = line.build() {
                window.paint_path(path, series.color);
            }
        }
    }
}

fn paint_dot(center: Point<Pixels>, color: Hsla, surface: Hsla, window: &mut Window) {
    for (radius, color) in [(px(6.), surface), (px(4.), color)] {
        let bounds = Bounds::centered_at(center, size(radius * 2., radius * 2.));
        window.paint_quad(fill(bounds, color).corner_radii(radius));
    }
}

#[derive(Default)]
struct Hover {
    bounds: Bounds<Pixels>,
    /// Secondi trascorsi nel punto sotto al puntatore.
    age: Option<f32>,
}

/// Grafico a linee degli ultimi minuti, con legenda e valori al passaggio del mouse.
#[derive(IntoElement)]
pub struct Trend {
    id: ElementId,
    series: Vec<Series>,
    unit: &'static str,
    max: f32,
    empty: SharedString,
}

impl Trend {
    /// `max` è il minimo fondo scala: cresce se i valori lo superano.
    pub fn new(id: impl Into<ElementId>, unit: &'static str, max: f32) -> Self {
        Self {
            id: id.into(),
            series: Vec::new(),
            unit,
            max,
            empty: "Nessun dato".into(),
        }
    }

    pub fn series(mut self, series: impl IntoIterator<Item = Series>) -> Self {
        self.series.extend(series);
        self
    }

    fn scale(&self) -> f32 {
        let peak = (self.series.iter())
            .flat_map(|s| s.segments.iter().flatten())
            .fold(0f32, |peak, p| peak.max(p.1));
        if peak <= self.max {
            self.max
        } else {
            let step = if self.max < 1000. { 40. } else { 1000. };
            (peak / step).ceil() * step
        }
    }

    fn legend(&self, cx: &App) -> Div {
        h_flex().gap_5().children(self.series.iter().map(|s| {
            let value = match s.latest() {
                Some(v) => format!("{} {}", number(v, 0), self.unit),
                None => "—".to_string(),
            };
            h_flex()
                .gap_2()
                .text_sm()
                .child(div().w(px(14.)).h(px(3.)).rounded_full().bg(s.color))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(s.name.clone()),
                )
                .child(div().font_weight(FontWeight::MEDIUM).child(value))
        }))
    }

    fn tooltip(&self, age: f32, cx: &App) -> Option<Div> {
        let rows: Vec<_> = (self.series.iter())
            .filter_map(|s| Some((s, s.near(age)?)))
            .collect();
        let seconds = rows.first()?.1.0;
        let position = 1. - age / WINDOW.as_secs_f32();
        let when = match seconds.round() as u32 {
            0 => "Adesso".to_string(),
            s if s < 60 => format!("{s} s fa"),
            s => format!("{} min {} s fa", s / 60, s % 60),
        };
        Some(
            v_flex()
                .absolute()
                .top_2()
                .map(|this| {
                    if position < 0.6 {
                        this.left(relative(position)).ml_3()
                    } else {
                        this.right(relative(1. - position)).mr_3()
                    }
                })
                .min_w(px(130.))
                .p_2()
                .gap_1()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .shadow_md()
                .child(muted(when, cx))
                .children(rows.into_iter().map(|(s, p)| {
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .child(div().w(px(10.)).h(px(3.)).rounded_full().bg(s.color))
                        .child(div().flex_1().child(s.name.clone()))
                        .child(div().font_weight(FontWeight::MEDIUM).child(format!(
                            "{} {}",
                            number(p.1, 0),
                            self.unit
                        )))
                })),
        )
    }
}

impl RenderOnce for Trend {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let hover = window.use_keyed_state(self.id.clone(), cx, |_, _| Hover::default());
        let max = self.scale();
        let age = hover.read(cx).age;
        let empty = self.series.iter().all(|s| s.segments.is_empty());
        let legend = self.legend(cx);
        let tooltip = age.and_then(|age| self.tooltip(age, cx));
        let ticks = (0..=4).map(|i| {
            muted(number(max * (4 - i) as f32 / 4., 0), cx)
                .h(px(16.))
                .line_height(px(16.))
        });
        let (grid, surface, guide) = (
            cx.theme().chart_grid,
            cx.theme().group_box,
            cx.theme().muted_foreground.opacity(0.5),
        );

        let measured = hover.clone();
        let series = self.series;
        let plot = canvas(
            move |bounds, _, cx| measured.update(cx, |hover, _| hover.bounds = bounds),
            move |bounds, _, window, _| {
                for i in 0..=4 {
                    let y = bounds.top() + bounds.size.height * (i as f32 / 4.);
                    let line =
                        Bounds::new(point(bounds.left(), y), size(bounds.size.width, px(1.)));
                    window.paint_quad(fill(line, grid));
                }
                for s in &series {
                    paint_series(s, max, bounds, window);
                }
                let marks: Vec<_> = match age {
                    Some(age) => {
                        let x = place((age, 0.), max, bounds).x;
                        let line =
                            Bounds::new(point(x, bounds.top()), size(px(1.), bounds.size.height));
                        window.paint_quad(fill(line, guide));
                        (series.iter())
                            .filter_map(|s| Some((s.near(age)?, s.color)))
                            .collect()
                    }
                    None => (series.iter())
                        .filter_map(|s| Some(((0., s.latest()?), s.color)))
                        .collect(),
                };
                for (sample, color) in marks {
                    paint_dot(place(sample, max, bounds), color, surface, window);
                }
            },
        )
        .size_full();

        let moved = hover.clone();
        v_flex()
            .size_full()
            .gap_3()
            .child(legend)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .gap_2()
                    .child(
                        v_flex()
                            .my(px(-8.))
                            .w(px(34.))
                            .items_end()
                            .justify_between()
                            .children(ticks),
                    )
                    .child(
                        div()
                            .id(self.id)
                            .test_support()
                            .relative()
                            .flex_1()
                            .mr_2()
                            .child(plot)
                            .children(tooltip)
                            .when(empty, |this| {
                                this.child(
                                    h_flex()
                                        .absolute()
                                        .inset_0()
                                        .justify_center()
                                        .child(muted(self.empty, cx)),
                                )
                            })
                            .on_mouse_move(move |event, _, cx| {
                                moved.update(cx, |hover, cx| {
                                    let bounds = hover.bounds;
                                    let x = (event.position.x - bounds.left()) / bounds.size.width;
                                    hover.age = Some((1. - x.clamp(0., 1.)) * WINDOW.as_secs_f32());
                                    cx.notify();
                                })
                            })
                            .on_hover(move |inside, _, cx| {
                                if !inside {
                                    hover.update(cx, |hover, cx| {
                                        hover.age = None;
                                        cx.notify();
                                    })
                                }
                            }),
                    ),
            )
            .child(
                h_flex()
                    .ml(px(42.))
                    .mr_2()
                    .justify_between()
                    .children(["3 min fa", "2 min", "1 min", "adesso"].map(|t| muted(t, cx))),
            )
    }
}

/// Andamento in miniatura, senza assi.
#[derive(IntoElement)]
pub struct Sparkline {
    series: Series,
}

impl Sparkline {
    pub fn new(series: Series) -> Self {
        Self { series }
    }
}

impl RenderOnce for Sparkline {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let series = self.series;
        let peak = (series.segments.iter().flatten()).fold(0f32, |peak, p| peak.max(p.1));
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                paint_series(&series, (peak * 1.25).max(1.), bounds, window)
            },
        )
        .size_full()
    }
}
