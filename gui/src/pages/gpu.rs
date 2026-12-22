use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Sizable, WindowExt, h_flex,
    slider::SliderEvent,
    tab::{Tab, TabBar},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rog_control::protocol::*;

use crate::backend::{Backend, send};
use crate::desktop::{Action, Session};
use crate::history::{Metric, gpu_temp};
use crate::pages::home::{gpu_absence, thermometer};
use crate::text::{Choice, GPU_MODES, number};
use crate::ui::{Card, Level, Series, Toggle, Trend, WIDE, heading, meter, muted, row, strip};

const TRENDS: [&str; 3] = ["Temperatura", "Utilizzo", "Potenza"];

pub struct Gpu {
    backend: Entity<Backend>,
    session: Entity<Session>,
    brightness: Level,
    trend: usize,
    _subscriptions: [Subscription; 3],
}

impl Gpu {
    pub fn new(
        backend: Entity<Backend>,
        session: Entity<Session>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let brightness = Level::new(cx);
        Self {
            _subscriptions: [
                cx.observe_in(&backend, window, |this, _, window, cx| {
                    this.sync(window, cx);
                    cx.notify();
                }),
                cx.observe(&session, |_, _, cx| cx.notify()),
                cx.subscribe(&brightness.slider, |this, _, event: &SliderEvent, cx| {
                    if let Some(value) = this.brightness.track(event) {
                        let percent = value as u8;
                        let command = Command::SetDisplayBrightness { percent };
                        let done = format!("Luminosità dello schermo al {percent}%");
                        send(&this.backend, command, done, cx);
                    }
                    cx.notify();
                }),
            ],
            backend,
            session,
            brightness,
            trend: 0,
        }
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.backend.read(cx);
        let state = backend.state().filter(|_| !backend.busy());
        if let Some(backlight) = state.and_then(|s| s.backlight.clone()) {
            let percent = i32::from(backlight.percent.max(1));
            self.brightness.set(percent, 1, 100, window, cx);
        }
    }

    fn modes(&self, state: &State, wide: bool, cx: &App) -> Option<Div> {
        let gpu = &state.gpu;
        if !gpu.mux_available && !gpu.dgpu_available {
            return None;
        }
        let choices = GPU_MODES.iter().filter(|mode| match mode.id {
            "ultimate" => gpu.mux_available,
            "eco" => gpu.dgpu_available,
            _ => true,
        });
        let hybrid = matches!(gpu.mode.as_str(), "standard" | "optimized");
        let backend = self.backend.clone();
        let enabled = !self.backend.read(cx).busy();
        Some(strip(
            choices,
            &gpu.mode,
            enabled,
            wide,
            cx,
            move |mode, window, cx| {
                if hybrid && matches!(mode.id, "standard" | "optimized") {
                    switch(&backend, mode, cx);
                } else {
                    confirm(&backend, mode, window, cx);
                }
            },
        ))
    }

