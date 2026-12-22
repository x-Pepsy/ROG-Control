use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Disableable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    slider::SliderEvent,
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rog_control::protocol::*;

use crate::backend::{Backend, send};
use crate::pages::modes;
use crate::text::{self, number};
use crate::ui::{Card, Level, Toggle, WIDE, heading, muted, row};

#[derive(Clone, Copy, PartialEq)]
enum Knob {
    Spl,
    Sppt,
    Fppt,
    GpuTemp,
    GpuBoost,
    Core,
    Memory,
    Power,
}

const KNOBS: [Knob; 8] = [
    Knob::Spl,
    Knob::Sppt,
    Knob::Fppt,
    Knob::GpuTemp,
    Knob::GpuBoost,
    Knob::Core,
    Knob::Memory,
    Knob::Power,
];

/// Valori in vigore nel demone.
#[derive(Clone, Copy, PartialEq)]
struct Applied {
    cpu: Option<PptLimits>,
    gpu: Option<NvLimits>,
    clocks: GpuOffsets,
    power: Option<GpuPowerLimit>,
}

pub struct Performance {
    backend: Entity<Backend>,
    levels: [Level; 8],
    /// Limiti personalizzati accesi, anche se non ancora applicati.
    cpu_custom: bool,
    gpu_custom: bool,
    applied: Option<Applied>,
    _subscriptions: Vec<Subscription>,
}

impl Performance {
    pub fn new(backend: Entity<Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = vec![cx.observe_in(&backend, window, |this, _, window, cx| {
            this.sync(window, cx);
            cx.notify();
        })];
        let levels = KNOBS.map(|knob| {
            let level = Level::new(cx);
            let slider = &level.slider;
            subscriptions.push(cx.subscribe_in(
                slider,
                window,
                move |this, _, event: &SliderEvent, window, cx| {
                    this.levels[knob as usize].track(event);
                    this.keep_order(knob, window, cx);
                    cx.notify();
                },
            ));
            level
        });
        Self {
            backend,
            levels,
            cpu_custom: false,
            gpu_custom: false,
            applied: None,
            _subscriptions: subscriptions,
        }
    }

    fn value(&self, knob: Knob, cx: &App) -> i32 {
        self.levels[knob as usize].value(cx)
    }

