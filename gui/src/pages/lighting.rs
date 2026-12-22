use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Disableable, Sizable,
    button::{Button, ButtonVariants},
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    h_flex,
    tab::{Tab, TabBar},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rog_control::protocol::*;

use crate::aura::{Rgb, hex, uses};
use crate::backend::{Backend, send};
use crate::text;
use crate::ui::{Card, heading, leds, muted, paint};

/// Pausa tra due fotogrammi dell'anteprima.
const FRAME: Duration = Duration::from_millis(66);

const SPEEDS: [&str; 3] = ["Lenta", "Media", "Veloce"];
const DIRECTIONS: [&str; 4] = ["Destra", "Sinistra", "Su", "Giù"];
/// Colori pronti: pieni, perché i LED rendono male quelli tenui.
const SWATCHES: [Rgb; 9] = [
    [255, 255, 255],
    [255, 0, 0],
    [255, 90, 0],
    [255, 200, 0],
    [0, 255, 0],
    [0, 255, 200],
    [0, 120, 255],
    [120, 0, 255],
    [255, 0, 140],
];

pub struct Lighting {
    backend: Entity<Backend>,
    draft: AuraState,
    /// Ultimo effetto comunicato dal demone.
    applied: Option<AuraState>,
    pickers: [Entity<ColorPickerState>; 2],
    started: Instant,
    /// Prossimo fotogramma; esiste solo mentre la pagina è visibile.
    frame: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Lighting {
    pub fn new(backend: Entity<Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = vec![cx.observe_in(&backend, window, |this, _, window, cx| {
            this.sync(window, cx);
            cx.notify();
        })];
        let pickers = [0, 1].map(|slot| {
            let picker = cx.new(|cx| ColorPickerState::new(window, cx));
            subscriptions.push(cx.subscribe(&picker, move |this, _, event, cx| {
                let ColorPickerEvent::Change(Some(color)) = event else {
                    return;
                };
                let c = Rgba::from(*color);
                let rgb = [c.r, c.g, c.b].map(|v| (v * 255.).round() as u8);
                *this.slot(slot) = rgb;
                cx.notify();
            }));
            picker
        });
        let mut this = Self {
            backend,
            draft: AuraState::default(),
            applied: None,
            pickers,
            started: cx.background_executor().now(),
            frame: None,
            _subscriptions: subscriptions,
        };
        this.show_colours(window, cx);
        this
    }

    fn slot(&mut self, slot: usize) -> &mut Rgb {
        if slot == 0 {
            &mut self.draft.colour1
        } else {
            &mut self.draft.colour2
        }
    }

    fn show_colours(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (picker, rgb) in self
            .pickers
            .iter()
            .zip([self.draft.colour1, self.draft.colour2])
        {
            picker.update(cx, |picker, cx| picker.set_value(paint(rgb), window, cx));
        }
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.backend.read(cx);
        let state = backend.state().filter(|_| !backend.busy());
        if let Some(aura) = state.and_then(|s| s.aura.clone())
            && self.applied.as_ref() != Some(&aura)
        {
            self.draft = aura.clone();
            self.applied = Some(aura);
            self.show_colours(window, cx);
        }
    }

    /// Prepara il fotogramma successivo. Se la pagina non viene più disegnata
    /// la catena si interrompe da sola.
    fn animate(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.draft.mode == 0 || !window.is_window_active() || self.frame.is_some() {
            return;
        }
        self.frame = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FRAME).await;
            let _ = this.update(cx, |this, cx| {
                this.frame = None;
                cx.notify();
            });
        }));
    }

    fn effects(&self, device: &AuraDevice, cx: &mut Context<Self>) -> Card {
        let theme = cx.theme();
        let (hover, columns) = (theme.muted, 4);
        let mut modes: Vec<u8> = device.modes.clone();
        modes.sort_by_key(|m| text::AURA_ORDER.iter().position(|o| o == m));
        let empty = (columns - modes.len() % columns) % columns;
        let cells: Vec<Option<u8>> = (modes.into_iter().map(Some))
            .chain(std::iter::repeat_n(None, empty))
            .collect();
        let off = AuraState {
            mode: 0,
            colour1: [0; 3],
            ..self.draft.clone()
        };
        let backend = self.backend.clone();
        let dark = self
            .applied
            .as_ref()
            .is_some_and(|a| a.mode == 0 && a.colour1 == [0; 3]);
        // La tastiera si spegne dalla sua luminosità.
        let switch = (device.kind != "keyboard").then(|| {
            Button::new("spegni-led")
                .small()
                .icon(IconName::PowerOff)
                .label("Spegni i LED")
                .disabled(dark || self.backend.read(cx).busy())
                .on_click(move |_, _, cx| {
                    let effect = off.clone();
                    send(&backend, Command::SetAura { effect }, "LED spenti", cx);
                })
        });
        let card = Card::new(IconName::Sparkles, "Effetto");
        let card = match switch {
            Some(button) => card.action(button),
            None => card,
        };
        card.child(v_flex().gap_2().children(cells.chunks(columns).map(|line| {
            h_flex().gap_2().children(line.iter().map(|mode| {
                let Some(mode) = *mode else {
                    return div().flex_1().into_any_element();
                };
                let active = mode == self.draft.mode;
                h_flex()
                    .id(("effetto", usize::from(mode)))
                    .test_support()
                    .role(Role::RadioButton)
                    .aria_label(text::aura_mode(mode))
                    .flex_1()
                    .min_w_0()
                    .h(px(36.))
                    .justify_center()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(if active { theme.input } else { theme.border })
                    .bg(if active { theme.muted } else { theme.group_box })
                    .text_sm()
                    .text_color(if active {
                        theme.foreground
                    } else {
                        theme.muted_foreground
                    })
                    .hover(|style| style.bg(hover))
                    .child(text::aura_mode(mode))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.draft.mode = mode;
                        cx.notify();
                    }))
                    .into_any_element()
            }))
        })))
    }

    fn colour(&self, slot: usize, name: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let current = [self.draft.colour1, self.draft.colour2][slot];
        let theme = cx.theme();
        let (ring, clear) = (theme.foreground, transparent_black());
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .text_sm()
                    .child(name)
                    .child(muted(hex(current), cx)),
            )
            .child(
                h_flex()
                    .gap_1()
                    .ml(px(-4.))
                    .children(SWATCHES.iter().map(|rgb| {
                        // L'anello è staccato dal colore, per vedersi anche sul bianco.
                        div()
                            .id((
                                "tinta",
                                slot * 1000 + rgb.map(usize::from).iter().sum::<usize>(),
                            ))
                            .size(px(28.))
                            .p(px(2.))
                            .rounded(px(7.))
                            .border_2()
                            .border_color(if *rgb == current { ring } else { clear })
                            .cursor_pointer()
                            .child(div().size_full().rounded(px(3.)).bg(paint(*rgb)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                *this.slot(slot) = *rgb;
                                this.show_colours(window, cx);
                                cx.notify();
                            }))
                    }))
                    .child(div().flex_1())
                    .child(
                        ColorPicker::new(&self.pickers[slot])
                            .small()
                            .accessibility_label(name),
                    ),
            )
    }

    fn settings(&self, device: &AuraDevice, cx: &mut Context<Self>) -> Card {
        let uses = uses(device, self.draft.mode);
        let busy = self.backend.read(cx).busy();
        let option = |name: &'static str, tabs: TabBar| {
            h_flex()
                .justify_between()
                .gap_3()
                .text_sm()
                .child(name)
                .child(tabs)
        };
        let plain = uses.colours == 0 && !uses.speed && !uses.direction;
        let changed = self.applied.as_ref() != Some(&self.draft);
        let (backend, effect) = (self.backend.clone(), self.draft.clone());
        Card::new(IconName::Palette, "Regolazioni")
            .when(uses.colours > 0, |this| {
                let name = if uses.colours == 2 {
                    "Primo colore"
                } else {
                    "Colore"
                };
                this.child(self.colour(0, name, cx))
            })
            .when(uses.colours > 1, |this| {
                this.child(self.colour(1, "Secondo colore", cx))
            })
            .when(uses.speed, |this| {
                this.child(option(
                    "Velocità",
                    TabBar::new("velocita")
                        .segmented()
                        .small()
                        .selected_index(usize::from(self.draft.speed))
                        .children(SPEEDS.map(|name| Tab::new().label(name)))
                        .on_click(cx.listener(|this, index: &usize, _, cx| {
                            this.draft.speed = *index as u8;
                            cx.notify();
                        })),
                ))
            })
            .when(uses.direction, |this| {
                this.child(option(
                    "Direzione",
                    TabBar::new("direzione")
                        .segmented()
                        .small()
                        .selected_index(usize::from(self.draft.direction))
                        .children(DIRECTIONS.map(|name| Tab::new().label(name)))
                        .on_click(cx.listener(|this, index: &usize, _, cx| {
                            this.draft.direction = *index as u8;
                            cx.notify();
                        })),
                ))
            })
            .when(plain, |this| {
                this.child(muted(
                    "Questo effetto non ha regolazioni: fa tutto il controller.",
                    cx,
                ))
            })
            .child(div().flex_1())
            .child(
                Button::new("applica-aura")
                    .primary()
                    .w_full()
                    .label("Applica effetto")
                    .disabled(busy || !changed)
                    .on_click(move |_, _, cx| {
                        let done = format!("Effetto {} applicato", text::aura_mode(effect.mode));
                        let command = Command::SetAura {
                            effect: effect.clone(),
                        };
                        send(&backend, command, done, cx);
                    }),
            )
    }

    fn preview(&self, device: &AuraDevice, cx: &App) -> Card {
        let secs = cx.background_executor().now() - self.started;
        let height = if device.kind == "keyboard" { 210. } else { 90. };
        Card::new(IconName::Lightbulb, "Anteprima")
            .action(muted("Indicativa: la resa dipende dai LED", cx))
            .child(
                div()
                    .h(px(height))
                    .w_full()
                    .max_w(px(820.))
                    .mx_auto()
                    .child(leds(device, &self.draft, secs.as_secs_f32(), cx)),
            )
    }

    fn brightness(&self, keyboard: &KeyboardState, cx: &App) -> Card {
        let backend = self.backend.clone();
        let names =
            (0..=keyboard.max_brightness).map(|level| match (level, keyboard.max_brightness) {
                (0, _) => "Spenta".to_string(),
                (1, 3) => "Bassa".into(),
                (2, 3) => "Media".into(),
                (3, 3) => "Alta".into(),
                (level, _) => level.to_string(),
            });
        let tabs = TabBar::new("luce-tastiera")
            .segmented()
            .small()
            .selected_index(usize::from(keyboard.brightness))
            .children(names.map(|name| Tab::new().label(name)))
            .on_click(move |index: &usize, _, cx| {
                let value = *index as u8;
                let done = format!(
                    "Luce tastiera: {}",
                    text::keyboard_level(i32::from(value)).to_lowercase()
                );
                send(&backend, Command::SetKbdBrightness { value }, done, cx);
            });
        Card::new(IconName::Keyboard, "Luce della tastiera")
            .action(tabs)
            .when(keyboard.brightness == 0, |this| {
                this.child(muted(
                    "La luce è spenta: gli effetti si vedranno quando la riaccendi.",
                    cx,
                ))
            })
    }
}

impl Render for Lighting {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(state) = self.backend.read(cx).state() else {
            return div();
        };
        let device = state.aura_device.as_ref();
        if device.is_some() {
            self.animate(window, cx);
        }
        let detail = match device.map(|d| d.kind.as_str()) {
            Some("motherboard") => "LED della scheda madre e connettori RGB.",
            Some(_) => "Luce ed effetti della tastiera.",
            None => "Luce della tastiera.",
        };
        v_flex()
            .gap_4()
            .child(heading("Illuminazione", detail, cx))
            .children(device.map(|device| self.preview(device, cx)))
            .children(state.keyboard.as_ref().map(|k| self.brightness(k, cx)))
            .children(device.map(|device| {
                h_flex()
                    .items_stretch()
                    .gap_4()
                    .child(self.effects(device, cx).flex_1())
                    .child(self.settings(device, cx).flex_1())
            }))
    }
}
