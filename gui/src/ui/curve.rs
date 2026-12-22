use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::curve::{MAX_TEMP, MIN_TEMP, Node};
use crate::ui::muted;

/// Distanza entro cui un clic prende un punto.
const REACH: Pixels = px(18.);

/// Cosa sta facendo il puntatore sulla curva.
#[derive(Clone, Copy)]
pub enum CurveEvent {
    Grab(usize),
    Drag { temp: i32, percent: i32 },
    Release,
}

type Handler = std::rc::Rc<dyn Fn(CurveEvent, &mut Window, &mut App)>;

#[derive(Default)]
struct Pointer {
    bounds: Bounds<Pixels>,
    dragging: bool,
}

/// Curva di una ventola con i punti da trascinare.
#[derive(IntoElement)]
pub struct CurvePlot {
    id: ElementId,
    nodes: Vec<Node>,
    selected: usize,
    forbidden: Vec<Node>,
    /// Temperatura attuale e velocità prevista.
    live: Option<(f32, Option<f32>)>,
    on_event: Option<Handler>,
}

impl CurvePlot {
    pub fn new(id: impl Into<ElementId>, nodes: &[Node], selected: usize) -> Self {
        Self {
            id: id.into(),
            nodes: nodes.to_vec(),
            selected,
            forbidden: Vec::new(),
            live: None,
            on_event: None,
        }
    }

    pub fn forbidden(mut self, zones: Vec<Node>) -> Self {
        self.forbidden = zones;
        self
    }

    pub fn live(mut self, temp: Option<f32>, percent: Option<f32>) -> Self {
        self.live = temp.map(|t| (t, percent));
        self
    }

    pub fn on_event(
        mut self,
        handler: impl Fn(CurveEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_event = Some(std::rc::Rc::new(handler));
        self
    }
}

fn place(temp: f32, percent: f32, bounds: Bounds<Pixels>) -> Point<Pixels> {
    let (low, high) = (f32::from(MIN_TEMP), f32::from(MAX_TEMP));
    let x = ((temp - low) / (high - low)).clamp(0., 1.);
    bounds.origin
        + point(
            bounds.size.width * x,
            bounds.size.height * (1. - percent / 100.),
        )
}

/// Temperatura e velocità sotto al puntatore.
fn read(position: Point<Pixels>, bounds: Bounds<Pixels>) -> CurveEvent {
    let x = (position.x - bounds.left()) / bounds.size.width;
    let y = 1. - (position.y - bounds.top()) / bounds.size.height;
    let span = f32::from(MAX_TEMP - MIN_TEMP);
    CurveEvent::Drag {
        temp: (f32::from(MIN_TEMP) + x * span).round() as i32,
        percent: (y * 100.).round() as i32,
    }
}

fn circle(center: Point<Pixels>, radius: Pixels, color: Hsla, window: &mut Window) {
    let bounds = Bounds::centered_at(center, size(radius * 2., radius * 2.));
    window.paint_quad(fill(bounds, color).corner_radii(radius));
}

impl RenderOnce for CurvePlot {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let pointer = window.use_keyed_state(self.id.clone(), cx, |_, _| Pointer::default());
        let theme = cx.theme();
        let (grid, surface, line, guide, banned) = (
            theme.chart_grid,
            theme.group_box,
            theme.chart_1,
            theme.muted_foreground.opacity(0.6),
            theme.danger.opacity(0.09),
        );
        let (nodes, selected, forbidden, live) =
            (self.nodes, self.selected, self.forbidden, self.live);
        let at = |n: &Node, bounds| place(f32::from(n.temp), f32::from(n.percent), bounds);

        let grab = self.on_event.clone().map(|handler| {
            let (pointer, nodes) = (pointer.clone(), nodes.clone());
            move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                let bounds = pointer.read(cx).bounds;
                let distance = |n: &Node| (at(n, bounds) - event.position).magnitude() as f32;
                let nearest = (nodes.iter().enumerate())
                    .min_by(|a, b| distance(a.1).total_cmp(&distance(b.1)));
                if let Some((i, node)) = nearest
                    && distance(node) <= REACH.as_f32()
                {
                    pointer.update(cx, |p, _| p.dragging = true);
                    handler(CurveEvent::Grab(i), window, cx);
                }
            }
        });