    fn card(&self, state: &State, cx: &App) -> Card {
        let color = cx.theme().progress_bar;
        let card = Card::new(IconName::CircuitBoard, "Scheda grafica");
        let Some(n) = &state.nvidia else {
            return card.child(gpu_absence(state, cx));
        };
        let limit = n.power_limit_w.max(1.);
        let gb = |mb: f32| number(mb / 1024., 1);
        card.action(muted(n.name.replace("NVIDIA GeForce ", ""), cx))
            .child(
                h_flex()
                    .gap_5()
                    .child(thermometer(gpu_temp(state), color, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_3()
                            .child(meter(
                                "Utilizzo",
                                format!("{} %", number(n.util_pct, 0)),
                                n.util_pct / 100.,
                                color,
                                cx,
                            ))
                            .child(meter(
                                "Potenza",
                                format!("{} / {} W", number(n.power_w, 0), number(limit, 0)),
                                n.power_w / limit,
                                color,
                                cx,
                            ))
                            .child(meter(
                                "Memoria",
                                format!("{} / {} GB", gb(n.mem_used_mb), gb(n.mem_total_mb)),
                                n.mem_used_mb / n.mem_total_mb.max(1.),
                                color,
                                cx,
                            )),
                    ),
            )
            .child(row(
                "Frequenza processore grafico",
                format!("{} MHz", number(n.clock_mhz, 0)),
                cx,
            ))
            .child(row(
                "Frequenza memoria",
                format!("{} MHz", number(n.mem_clock_mhz, 0)),
                cx,
            ))
    }

    fn trends(&self, state: &State, cx: &mut Context<Self>) -> Card {
        let limit = state.nvidia.as_ref().map_or(0., |n| n.power_limit_w);
        let (metric, unit, max) = match self.trend {
            0 => (Metric::GpuTemp, "°C", 100.),
            1 => (Metric::GpuUse, "%", 100.),
            _ => (Metric::GpuPower, "W", (limit / 40.).ceil().max(1.) * 40.),
        };
        let series = Series {
            name: "GPU".into(),
            color: cx.theme().chart_2,
            segments: self.backend.read(cx).history().series(metric),
        };
        let tabs = TabBar::new("andamento-gpu")
            .segmented()
            .small()
            .selected_index(self.trend)
            .children(TRENDS.map(|name| Tab::new().label(name)))
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.trend = *index;
                cx.notify();
            }));
        Card::new(IconName::Activity, "Ultimi 3 minuti")
            .action(tabs)
            .child(
                div()
                    .w_full()
                    .h(px(210.))
                    .child(Trend::new("grafico-gpu", unit, max).series([series])),
            )
    }

    fn screen(&self, state: &State, cx: &App) -> Option<Card> {
        let busy = self.backend.read(cx).busy();
        let session = self.session.read(cx);
        let mut items: Vec<AnyElement> = Vec::new();
        if state.backlight.is_some() {
            let value = format!("{}%", self.brightness.value(cx));
            let icon = Some(IconName::Sun);
            let level = &self.brightness;
            items.push(
                level
                    .view(icon, "Luminosità schermo", value, busy, cx)
                    .into_any_element(),
            );
        }
        if let Some(on) = state.gpu.panel_overdrive {
            let toggle = Toggle {
                id: "overdrive",
                icon: IconName::MonitorCheck,
                name: "Overdrive schermo",
                detail: "Pixel più rapidi, con meno scie nei giochi.",
                on,
            };
            let backend = self.backend.clone();
            let view = toggle.view(busy, cx, move |value, _, cx| {
                let done = if value { "attivato" } else { "disattivato" };
                let command = Command::SetPanelOverdrive { value };
                send(&backend, command, format!("Overdrive schermo {done}"), cx);
            });
            items.push(view.into_any_element());
        }
        if let Some(screen) = &session.info().screen {
            let rates = screen.rates.clone();
            let current = rates.iter().position(|r| *r == screen.rate);
            let follows = session.follows_power();
            let chooser = self.session.clone();
            items.push(
                h_flex()
                    .justify_between()
                    .gap_3()
                    .text_sm()
                    .child(
                        v_flex()
                            .child("Frequenza di aggiornamento")
                            .child(muted(format!("{} · {}", screen.output, screen.mode), cx)),
                    )
                    .child(
                        TabBar::new("frequenze")
                            .segmented()
                            .small()
                            .selected_index(current.unwrap_or(usize::MAX))
                            .children(rates.iter().map(|r| Tab::new().label(format!("{r:.0} Hz"))))
                            .on_click(move |index: &usize, _, cx| {
                                chooser.read(cx).send(Action::Rate(rates[*index]));
                            }),
                    )
                    .into_any_element(),
            );
            if state.battery.is_some() && screen.rates.len() > 1 {
                let toggle = Toggle {
                    id: "risparmio-schermo",
                    icon: IconName::BatteryMedium,
                    name: "Frequenza ridotta a batteria",
                    detail: "Torna al massimo quando colleghi l'alimentatore. Vale con ROG Control aperto.",
                    on: follows,
                };
                let session = self.session.clone();
                let view = toggle.view(false, cx, move |on, _, cx| {
                    session.update(cx, |session, cx| session.set_follows_power(on, cx));
                });
                items.push(view.into_any_element());
            }
        }
        (!items.is_empty()).then(|| Card::new(IconName::Monitor, "Schermo").children(items))
    }
}

fn switch(backend: &Entity<Backend>, mode: &Choice, cx: &mut App) {
    let command = Command::SetGpuMode {
        mode: mode.id.into(),
    };
    send(
        backend,
        command,
        format!("Modalità GPU: {}", mode.title),
        cx,
    );
}

fn confirm(backend: &Entity<Backend>, mode: &'static Choice, window: &mut Window, cx: &mut App) {
    let detail = match mode.id {
        "ultimate" => "Lo schermo passa alla GPU dedicata: più prestazioni e più consumi.",
        "eco" => {
            "La GPU dedicata si spegne del tutto: più autonomia e meno calore, ma giochi e programmi non potranno usarla."
        }
        "optimized" => {
            "La GPU dedicata resta disponibile e si spegne da sola quando nessuno la usa."
        }
        _ => "La GPU dedicata resta disponibile e la sua gestione è lasciata al sistema.",
    };
    let backend = backend.clone();
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let backend = backend.clone();
        dialog
            .title(format!("Passare a {}?", mode.title))
            .description(format!(
                "{detail} La modifica sarà completa dopo il riavvio del computer."
            ))
            .show_cancel(true)
            .cancel_text("Annulla")
            .ok_text(format!("Passa a {}", mode.title))
            .on_ok(move |_, _, cx| {
                switch(&backend, mode, cx);
                true
            })
    });
}

impl Render for Gpu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(state) = self.backend.read(cx).state() else {
            return div();
        };
        let state = &*state;
        let wide = window.viewport_size().width >= WIDE;
        let screen = self.screen(state, cx);
        let live = state.nvidia.is_some();
        let modes = self.modes(state, wide, cx);
        let detail = if modes.is_some() {
            "Quale scheda grafica usare e come si comporta lo schermo."
        } else {
            "Attività della scheda grafica e impostazioni dello schermo."
        };
        v_flex()
            .gap_4()
            .child(heading("GPU e schermo", detail, cx))
            .children(modes)
            .child(
                h_flex()
                    .items_stretch()
                    .gap_4()
                    .child(self.card(state, cx).flex_1())
                    .when(live, |this| this.child(self.trends(state, cx).flex_1())),
            )
            .children(screen)
    }
}