    /// Porta i cursori sui valori del demone, solo quando questi cambiano:
    /// una regolazione non ancora applicata non va persa.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.backend.read(cx);
        let Some(state) = backend.state().filter(|_| !backend.busy()) else {
            return;
        };
        let now = Applied {
            cpu: state.ppt.custom,
            gpu: state.gpu.nv_custom,
            clocks: GpuOffsets {
                base: state.gpu.base_clock_offset,
                memory: state.gpu.memory_clock_offset,
            },
            power: state.gpu.power_limit,
        };
        let before = self.applied.replace(now);
        let limits = &state.limits;
        let mut set = |knob: Knob, value: i32, range: ValueRange| {
            self.levels[knob as usize].set(value, range.min, range.max, window, cx)
        };
        if before.is_none_or(|b| b.cpu != now.cpu) {
            self.cpu_custom = now.cpu.is_some();
            let ranges = [limits.ppt_spl, limits.ppt_sppt, limits.ppt_fppt];
            // Senza limiti scelti si parte dal massimo, che non frena nulla.
            let values = now.cpu.map_or(ranges.map(|r| r.max), |p| {
                [p.spl, p.sppt, p.fppt].map(i32::from)
            });
            for ((knob, value), range) in KNOBS.into_iter().zip(values).zip(ranges) {
                set(knob, value, range);
            }
        }
        if before.is_none_or(|b| b.gpu != now.gpu) {
            self.gpu_custom = now.gpu.is_some();
            let (temp, boost) = (limits.gpu_temp, limits.gpu_boost);
            let values = now.gpu.map_or((temp.max, boost.max), |n| {
                (i32::from(n.temp_target), i32::from(n.dynamic_boost))
            });
            set(Knob::GpuTemp, values.0, temp);
            set(Knob::GpuBoost, values.1, boost);
        }
        if before.is_none_or(|b| b.clocks != now.clocks) {
            set(Knob::Core, now.clocks.base, limits.gpu_base);
            set(Knob::Memory, now.clocks.memory, limits.gpu_mem);
        }
        if let Some(p) = now.power
            && before.is_none_or(|b| b.power != now.power)
        {
            let range = ValueRange {
                min: p.min as i32,
                max: p.max as i32,
            };
            set(Knob::Power, p.current as i32, range);
        }
    }

    /// Il demone accetta solo continua ≤ prolungata ≤ picco: un cursore
    /// spinge gli altri.
    fn keep_order(&mut self, moved: Knob, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.backend.read(cx).state() else {
            return;
        };
        let limits = &state.limits;
        let ranges = [limits.ppt_spl, limits.ppt_sppt, limits.ppt_fppt];
        let value = self.value(moved, cx);
        for (i, range) in ranges.into_iter().enumerate() {
            let current = self.levels[i].value(cx);
            let wanted = match i.cmp(&(moved as usize)) {
                _ if moved as usize > 2 => return,
                std::cmp::Ordering::Less => current.min(value),
                std::cmp::Ordering::Equal => continue,
                std::cmp::Ordering::Greater => current.max(value),
            };
            let wanted = wanted.clamp(range.min, range.max.max(range.min));
            self.levels[i].set(wanted, range.min, range.max, window, cx);
        }
    }

    fn cpu_draft(&self, cx: &App) -> PptLimits {
        let [spl, sppt, fppt] =
            [Knob::Spl, Knob::Sppt, Knob::Fppt].map(|knob| self.value(knob, cx) as u8);
        let state = self.backend.read(cx).state();
        // Dove il picco non esiste il demone vuole comunque un valore ordinato.
        let supported = state.is_some_and(|s| s.limits.fppt_supported);
        let fppt = if supported { fppt } else { sppt };
        PptLimits { spl, sppt, fppt }
    }

    fn gpu_draft(&self, cx: &App) -> NvLimits {
        NvLimits {
            temp_target: self.value(Knob::GpuTemp, cx) as u8,
            dynamic_boost: self.value(Knob::GpuBoost, cx) as u8,
        }
    }

    /// Cursore con i suoi estremi scritti sotto.
    fn knob(
        &self,
        knob: Knob,
        name: &'static str,
        range: ValueRange,
        unit: &str,
        cx: &App,
    ) -> impl IntoElement {
        let busy = self.backend.read(cx).busy();
        let show = |value: i32| match knob {
            Knob::Core | Knob::Memory if value > 0 => {
                format!("+{} {unit}", number(value as f32, 0))
            }
            _ => format!("{} {unit}", number(value as f32, 0)),
        };
        self.levels[knob as usize]
            .view(None, name, show(self.value(knob, cx)), busy, cx)
            .child(
                h_flex()
                    .justify_between()
                    .child(muted(show(range.min), cx))
                    .child(muted(show(range.max), cx)),
            )
    }

    fn apply_row(
        &self,
        id: &'static str,
        note: &'static str,
        enabled: bool,
        cx: &App,
        press: impl Fn(&mut App) + 'static,
    ) -> Div {
        let busy = self.backend.read(cx).busy();
        h_flex()
            .gap_3()
            .child(muted(note, cx).flex_1().min_w_0())
            .child(
                Button::new(id)
                    .primary()
                    .label("Applica")
                    .disabled(busy || !enabled)
                    .on_click(move |_, _, cx| press(cx)),
            )
    }

    fn cpu_limits(&self, state: &State, cx: &mut Context<Self>) -> Option<Card> {
        let limits = &state.limits;
        if !limits.ppt_supported {
            return None;
        }
        let busy = self.backend.read(cx).busy();
        let (page, backend) = (cx.entity(), self.backend.clone());
        let applied = state.ppt.custom;
        let toggle = Toggle {
            id: "limiti-cpu",
            icon: IconName::SlidersHorizontal,
            name: "Limiti personalizzati",
            detail: "Da spento decide il firmware, in base alla modalità.",
            on: self.cpu_custom,
        };
        let card = Card::new(IconName::Cpu, "Potenza del processore").child(toggle.view(
            busy,
            cx,
            move |on, _, cx| {
                if !on && applied.is_some() {
                    let command = Command::SetPpt { limits: None };
                    send(&backend, command, "Potenza della CPU automatica", cx);
                    // L'interruttore segue il demone, quando conferma.
                    return;
                }
                page.update(cx, |this, cx| {
                    this.cpu_custom = on;
                    cx.notify();
                });
            },
        ));
        if !self.cpu_custom {
            return Some(card);
        }
        let draft = self.cpu_draft(cx);
        let backend = self.backend.clone();
        Some(
            card.child(self.knob(Knob::Spl, "Continua (SPL)", limits.ppt_spl, "W", cx))
                .child(self.knob(Knob::Sppt, "Prolungata (SPPT)", limits.ppt_sppt, "W", cx))
                .when(limits.fppt_supported, |this| {
                    this.child(self.knob(Knob::Fppt, "Picco (FPPT)", limits.ppt_fppt, "W", cx))
                })
                .child(self.apply_row(
                    "applica-cpu",
                    "Più watt danno più velocità, ma anche più calore e rumore.",
                    applied != Some(draft),
                    cx,
                    move |cx| {
                        let limits = Some(draft);
                        send(
                            &backend,
                            Command::SetPpt { limits },
                            "Potenza della CPU applicata",
                            cx,
                        )
                    },
                )),
        )
    }

    fn gpu_limits(&self, state: &State, cx: &mut Context<Self>) -> Option<Card> {
        if !state.gpu.nv_limits_supported {
            return None;
        }
        let limits = &state.limits;
        let busy = self.backend.read(cx).busy();
        let (page, backend) = (cx.entity(), self.backend.clone());
        let applied = state.gpu.nv_custom;
        let toggle = Toggle {
            id: "limiti-gpu",
            icon: IconName::SlidersHorizontal,
            name: "Limiti personalizzati",
            detail: "Da spento decide il firmware, in base alla modalità.",
            on: self.gpu_custom,
        };
        let card = Card::new(IconName::CircuitBoard, "Potenza della scheda grafica").child(
            toggle.view(busy, cx, move |on, _, cx| {
                if !on && applied.is_some() {
                    let command = Command::SetNvLimits { limits: None };
                    send(&backend, command, "Potenza della GPU automatica", cx);
                    // L'interruttore segue il demone, quando conferma.
                    return;
                }
                page.update(cx, |this, cx| {
                    this.gpu_custom = on;
                    cx.notify();
                });
            }),
        );
        if !self.gpu_custom {
            return Some(card);
        }
        let draft = self.gpu_draft(cx);
        let backend = self.backend.clone();
        Some(
            card.child(self.knob(
                Knob::GpuTemp,
                "Temperatura massima",
                limits.gpu_temp,
                "°C",
                cx,
            ))
            .child(self.knob(Knob::GpuBoost, "Dynamic Boost", limits.gpu_boost, "W", cx))
            .child(self.apply_row(
                "applica-gpu",
                "Dynamic Boost sposta potenza dalla CPU alla GPU quando serve.",
                applied != Some(draft),
                cx,
                move |cx| {
                    let limits = Some(draft);
                    send(
                        &backend,
                        Command::SetNvLimits { limits },
                        "Potenza della GPU applicata",
                        cx,
                    )
                },
            )),
        )
    }

    fn clocks(&self, state: &State, cx: &App) -> Option<Card> {
        let gpu = &state.gpu;
        if !gpu.offsets_supported && gpu.power_limit.is_none() {
            return None;
        }
        let applied = GpuOffsets {
            base: gpu.base_clock_offset,
            memory: gpu.memory_clock_offset,
        };
        let offsets = GpuOffsets {
            base: self.value(Knob::Core, cx),
            memory: self.value(Knob::Memory, cx),
        };
        let new_offsets = (gpu.offsets_supported && offsets != applied).then_some(offsets);
        let watts = self.value(Knob::Power, cx) as u32;
        // Il valore predefinito si chiede come tale: segue il driver.
        let new_limit = (gpu.power_limit.filter(|p| p.current != watts))
            .map(|p| (watts != p.default).then_some(watts));
        let modified = applied != GpuOffsets::default()
            || gpu.power_limit.is_some_and(|p| p.current != p.default);

        let (apply, reset) = (self.backend.clone(), self.backend.clone());
        let (has_offsets, has_limit) = (gpu.offsets_supported, gpu.power_limit.is_some());
        let limits = &state.limits;
        let card = Card::new(IconName::Zap, "Frequenze della scheda grafica")
            .when(modified, |this| {
                this.action(
                    Button::new("ripristina-frequenze")
                        .small()
                        .label("Valori di fabbrica")
                        .disabled(self.backend.read(cx).busy())
                        .on_click(move |_, _, cx| {
                            if has_offsets {
                                let offsets = GpuOffsets::default();
                                let command = Command::SetGpuOffsets { offsets };
                                send(&reset, command, "Frequenze della GPU di fabbrica", cx);
                            }
                            if has_limit {
                                let command = Command::SetGpuPowerLimit { watts: None };
                                send(&reset, command, "Limite di potenza di fabbrica", cx);
                            }
                        }),
                )
            })
            .when(has_offsets, |this| {
                this.child(self.knob(Knob::Core, "Processore grafico", limits.gpu_base, "MHz", cx))
                    .child(self.knob(Knob::Memory, "Memoria video", limits.gpu_mem, "MHz", cx))
            })
            .when_some(gpu.power_limit, |this, p| {
                let range = ValueRange {
                    min: p.min as i32,
                    max: p.max as i32,
                };
                this.child(self.knob(Knob::Power, "Limite di potenza", range, "W", cx))
            });
        Some(card.child(self.apply_row(
            "applica-frequenze",
            "Sali a piccoli passi: valori troppo alti possono bloccare giochi e desktop.",
            new_offsets.is_some() || new_limit.is_some(),
            cx,
            move |cx| {
                if let Some(offsets) = new_offsets {
                    let command = Command::SetGpuOffsets { offsets };
                    send(&apply, command, "Frequenze della GPU applicate", cx);
                }
                if let Some(watts) = new_limit {
                    let command = Command::SetGpuPowerLimit { watts };
                    send(&apply, command, "Limite di potenza applicato", cx);
                }
            },
        )))
    }

    fn processor(&self, state: &State, cx: &App) -> Card {
        let busy = self.backend.read(cx).busy();
        let governor = &state.system.cpu_governor;
        Card::new(IconName::Gauge, "Comportamento del processore")
            .when_some(state.system.cpu_boost, |this, on| {
                let toggle = Toggle {
                    id: "boost",
                    icon: IconName::Zap,
                    name: "Turbo Boost CPU",
                    detail: "Supera la frequenza di base quando serve. Spegnerlo riduce molto il calore.",
                    on,
                };
                let backend = self.backend.clone();
                this.child(toggle.view(busy, cx, move |value, _, cx| {
                    let done = if value { "attivato" } else { "disattivato" };
                    let command = Command::SetCpuBoost { value };
                    send(&backend, command, format!("Turbo Boost CPU {done}"), cx);
                }))
            })
            .child(row(
                "Frequenza media",
                format!("{} GHz", number(state.cpu.freq_mhz / 1000., 2)),
                cx,
            ))
            .when(!governor.is_empty(), |this| {
                this.child(row("Gestione frequenze del kernel", governor.clone(), cx))
            })
    }

    fn profile(
        &self,
        state: &State,
        source: &'static str,
        title: &'static str,
        profile: &ManualProfile,
        cx: &App,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let active = state.manual.enabled && state.manual.source == source;
        let names: Vec<_> = (state.fans.iter())
            .filter(|f| profile.fans.iter().any(|c| c.fan == f.fan))
            .map(|f| f.label.clone())
            .collect();
        let fans = if names.is_empty() {
            "Automatiche".to_string()
        } else {
            format!("Curva per {}", names.join(", "))
        };
        let current = ManualProfile {
            fans: (state.fans.iter())
                .filter(|f| f.controllable && f.custom)
                .map(|f| FanCurve {
                    fan: f.fan,
                    points: f.points.clone(),
                })
                .collect(),
            ppt: state.ppt.custom,
            nv: state.gpu.nv_custom,
        };
        let same = current == *profile;
        let backend = self.backend.clone();
        v_flex()
            .flex_1()
            .min_w(px(260.))
            .p_4()
            .gap_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(if active { theme.input } else { theme.border })
            .bg(theme.secondary)
            .child(
                h_flex()
                    .h(px(20.))
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .when(active, |this| {
                        this.child(Tag::secondary().small().child("In uso"))
                    }),
            )
            .when(state.limits.ppt_supported, |this| {
                this.child(row("Processore", text::ppt(profile.ppt), cx))
            })
            .when(state.gpu.nv_limits_supported, |this| {
                this.child(row("Scheda grafica", text::nv(profile.nv), cx))
            })
            .when(!state.fans.is_empty(), |this| {
                this.child(row("Ventole", fans, cx))
            })
            .child(if active {
                muted("Le modifiche fatte ora finiscono in questo profilo.", cx)
                    .h(px(32.))
                    .line_height(px(32.))
            } else {
                div().child(
                    Button::new(source)
                        .w_full()
                        .label(if same {
                            "Uguale alle impostazioni attuali"
                        } else {
                            "Copia qui le impostazioni attuali"
                        })
                        .disabled(same || self.backend.read(cx).busy())
                        .on_click(move |_, _, cx| {
                            let command = Command::SaveManualProfile {
                                source: source.into(),
                                profile: current.clone(),
                            };
                            send(&backend, command, format!("Profilo «{title}» salvato"), cx);
                        }),
                )
            })
    }

    fn profiles(&self, state: &State, cx: &App) -> Card {
        Card::new(IconName::SlidersVertical, "Profili della modalità Manuale")
            .child(muted(
                "Con la modalità Manuale il demone usa questi valori e cambia profilo da solo quando colleghi o stacchi l'alimentatore.",
                cx,
            ))
            .child(
                h_flex()
                    .items_stretch()
                    .flex_wrap()
                    .gap_4()
                    .child(self.profile(state, "ac", "Con alimentatore", &state.manual.ac, cx))
                    .when(state.battery.is_some(), |this| {
                        let profile = &state.manual.battery;
                        this.child(self.profile(state, "battery", "A batteria", profile, cx))
                    }),
            )
    }
}

impl Render for Performance {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(state) = self.backend.read(cx).state() else {
            return div();
        };
        let state = &*state;
        let wide = window.viewport_size().width >= WIDE;
        let modal = !state.profile.choices.is_empty();
        let (mut left, mut right) = (Vec::new(), Vec::new());
        left.extend(self.cpu_limits(state, cx));
        left.push(self.processor(state, cx));
        right.extend(self.gpu_limits(state, cx));
        right.extend(self.clocks(state, cx));
        let column = |cards: Vec<Card>| v_flex().flex_1().min_w_0().gap_4().children(cards);
        v_flex()
            .gap_4()
            .child(heading(
                "Prestazioni",
                "Quanto possono spingere processore e scheda grafica.",
                cx,
            ))
            .when(modal, |this| {
                this.child(modes(&self.backend, state, wide, cx))
            })
            .child(
                h_flex()
                    .items_start()
                    .gap_4()
                    .child(column(left))
                    .when(!right.is_empty(), |this| this.child(column(right))),
            )
            .when(modal, |this| this.child(self.profiles(state, cx)))
    }
}
