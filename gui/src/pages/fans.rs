use std::collections::BTreeMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Sizable,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rog_control::protocol::*;

use crate::backend::{Backend, send};
use crate::curve::{Draft, PRESETS};
use crate::history::{Metric, cpu_temp, gpu_temp};
use crate::text::number;
use crate::ui::{Card, CurveEvent, CurvePlot, Series, Sparkline, heading, muted};

pub struct Fans {
    backend: Entity<Backend>,
    selected: Option<u8>,
    drafts: BTreeMap<u8, Draft>,
    focus: FocusHandle,
    _subscription: Subscription,
}

impl Fans {
    pub fn new(backend: Entity<Backend>, cx: &mut Context<Self>) -> Self {
        Self {
            _subscription: cx.observe(&backend, |this, _, cx| {
                this.sync(cx);
                cx.notify();
            }),
            backend,
            selected: None,
            drafts: BTreeMap::new(),
            focus: cx.focus_handle(),
        }
    }

    fn sync(&mut self, cx: &App) {
        let backend = self.backend.read(cx);
        let Some(state) = backend.state().filter(|_| !backend.busy()) else {
            return;
        };
        for fan in state.fans.iter().filter(|f| f.controllable) {
            (self.drafts.entry(fan.fan))
                .and_modify(|draft| draft.sync(&fan.points))
                .or_insert_with(|| Draft::new(&fan.points));
        }
    }