        let measured = pointer.clone();
        let handler = self.on_event;
        let plot = canvas(
            move |bounds, _, cx| measured.update(cx, |p, _| p.bounds = bounds),
            move |bounds, _, window, cx| {
                for (i, zone) in forbidden.iter().enumerate() {
                    let end = forbidden.get(i + 1).map_or(MAX_TEMP, |next| next.temp);
                    let area = Bounds::from_corners(
                        place(f32::from(zone.temp), f32::from(zone.percent), bounds),
                        place(f32::from(end), 0., bounds),
                    );
                    window.paint_quad(fill(area, banned));
                }
                for i in 0..=4 {
                    let i = i as f32 / 4.;
                    let (x, y) = (bounds.size.width * i, bounds.size.height * i);
                    let row = Bounds::new(
                        bounds.origin + point(px(0.), y),
                        size(bounds.size.width, px(1.)),
                    );
                    let column = Bounds::new(
                        bounds.origin + point(x, px(0.)),
                        size(px(1.), bounds.size.height),
                    );
                    window.paint_quad(fill(row, grid));
                    window.paint_quad(fill(column, grid));
                }

                let points: Vec<_> = nodes.iter().map(|n| at(n, bounds)).collect();
                if let (Some(first), Some(last)) = (points.first(), points.last()) {
                    let mut stroke = PathBuilder::stroke(px(2.));
                    let mut area = PathBuilder::fill();
                    area.move_to(point(first.x, bounds.bottom()));
                    stroke.move_to(*first);
                    for p in &points {
                        stroke.line_to(*p);
                        area.line_to(*p);
                    }
                    let end = point(bounds.right(), last.y);
                    stroke.line_to(end);
                    area.line_to(end);
                    area.line_to(point(end.x, bounds.bottom()));
                    area.close();
                    if let Ok(path) = area.build() {
                        let wash = linear_gradient(
                            180.,
                            linear_color_stop(line.opacity(0.12), 0.),
                            linear_color_stop(line.opacity(0.), 1.),
                        );
                        window.paint_path(path, wash);
                    }
                    if let Ok(path) = stroke.build() {
                        window.paint_path(path, line);
                    }
                }
                if let Some((temp, percent)) = live {
                    let top = place(temp, 100., bounds);
                    let rule = Bounds::new(top, size(px(1.), bounds.size.height));
                    window.paint_quad(fill(rule, guide));
                    if let Some(percent) = percent {
                        let center = place(temp, percent, bounds);
                        circle(center, px(5.), surface, window);
                        circle(center, px(3.), guide.opacity(1.), window);
                    }
                }
                for (i, p) in points.iter().enumerate() {
                    if i == selected {
                        circle(*p, px(11.), line.opacity(0.18), window);
                    }
                    circle(*p, px(7.), line, window);
                    if i != selected {
                        circle(*p, px(5.), surface, window);
                    }
                }

                // Durante il trascinamento conta tutta la finestra.
                let Some(handler) = handler.filter(|_| pointer.read(cx).dragging) else {
                    return;
                };
                let drag = handler.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase.bubble() {
                        drag(read(event.position, bounds), window, cx);
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                    if phase.bubble() {
                        pointer.update(cx, |p, _| p.dragging = false);
                        handler(CurveEvent::Release, window, cx);
                    }
                });
            },
        )
        .size_full();

        let label = |text: String| {
            muted(text, cx)
                .h(px(16.))
                .line_height(px(16.))
                .flex_shrink_0()
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .gap_2()
                    .child(
                        v_flex()
                            .my(px(-8.))
                            .w(px(38.))
                            .items_end()
                            .justify_between()
                            .children([100, 75, 50, 25, 0].map(|p| label(format!("{p}%")))),
                    )
                    .child(
                        div()
                            .id(self.id)
                            .test_support()
                            .flex_1()
                            .mr_3()
                            .cursor_pointer()
                            .child(plot)
                            .when_some(grab, |this, grab| {
                                this.on_mouse_down(MouseButton::Left, grab)
                            }),
                    ),
            )
            .child(
                // Etichette larghe uguali e centrate sulle linee verticali.
                h_flex()
                    .ml(px(22.))
                    .mr(px(-12.))
                    .justify_between()
                    .children(
                        [20, 40, 60, 80, 100]
                            .map(|t| label(format!("{t} °C")).w(px(48.)).text_center()),
                    ),
            )
    }
}
