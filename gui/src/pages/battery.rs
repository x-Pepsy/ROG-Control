use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Sizable, h_flex,
    slider::SliderEvent,
    tab::{Tab, TabBar},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rog_control::protocol::*;

use crate::backend::{Backend, send};
use crate::history::Metric;
use crate::text::{self, number};
use crate::ui::{Card, Gauge, Level, Series, Toggle, Trend, heading, muted, row};

const PRESETS: [u8; 4] = [60, 80, 90, 100];

pub struct Battery {
    backend: Entity<Backend>,
    limit: Level,
    _subscriptions: [Subscription; 2],
}

impl Battery {
    pub fn new(backend: Entity<Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let limit = Level::new(cx);
        Self {
            _subscriptions: [
                cx.observe_in(&backend, window, |this, _, window, cx| {
                    this.sync(window, cx);
                    cx.notify();
                }),
                cx.subscribe(&limit.slider, |this, _, event: &SliderEvent, cx| {
                    if let Some(value) = this.limit.track(event) {
                        set_limit(&this.backend, value as u8, cx);
                    }
                    cx.notify();
                }),
            ],
            backend,
            limit,
        }
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.backend.read(cx);
        let state = backend.state().filter(|_| !backend.busy());
        if let Some(limit) = state.and_then(|s| s.battery.as_ref()?.charge_limit) {
            self.limit.set(i32::from(limit), 20, 100, window, cx);
        }
    }

    fn charge(&self, state: &State, battery: &BatteryState, cx: &App) -> Card {
        let color = match battery.capacity {
            0..=14 => cx.theme().danger,
            15..=29 => cx.theme().warning,
            _ => cx.theme().progress_bar,
        };
        let source = if state.ac_online {
            "Rete elettrica"
        } else {
            "Batteria"
        };
        let power = match battery.power_now_w {
            w if w > 0. => format!("{} W", number(w, 1)),
            _ => "—".into(),
        };
        let name = if state.ac_online {
            "Potenza di ricarica"
        } else {
            "Consumo del computer"
        };
        Card::new(IconName::BatteryCharging, "Carica").child(
            h_flex()
                .gap_5()
                .child(
                    Gauge::new(f32::from(battery.capacity) / 100., color)
                        .value(battery.capacity.to_string(), "%"),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_3()
                        .child(row("Stato", text::battery_status(&battery.status), cx))
                        .child(row("Alimentazione", source, cx))
                        .child(row(name, power, cx)),
                ),
        )
    }

    fn limits(&self, saved: u8, cx: &App) -> Card {
        let busy = self.backend.read(cx).busy();
        let toggle = Toggle {
            id: "limita-carica",
            icon: IconName::ShieldCheck,
            name: "Limita la ricarica",
            detail: "Fermarsi prima del 100% rallenta l'usura, utile se resti spesso collegato.",
            on: saved < 100,
        };
        let (switched, picked) = (self.backend.clone(), self.backend.clone());
        let presets = TabBar::new("soglie")
            .segmented()
            .small()
            .selected_index(
                PRESETS
                    .iter()
                    .position(|p| *p == saved)
                    .unwrap_or(usize::MAX),
            )
            .children(PRESETS.map(|p| Tab::new().label(format!("{p}%"))))
            .on_click(move |index: &usize, _, cx| set_limit(&picked, PRESETS[*index], cx));
        Card::new(IconName::BatteryMedium, "Limite di ricarica")
            .action(presets)
            .child(toggle.view(busy, cx, move |on, _, cx| {
                set_limit(&switched, if on { 80 } else { 100 }, cx)
            }))
            .child(self.limit.view(
                None,
                "Ferma la ricarica al",
                format!("{}%", self.limit.value(cx)),
                busy,
                cx,
            ))
            .child(muted("Il demone lo reimposta a ogni avvio.", cx))
    }

    fn trend(&self, cx: &App) -> Card {
        let series = Series {
            name: "Potenza".into(),
            color: cx.theme().chart_1,
            segments: self.backend.read(cx).history().series(Metric::BatteryPower),
        };
        Card::new(IconName::Activity, "Ultimi 3 minuti").child(
            div()
                .w_full()
                .h(px(230.))
                .child(Trend::new("grafico-batteria", "W", 40.).series([series])),
        )
    }
}

fn set_limit(backend: &Entity<Backend>, value: u8, cx: &mut App) {
    let done = if value < 100 {
        format!("La ricarica si ferma al {value}%")
    } else {
        "Nessun limite di ricarica".into()
    };
    send(backend, Command::SetChargeLimit { value }, done, cx);
}

impl Render for Battery {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(state) = self.backend.read(cx).state() else {
            return div();
        };
        let Some(battery) = &state.battery else {
            return div();
        };
        v_flex()
            .gap_4()
            .child(heading(
                "Batteria",
                "Stato della carica e protezione dall'usura.",
                cx,
            ))
            .child(
                h_flex()
                    .items_stretch()
                    .gap_4()
                    .child(self.charge(&state, battery, cx).flex_1())
                    .when_some(battery.charge_limit, |this, limit| {
                        this.child(self.limits(limit, cx).flex_1())
                    }),
            )
            .child(self.trend(cx))
    }
}