    /// Ventola mostrata: quella scelta o la prima regolabile.
    fn current<'a>(&self, state: &'a State) -> Option<&'a FanState> {
        (state.fans.iter())
            .find(|f| Some(f.fan) == self.selected)
            .or_else(|| state.fans.iter().find(|f| f.controllable))
            .or(state.fans.first())
    }

    fn edit(&mut self, fan: u8, cx: &mut Context<Self>, change: impl FnOnce(&mut Draft)) {
        if let Some(draft) = self.drafts.get_mut(&fan) {
            change(draft);
            cx.notify();
        }
    }

    fn key(&mut self, fan: u8, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let step = if event.keystroke.modifiers.shift {
            5
        } else {
            1
        };
        let (temp, percent) = match event.keystroke.key.as_str() {
            "left" => (-step, 0),
            "right" => (step, 0),
            "up" => (0, step),
            "down" => (0, -step),
            _ => return,
        };
        cx.stop_propagation();
        self.edit(fan, cx, |draft| draft.nudge(temp, percent));
    }

    fn tile(&self, fan: &FanState, active: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let hover = theme.secondary;
        let id = fan.fan;
        let status = match (fan.controllable, fan.custom) {
            (false, _) => "Solo lettura",
            (true, true) => "Curva tua",
            (true, false) => "Automatica",
        };
        let edited = self.drafts.get(&id).is_some_and(Draft::changed);
        let series = Series {
            name: fan.label.clone().into(),
            color: theme.muted_foreground,
            segments: self.backend.read(cx).history().series(Metric::Fan(id)),
        };
        v_flex()
            .id(("ventola", usize::from(id)))
            .test_support()
            .role(Role::RadioButton)
            .aria_label(fan.label.clone())
            .flex_1()
            .min_w(px(190.))
            .p_4()
            .gap_2()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.group_box)
            .map(|this| {
                if active {
                    this.bg(theme.secondary).border_color(theme.input)
                } else {
                    this.hover(|style| style.bg(hover))
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = Some(id);
                cx.notify();
            }))
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(fan.label.clone()),
                    )
                    .child(muted(if edited { "Modificata" } else { status }, cx).flex_shrink_0()),
            )
            .child(
                h_flex()
                    .gap_4()
                    .child(
                        h_flex()
                            .items_baseline()
                            .gap_1()
                            .child(
                                div()
                                    .text_2xl()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(number(fan.rpm as f32, 0)),
                            )
                            .child(muted("rpm", cx)),
                    )
                    .child(div().flex_1().h(px(30.)).child(Sparkline::new(series))),
            )
    }

    fn editor(&self, state: &State, fan: &FanState, cx: &mut Context<Self>) -> Card {
        let id = fan.fan;
        let card = Card::new(IconName::ChartSpline, format!("Curva · {}", fan.label));
        let Some(draft) = self.drafts.get(&id).filter(|_| fan.controllable) else {
            return card.child(muted(
                "Questa ventola si può solo leggere: la velocità la decide il firmware.",
                cx,
            ));
        };
        let busy = self.backend.read(cx).busy();
        let (temp, source) = temperature(state, fan);
        let percent = temp.and_then(|t| draft.percent_at(t));
        let now = match (temp, percent) {
            (Some(t), Some(p)) => format!(
                "{source}: {} °C, la curva dà il {}%",
                number(t, 0),
                number(p, 0)
            ),
            (Some(t), None) => format!("{source}: {} °C, sotto il primo punto", number(t, 0)),
            _ => "Temperatura non disponibile".into(),
        };

        let page = cx.entity();
        let plot = CurvePlot::new("curva", draft.nodes(), draft.selected)
            .forbidden(draft.forbidden())
            .live(temp, percent)
            .on_event(move |event, window, cx| {
                page.update(cx, |this, cx| match event {
                    CurveEvent::Grab(i) => {
                        window.focus(&this.focus, cx);
                        this.edit(id, cx, |draft| draft.selected = i);
                    }
                    CurveEvent::Drag { temp, percent } => {
                        this.edit(id, cx, |draft| draft.move_to(temp, percent))
                    }
                    CurveEvent::Release => cx.notify(),
                })
            });

        let presets = h_flex()
            .gap_1()
            .flex_wrap()
            .children(PRESETS.iter().map(|preset| {
                Button::new(preset.id)
                    .small()
                    .ghost()
                    .label(preset.name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit(id, cx, |draft| draft.apply_preset(preset))
                    }))
            }));

        card.action(presets)
            .child(
                v_flex()
                    .id("editor")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(move |this, event, _, cx| this.key(id, event, cx)))
                    .gap_4()
                    .child(div().h(px(320.)).child(plot))
                    .child(self.cells(id, draft, cx)),
            )
            .child(self.fine_tuning(id, draft, now, cx))
            .child(self.actions(fan, draft, busy, cx))
    }

    /// Tutti i punti con i loro valori; un clic sceglie quello da regolare.
    fn cells(&self, fan: u8, draft: &Draft, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let hover = theme.muted;
        h_flex()
            .gap_2()
            .children(draft.nodes().iter().enumerate().map(|(i, node)| {
                let active = i == draft.selected;
                v_flex()
                    .id(("punto", i))
                    .test_support()
                    .role(Role::RadioButton)
                    .aria_label(format!("Punto {}", i + 1))
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .py_2()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(if active {
                        theme.muted_foreground
                    } else {
                        theme.border
                    })
                    .bg(theme.secondary)
                    .hover(|style| style.bg(hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus, cx);
                        this.edit(fan, cx, |draft| draft.selected = i);
                    }))
                    .child(muted(format!("{} °C", node.temp), cx))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("{}%", node.percent)),
                    )
            }))
    }

    fn fine_tuning(
        &self,
        fan: u8,
        draft: &Draft,
        now: String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(node) = draft.node() else {
            return h_flex();
        };
        let stepper =
            |name: &'static str, value: String, step: (i32, i32), cx: &mut Context<Self>| {
                let button = |sign: i32, cx: &mut Context<Self>| {
                    let (icon, verb) = if sign < 0 {
                        (IconName::Minus, "Riduci")
                    } else {
                        (IconName::Plus, "Aumenta")
                    };
                    Button::new(SharedString::from(format!("{verb}-{name}")))
                        .small()
                        .icon(icon)
                        .accessibility_label(format!("{verb} {name}"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.edit(fan, cx, |draft| draft.nudge(step.0 * sign, step.1 * sign))
                        }))
                };
                h_flex()
                    .gap_2()
                    .child(muted(name, cx))
                    .child(button(-1, cx))
                    .child(
                        div()
                            .w(px(48.))
                            .text_center()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(value),
                    )
                    .child(button(1, cx))
            };
        h_flex()
            .flex_wrap()
            .gap_x_6()
            .gap_y_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("Punto {}", draft.selected + 1)),
            )
            .child(stepper(
                "temperatura",
                format!("{} °C", node.temp),
                (1, 0),
                cx,
            ))
            .child(stepper(
                "velocità",
                format!("{}%", node.percent),
                (0, 1),
                cx,
            ))
            .child(div().flex_1())
            .child(muted(now, cx))
    }

    fn actions(
        &self,
        fan: &FanState,
        draft: &Draft,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (id, label) = (fan.fan, fan.label.clone());
        let error = draft.error();
        let changed = draft.changed();
        let command = |enabled: bool| Command::SetFanCurve {
            fan: id,
            points: draft.points(),
            enabled,
        };
        let press = |command: Command, done: String| {
            let backend = self.backend.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                send(&backend, command.clone(), done.clone(), cx)
            }
        };
        let note = match &error {
            Some(error) => h_flex()
                .gap_2()
                .text_sm()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .small()
                        .text_color(cx.theme().warning),
                )
                .child(sentence(error)),
            None => muted(
                "Le zone rosse non sono accettate: raffredderebbero troppo poco.",
                cx,
            ),
        };
        h_flex()
            .flex_wrap()
            .gap_2()
            .child(note.flex_1().min_w(px(220.)))
            .when(changed, |this| {
                this.child(
                    Button::new("annulla")
                        .ghost()
                        .label("Annulla modifiche")
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.edit(id, cx, Draft::undo)),
                        ),
                )
            })
            .when(fan.custom, |this| {
                this.child(
                    Button::new("automatica")
                        .label("Torna automatica")
                        .disabled(busy)
                        .on_click(press(
                            command(false),
                            format!("{label}: velocità automatica"),
                        )),
                )
            })
            .child(
                Button::new("applica")
                    .primary()
                    .label(if fan.custom {
                        "Applica modifiche"
                    } else {
                        "Usa questa curva"
                    })
                    .disabled(busy || error.is_some() || (fan.custom && !changed))
                    .on_click(press(command(true), format!("{label}: curva applicata"))),
            )
    }
}

