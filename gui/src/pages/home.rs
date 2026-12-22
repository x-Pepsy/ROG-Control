use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Sizable, h_flex,
    slider::{Slider, SliderEvent, SliderState},
    switch::Switch,
    tab::{Tab, TabBar},
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rog_control::protocol::*;

use crate::backend::Backend;
use crate::history::{Metric, cpu_temp, gpu_temp};
use crate::text::{self, MODES, number};
use crate::theme::heat;
use crate::ui::{Card, Gauge, Series, Sparkline, Trend, bar, meter, muted, pill, row};

/// Sotto questa larghezza della finestra la colonna destra scende in fondo.
const WIDE: Pixels = px(1180.);

const TRENDS: [&str; 3] = ["Temperature", "Utilizzo", "Ventole"];

/// Cursore collegato a un valore del demone. Il comando parte al rilascio.
struct Level {
    slider: Entity<SliderState>,
    dragging: bool,
}

#[derive(Clone, Copy)]
enum LevelKind {
    Display,
    Keyboard,
}

pub struct Home {
    backend: Entity<Backend>,
    trend: usize,
    display: Level,
    keyboard: Level,
    _subscriptions: Vec<Subscription>,
}

impl Home {
    pub fn new(backend: Entity<Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = vec![cx.observe_in(&backend, window, |this, _, window, cx| {
            this.sync(window, cx);
            cx.notify();
        })];
        let mut level = |kind: LevelKind, min: f32, max: f32, cx: &mut Context<Self>| {
            let slider = cx.new(|_| SliderState::new().min(min).max(max).step(1.));
            subscriptions.push(cx.subscribe(&slider, move |this, _, event, cx| {
                this.slide(kind, event, cx)
            }));
            Level {
                slider,
                dragging: false,
            }
        };
        Self {
            display: level(LevelKind::Display, 1., 100., cx),
            keyboard: level(LevelKind::Keyboard, 0., 3., cx),
            backend,
            trend: 0,
            _subscriptions: subscriptions,
        }
    }