impl Render for Fans {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(state) = self.backend.read(cx).state() else {
            return div();
        };
        let current = self.current(&state);
        let tiles: Vec<_> = (state.fans.iter())
            .map(|fan| {
                let active = current.is_some_and(|c| c.fan == fan.fan);
                self.tile(fan, active, cx).into_any_element()
            })
            .collect();
        let detail = match (state.manual.enabled, state.manual.source.as_str()) {
            (true, "battery") => "Modalità Manuale: le modifiche vanno nel profilo a batteria.",
            (true, _) => "Modalità Manuale: le modifiche vanno nel profilo con alimentatore.",
            _ => "Scegli una ventola e trascina i punti della sua curva.",
        };
        v_flex()
            .gap_4()
            .child(heading("Ventole", detail, cx))
            .child(h_flex().items_stretch().flex_wrap().gap_4().children(tiles))
            .children(current.map(|fan| self.editor(&state, fan, cx)))
    }
}

/// Temperatura che comanda la ventola e nome del sensore.
fn temperature(state: &State, fan: &FanState) -> (Option<f32>, SharedString) {
    if let Some(temp) = fan.temp_c {
        let source = fan.temp_source.clone();
        return (
            Some(temp),
            source.unwrap_or_else(|| "Sensore".into()).into(),
        );
    }
    if fan.fan == 2 && fan.points.len() == 8 {
        (gpu_temp(state), "GPU".into())
    } else {
        (cpu_temp(state), "CPU".into())
    }
}

/// Messaggio del demone con l'iniziale maiuscola.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}