    /// Porta i cursori sui valori del demone, tranne quello che si sta muovendo.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.backend.read(cx);
        let Some(state) = backend.state().filter(|_| !backend.busy()) else {
            return;
        };
        let mut set = |level: &Level, value: f32, max: f32| {
            let slider = level.slider.read(cx);
            let current = (slider.value().start(), slider.max_value());
            if !level.dragging && current != (value, max) {
                level.slider.update(cx, |slider, cx| {
                    slider.set_max(max, window, cx);
                    slider.set_value(value, window, cx);
                });
            }
        };
        if let Some(backlight) = &state.backlight {
            set(&self.display, f32::from(backlight.percent.max(1)), 100.);
        }
        if let Some(k) = &state.keyboard {
            let max = f32::from(k.max_brightness.max(1));
            set(&self.keyboard, f32::from(k.brightness), max);
        }
    }

    fn slide(&mut self, kind: LevelKind, event: &SliderEvent, cx: &mut Context<Self>) {
        let level = match kind {
            LevelKind::Display => &mut self.display,
            LevelKind::Keyboard => &mut self.keyboard,
        };
        level.dragging = matches!(event, SliderEvent::Change(_));
        if let SliderEvent::Release(value) = event {
            let value = value.start().round() as u8;
            let (command, done) = match kind {
                LevelKind::Display => (
                    Command::SetDisplayBrightness { percent: value },
                    format!("Luminosità dello schermo al {value}%"),
                ),
                LevelKind::Keyboard if value == 0 => (
                    Command::SetKbdBrightness { value },
                    "Retroilluminazione spenta".to_string(),
                ),
                LevelKind::Keyboard => (
                    Command::SetKbdBrightness { value },
                    format!("Retroilluminazione al livello {value}"),
                ),
            };
            self.send(command, done, cx);
        }
        cx.notify();
    }

    fn send(&self, command: Command, done: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.backend
            .update(cx, |backend, cx| backend.send(command, done, cx));
    }

    fn series(&self, name: &str, metric: Metric, color: Hsla, cx: &App) -> Series {
        Series {
            name: name.to_string().into(),
            color,
            segments: self.backend.read(cx).history().series(metric),
        }
    }

    fn header(&self, state: &State, cx: &App) -> impl IntoElement {
        let system = &state.system;
        let power = match (&state.battery, state.ac_online) {
            (Some(b), false) => pill(
                IconName::BatteryMedium,
                format!("Batteria {}%", b.capacity),
                cx,
            ),
            _ => pill(IconName::Plug, "Rete elettrica", cx),
        };
        h_flex()
            .justify_between()
            .gap_4()
            .child(
                v_flex()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .truncate()
                            .text_2xl()
                            .font_weight(FontWeight::BOLD)
                            .child(model_name(system)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("Acceso da {}", text::uptime(system.uptime_secs))),
                    ),
            )
            .child(h_flex().gap_2().child(power).when(
                state.gpu.mux_available || state.gpu.dgpu_available,
                |this| {
                    this.child(pill(
                        IconName::CircuitBoard,
                        format!("GPU {}", text::gpu_mode(&state.gpu.mode)),
                        cx,
                    ))
                },
            ))
    }

    fn modes(&self, state: &State, wide: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.backend.read(cx).busy();
        h_flex()
            .gap_3()
            .items_stretch()
            .children(MODES.iter().map(|mode| {
                let active = state.operating_mode == mode.id;
                let theme = cx.theme();
                let (border, background, icon_bg, icon_color) = if active {
                    (
                        theme.primary,
                        theme.primary.opacity(0.14),
                        theme.primary,
                        theme.primary_foreground,
                    )
                } else {
                    (
                        theme.border,
                        theme.group_box,
                        theme.muted,
                        theme.muted_foreground,
                    )
                };
                let hover = theme.secondary_hover;
                h_flex()
                    .when(!wide, |this| this.flex_col().items_start())
                    .id(mode.id)
                    .test_support()
                    .role(Role::RadioButton)
                    .aria_label(mode.title)
                    .flex_1()
                    .min_w_0()
                    .p_3()
                    .gap_3()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(border)
                    .bg(background)
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .size(px(38.))
                            .justify_center()
                            .rounded(theme.radius)
                            .bg(icon_bg)
                            .child(Icon::new(mode.icon).text_color(icon_color)),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .max_w_full()
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(mode.title),
                            )
                            .child(muted(mode.detail, cx).truncate()),
                    )
                    .when(!active && !busy, |this| {
                        this.hover(|style| style.bg(hover)).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.send(
                                    Command::SetOperatingMode {
                                        mode: mode.id.to_string(),
                                    },
                                    format!("Modalità {} attiva", mode.title),
                                    cx,
                                );
                            },
                        ))
                    })
            }))
    }

    fn cpu(&self, state: &State, cx: &App) -> Card {
        let color = cx.theme().chart_1;
        let temp = cpu_temp(state);
        let frequency = match state.cpu.freq_mhz {
            mhz if mhz > 0. => format!("{} GHz", number(mhz / 1000., 2)),
            _ => "—".to_string(),
        };
        let boost = match state.system.cpu_boost {
            Some(true) => "Attivo",
            Some(false) => "Spento",
            None => "—",
        };
        Card::new(IconName::Cpu, "Processore").child(
            h_flex().gap_5().child(thermometer(temp, color, cx)).child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .child(meter(
                        "Utilizzo",
                        format!("{} %", number(state.cpu.usage_pct, 0)),
                        state.cpu.usage_pct / 100.,
                        color,
                        cx,
                    ))
                    .child(row("Frequenza", frequency, cx))
                    .child(row("Turbo Boost", boost, cx)),
            ),
        )
    }

    fn gpu(&self, state: &State, cx: &App) -> Card {
        let color = cx.theme().chart_2;
        let card = Card::new(IconName::CircuitBoard, "Scheda grafica");
        let Some(n) = &state.nvidia else {
            let (icon, title, detail) = if state.gpu.nvidia_power == "suspended" {
                (
                    IconName::Moon,
                    "GPU NVIDIA a riposo",
                    "Si riattiva da sola quando un programma la usa.",
                )
            } else if state.gpu.dgpu_disabled {
                (
                    IconName::PowerOff,
                    "GPU dedicata disattivata",
                    "La modalità Eco usa solo la grafica integrata.",
                )
            } else {
                (
                    IconName::CircuitBoard,
                    "Nessun dato",
                    "Il driver della GPU non fornisce letture.",
                )
            };
            return card.child(
                h_flex()
                    .gap_5()
                    .child(thermometer(gpu_temp(state), color, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(Icon::new(icon).text_color(color))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(muted(detail, cx)),
                    ),
            );
        };
        let limit = n.power_limit_w.max(1.);
        card.action(muted(n.name.replace("NVIDIA GeForce ", ""), cx))
            .child(
                h_flex()
                    .gap_5()
                    .child(thermometer(Some(n.temp_c), color, cx))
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
                            .child(row(
                                "Frequenza",
                                format!("{} MHz", number(n.clock_mhz, 0)),
                                cx,
                            )),
                    ),
            )
    }

    fn trends(&self, state: &State, cx: &mut Context<Self>) -> Card {
        let theme = cx.theme();
        let (blue, green, amber) = (theme.chart_1, theme.chart_2, theme.chart_3);
        let chart = match self.trend {
            0 => Trend::new("temperature", "°C", 100.).series([
                self.series("CPU", Metric::CpuTemp, blue, cx),
                self.series("GPU", Metric::GpuTemp, green, cx),
            ]),
            1 => Trend::new("utilizzo", "%", 100.).series([
                self.series("CPU", Metric::CpuUse, blue, cx),
                self.series("GPU", Metric::GpuUse, green, cx),
            ]),
            _ => Trend::new("ventole", "rpm", 4000.).series(
                (spinning(state).iter().zip([blue, green, amber]))
                    .map(|(fan, color)| self.series(&fan.label, Metric::Fan(fan.fan), color, cx)),
            ),
        };
        let tabs = TabBar::new("andamento")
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
            .child(div().w_full().h(px(236.)).child(chart))
    }

    fn fans(&self, state: &State, cx: &App) -> Card {
        let fans = spinning(state);
        let color = cx.theme().chart_1;
        Card::new(IconName::Fan, "Ventole")
            .when(fans.is_empty(), |this| {
                this.child(muted("Nessuna ventola in funzione.", cx))
            })
            .children(fans.into_iter().map(|fan| {
                h_flex()
                    .gap_3()
                    .child(
                        v_flex()
                            .w(px(92.))
                            .flex_shrink_0()
                            .child(muted(fan.label.clone(), cx).truncate())
                            .child(
                                h_flex()
                                    .items_baseline()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xl()
                                            .font_weight(FontWeight::BOLD)
                                            .child(number(fan.rpm as f32, 0)),
                                    )
                                    .child(muted("rpm", cx)),
                            ),
                    )
                    .child(div().flex_1().h(px(34.)).child(Sparkline::new(self.series(
                        &fan.label,
                        Metric::Fan(fan.fan),
                        color,
                        cx,
                    ))))
                    .child(h_flex().w(px(92.)).flex_shrink_0().justify_end().child(
                        Tag::secondary().small().child(if fan.custom {
                            "Personalizzata"
                        } else {
                            "Automatica"
                        }),
                    ))
            }))
    }

    fn battery(&self, battery: &BatteryState, cx: &App) -> Card {
        let color = match battery.capacity {
            0..=14 => cx.theme().danger,
            15..=29 => cx.theme().warning,
            _ => cx.theme().success,
        };
        let limit = battery.charge_limit.filter(|l| *l < 100);
        Card::new(IconName::BatteryCharging, "Batteria")
            .action(muted(text::battery_status(&battery.status), cx))
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .items_baseline()
                            .justify_between()
                            .child(
                                div()
                                    .text_3xl()
                                    .line_height(relative(1.))
                                    .font_weight(FontWeight::BOLD)
                                    .child(format!("{}%", battery.capacity)),
                            )
                            .when(battery.power_now_w > 0., |this| {
                                this.child(
                                    div()
                                        .text_sm()
                                        .child(format!("{} W", number(battery.power_now_w, 1))),
                                )
                            }),
                    )
                    .child(
                        bar(f32::from(battery.capacity) / 100., color, cx).when_some(
                            limit,
                            |this, limit| {
                                this.child(
                                    div()
                                        .absolute()
                                        .top(px(-3.))
                                        .left(relative(f32::from(limit) / 100.))
                                        .w(px(2.))
                                        .h(px(12.))
                                        .bg(cx.theme().foreground),
                                )
                            },
                        ),
                    )
                    .child(muted(
                        match limit {
                            Some(limit) => format!("Limite di carica: {limit}%"),
                            None => "Nessun limite di carica".to_string(),
                        },
                        cx,
                    )),
            )
    }

    fn storage(&self, state: &State, cx: &App) -> Card {
        let (memory, disk) = (&state.memory, &state.storage);
        let color = |fraction: f32| {
            if fraction >= 0.9 {
                cx.theme().warning
            } else {
                cx.theme().chart_1
            }
        };
        let ram = memory.used_mb as f32 / memory.total_mb.max(1) as f32;
        let full = disk.used_gb / disk.total_gb.max(1.);
        let gb = |mb: u64| number(mb as f32 / 1024., 1);
        Card::new(IconName::MemoryStick, "Memoria e disco")
            .child(meter(
                "RAM",
                format!("{} / {} GB", gb(memory.used_mb), gb(memory.total_mb)),
                ram,
                color(ram),
                cx,
            ))
            .when_some(state.nvidia.as_ref(), |this, n| {
                let vram = n.mem_used_mb / n.mem_total_mb.max(1.);
                this.child(meter(
                    "Memoria GPU",
                    format!(
                        "{} / {} GB",
                        number(n.mem_used_mb / 1024., 1),
                        number(n.mem_total_mb / 1024., 1)
                    ),
                    vram,
                    color(vram),
                    cx,
                ))
            })
            .child(meter(
                "Disco",
                format!(
                    "{} / {} GB",
                    number(disk.used_gb, 0),
                    number(disk.total_gb, 0)
                ),
                full,
                color(full),
                cx,
            ))
    }

    fn sensors(&self, state: &State, cx: &App) -> Card {
        let normal = cx.theme().chart_1;
        Card::new(IconName::Thermometer, "Sensori").child(
            v_flex()
                .gap_2()
                .when(state.temps.is_empty(), |this| {
                    this.child(muted("Nessun sensore disponibile.", cx))
                })
                .children(state.temps.iter().take(6).map(|t| {
                    h_flex()
                        .gap_3()
                        .text_sm()
                        .child(
                            div()
                                .w(px(120.))
                                .truncate()
                                .text_color(cx.theme().muted_foreground)
                                .child(t.label.clone()),
                        )
                        .child(div().flex_1().child(bar(
                            t.celsius / 100.,
                            heat(t.celsius, normal, cx),
                            cx,
                        )))
                        .child(
                            div()
                                .w(px(48.))
                                .text_right()
                                .child(format!("{} °C", number(t.celsius, 0))),
                        )
                })),
        )
    }

    fn quick(&self, state: &State, cx: &mut Context<Self>) -> Option<Card> {
        let busy = self.backend.read(cx).busy();
        let level =
            |icon: IconName, name: &'static str, value: String, slider: &Level, cx: &App| {
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(
                                Icon::new(icon)
                                    .small()
                                    .text_color(cx.theme().muted_foreground),
                            )
                            .child(div().flex_1().child(name))
                            .child(value),
                    )
                    .child(
                        Slider::new(&slider.slider)
                            .accessibility_label(name)
                            .disabled(busy),
                    )
            };
        let mut items: Vec<AnyElement> = Vec::new();
        if state.backlight.is_some() {
            let value = self.display.slider.read(cx).value().start();
            let value = format!("{value:.0}%");
            items.push(
                level(
                    IconName::Sun,
                    "Luminosità schermo",
                    value,
                    &self.display,
                    cx,
                )
                .into_any_element(),
            );
        }
        if state.keyboard.is_some() {
            let value = match self.keyboard.slider.read(cx).value().start() as u8 {
                0 => "Spenta".to_string(),
                level => format!("Livello {level}"),
            };
            items.push(
                level(
                    IconName::Keyboard,
                    "Luce tastiera",
                    value,
                    &self.keyboard,
                    cx,
                )
                .into_any_element(),
            );
        }
        type Build = fn(bool) -> Command;
        let switches: [(&str, &str, IconName, Option<bool>, Build); 3] = [
            (
                "boost",
                "Turbo Boost CPU",
                IconName::Zap,
                state.system.cpu_boost,
                |value| Command::SetCpuBoost { value },
            ),
            (
                "overdrive",
                "Overdrive schermo",
                IconName::MonitorCheck,
                state.gpu.panel_overdrive,
                |value| Command::SetPanelOverdrive { value },
            ),
            (
                "boot-sound",
                "Suono di avvio",
                IconName::Volume2,
                state.gpu.boot_sound,
                |value| Command::SetBootSound { value },
            ),
        ];
        for (id, name, icon, value, build) in switches {
            let Some(on) = value else { continue };
            items.push(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .child(
                        Icon::new(icon)
                            .small()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(div().flex_1().child(name))
                    .child(
                        Switch::new(id)
                            .accessibility_label(name)
                            .checked(on)
                            .color(cx.theme().primary)
                            .disabled(busy)
                            .on_change(cx.listener(move |this, on: &bool, _, cx| {
                                let done = if *on { "attivato" } else { "disattivato" };
                                this.send(build(*on), format!("{name} {done}"), cx);
                            })),
                    )
                    .into_any_element(),
            );
        }
        (!items.is_empty())
            .then(|| Card::new(IconName::SlidersHorizontal, "Controlli rapidi").children(items))
    }

    fn aura(&self, state: &State, cx: &App) -> Option<Card> {
        state.aura_device.as_ref()?;
        let card = Card::new(IconName::Palette, "Illuminazione Aura");
        let Some(aura) = &state.aura else {
            return Some(card.child(muted("Nessun effetto ancora impostato da qui.", cx)));
        };
        let color = |c: [u8; 3]| rgb(u32::from_be_bytes([0, c[0], c[1], c[2]]));
        let hex = |c: [u8; 3]| format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]);
        // Statico, stroboscopio e flash usano un colore; respiro e stelle due.
        let two = matches!(aura.mode, 1 | 4);
        let generated = matches!(aura.mode, 2 | 3 | 5 | 6);
        let strip = div().h(px(36.)).rounded(cx.theme().radius);
        let (strip, detail) = if generated {
            let colors = [0xff3b30, 0xffcc00, 0x34c759, 0x32ade6, 0xaf52de, 0xff3b30];
            let strip = h_flex()
                .h(px(36.))
                .rounded(cx.theme().radius)
                .overflow_hidden()
                .children(colors.windows(2).map(|pair| {
                    div().flex_1().h_full().bg(linear_gradient(
                        90.,
                        linear_color_stop(rgb(pair[0]), 0.),
                        linear_color_stop(rgb(pair[1]), 1.),
                    ))
                }));
            (strip, "Colori automatici".to_string())
        } else if two {
            let strip = strip.bg(linear_gradient(
                90.,
                linear_color_stop(color(aura.colour1), 0.),
                linear_color_stop(color(aura.colour2), 1.),
            ));
            let detail = format!("{} e {}", hex(aura.colour1), hex(aura.colour2));
            (strip, detail)
        } else {
            (strip.bg(color(aura.colour1)), hex(aura.colour1))
        };
        Some(
            card.child(strip)
                .child(row(text::aura_mode(aura.mode), detail, cx)),
        )
    }
}

impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(state) = self.backend.read(cx).state() else {
            return div().into_any_element();
        };
        let state = &*state;
        let wide = window.viewport_size().width >= WIDE;

        let mut side = vec![self.fans(state, cx)];
        side.extend(state.battery.as_ref().map(|b| self.battery(b, cx)));
        side.extend(self.quick(state, cx));
        side.extend(self.aura(state, cx));
        // Senza batteria la colonna destra ha spazio anche per la memoria.
        let mut bottom = vec![self.sensors(state, cx)];
        if state.battery.is_some() {
            bottom.push(self.storage(state, cx));
        } else {
            side.insert(1, self.storage(state, cx));
        }

        let main = v_flex()
            .min_w_0()
            .gap_4()
            .child(
                h_flex()
                    .items_stretch()
                    .gap_4()
                    .child(self.cpu(state, cx).flex_1())
                    .child(self.gpu(state, cx).flex_1()),
            )
            .child(self.trends(state, cx))
            .child(
                h_flex()
                    .items_stretch()
                    .gap_4()
                    .children(bottom.into_iter().map(|card| card.flex_1())),
            );
        let content = if wide {
            h_flex()
                .items_start()
                .gap_4()
                .child(main.flex_1())
                .child(v_flex().w(px(320.)).flex_shrink_0().gap_4().children(side))
        } else {
            let (mut left, mut right) = (Vec::new(), Vec::new());
            for (i, card) in side.into_iter().enumerate() {
                if i % 2 == 0 { &mut left } else { &mut right }.push(card);
            }
            v_flex()
                .gap_4()
                .child(main)
                .child(h_flex().items_start().gap_4().children(
                    [left, right].map(|cards| v_flex().flex_1().min_w_0().gap_4().children(cards)),
                ))
        };
        v_flex()
            .gap_4()
            .child(self.header(state, cx))
            .when(!state.profile.choices.is_empty(), |this| {
                this.child(self.modes(state, wide, cx))
            })
            .child(content)
            .into_any_element()
    }
}

/// Ventole da mostrare in breve: quelle che girano o che hanno una curva.
fn spinning(state: &State) -> Vec<&FanState> {
    let mut fans: Vec<_> = (state.fans.iter())
        .filter(|f| f.rpm > 0 || f.custom)
        .collect();
    fans.truncate(3);
    fans
}

/// Il nome che il firmware ripete due volte ("ROG Strix G713RM_G713RM").
fn model_name(system: &SystemInfo) -> String {
    let name = &system.model;
    match name.rsplit_once('_') {
        _ if name.is_empty() => "Computer ASUS".into(),
        Some((model, board)) if model.ends_with(board) => model.into(),
        _ => name.clone(),
    }
}

fn thermometer(temp: Option<f32>, normal: Hsla, cx: &App) -> Gauge {
    match temp {
        Some(t) => Gauge::new(t / 100., heat(t, normal, cx)).value(number(t, 0), "°C"),
        None => Gauge::new(0., normal).value("—", "°C"),
    }
}
