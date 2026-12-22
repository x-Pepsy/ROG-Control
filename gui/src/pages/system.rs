use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Disableable, Sizable, WindowExt, button::Button, h_flex,
    notification::Notification, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rog_control::protocol::*;

use crate::backend::{Backend, send};
use crate::desktop::{Action, Session};
use crate::pages::home::model_name;
use crate::text::{self, number};
use crate::theme::heat;
use crate::ui::{Card, Toggle, bar, dot, heading, muted, row};

pub struct System {
    backend: Entity<Backend>,
    session: Entity<Session>,
    _subscriptions: [Subscription; 2],
}

impl System {
    pub fn new(backend: Entity<Backend>, session: Entity<Session>, cx: &mut Context<Self>) -> Self {
        Self {
            _subscriptions: [
                cx.observe(&backend, |_, _, cx| cx.notify()),
                cx.observe(&session, |_, _, cx| cx.notify()),
            ],
            backend,
            session,
        }
    }

    fn computer(&self, state: &State, cx: &App) -> Card {
        let copied = report(state);
        Card::new(IconName::Laptop, "Questo computer")
            .action(
                Button::new("copia")
                    .small()
                    .icon(IconName::Copy)
                    .label("Copia")
                    .tooltip("Copia questi dati per una segnalazione, senza il nome del computer")
                    .on_click(move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                        window.push_notification(Notification::success("Dati copiati"), cx);
                    }),
            )
            .children(
                (facts(state).into_iter())
                    .chain([
                        ("Nome del computer", state.system.hostname.clone()),
                        ("Acceso da", text::uptime(state.system.uptime_secs)),
                        ("Carico medio", number(state.system.load1, 2)),
                    ])
                    .filter(|(_, value)| !value.is_empty())
                    .map(|(name, value)| row(name, value, cx)),
            )
    }

    fn settings(&self, state: &State, cx: &App) -> Option<Card> {
        let busy = self.backend.read(cx).busy();
        let info = self.session.read(cx).info();
        let mut items = Vec::new();
        if let Some(on) = state.gpu.boot_sound {
            let toggle = Toggle {
                id: "boot-sound",
                icon: IconName::Volume2,
                name: "Suono di avvio",
                detail: "Il suono ASUS all'accensione.",
                on,
            };
            let backend = self.backend.clone();
            items.push(toggle.view(busy, cx, move |value, _, cx| {
                let done = if value { "attivato" } else { "disattivato" };
                let command = Command::SetBootSound { value };
                send(&backend, command, format!("Suono di avvio {done}"), cx);
            }));
        }
        let session = |action: fn(bool) -> Action| {
            let session = self.session.clone();
            move |on: bool, _: &mut Window, cx: &mut App| session.read(cx).send(action(on))
        };
        if let Some(on) = info.touchpad {
            let toggle = Toggle {
                id: "touchpad",
                icon: IconName::Mouse,
                name: "Touchpad",
                detail: "Spegnilo se usi un mouse. Torna attivo alla prossima sessione.",
                on,
            };
            items.push(toggle.view(false, cx, session(Action::Touchpad)));
        }
        if let Some(on) = info.super_key {
            let toggle = Toggle {
                id: "tasto-windows",
                icon: IconName::Keyboard,
                name: "Tasto Windows",
                detail: "Spegnilo per non uscire dai giochi per sbaglio.",
                on,
            };
            items.push(toggle.view(false, cx, session(Action::SuperKey)));
        }
        (!items.is_empty())
            .then(|| Card::new(IconName::SlidersHorizontal, "Impostazioni").children(items))
    }

    fn sensors(&self, state: &State, cx: &App) -> Card {
        let normal = cx.theme().progress_bar;
        Card::new(IconName::Thermometer, "Temperature")
            .when(state.temps.is_empty(), |this| {
                this.child(muted("Nessun sensore disponibile.", cx))
            })
            .children(state.temps.iter().map(|t| {
                let value = format!("{} °C", number(t.celsius, 1));
                v_flex()
                    .gap(px(6.))
                    .child(row(t.label.clone(), value, cx))
                    .child(bar(t.celsius / 100., heat(t.celsius, normal, cx), cx))
            }))
    }

    fn daemon(&self, state: &State, cx: &App) -> Card {
        let online = self.backend.read(cx).error().is_none();
        let (color, status) = if online {
            (cx.theme().success, "In funzione")
        } else {
            (cx.theme().danger, "Non risponde")
        };
        let limits = match state.limits.source.as_str() {
            "builtin" => "Verificati per questo modello",
            "config" => "Scelti in /etc/rog-control/device.json",
            _ => "Generici, dichiarati dal firmware",
        };
        let session = self.session.clone();
        Card::new(IconName::Server, "Demone")
            .action(
                Button::new("riavvia-demone")
                    .small()
                    .icon(IconName::RefreshCw)
                    .label("Riavvia")
                    .tooltip("Chiede la password di amministratore")
                    .disabled(self.backend.read(cx).busy())
                    .on_click(move |_, _, cx| session.read(cx).send(Action::RestartDaemon)),
            )
            .child(row(
                "Stato",
                h_flex().gap_2().child(dot(color)).child(status),
                cx,
            ))
            .child(row("Versione", state.system.daemon_version.clone(), cx))
            .child(row("Indirizzo", state.system.socket.clone(), cx))
            .child(row("Limiti di potenza", limits, cx))
    }
}

fn facts(state: &State) -> Vec<(&'static str, String)> {
    let system = &state.system;
    let gpu = state.nvidia.as_ref().map(|n| n.name.clone());
    vec![
        ("Modello", model_name(system)),
        ("Scheda madre", system.board.clone()),
        ("Scheda grafica", gpu.unwrap_or_default()),
        ("Sistema", system.os.clone()),
        ("Kernel", system.kernel.clone()),
    ]
}

/// Dati utili in una segnalazione, senza riferimenti alla persona.
fn report(state: &State) -> String {
    let mut lines = vec![format!("ROG Control {}", state.system.daemon_version)];
    lines.extend(
        (facts(state).into_iter())
            .filter(|(_, value)| !value.is_empty())
            .map(|(name, value)| format!("{name}: {value}")),
    );
    lines.push(format!("Limiti: {}", state.limits.source));
    lines.join("\n")
}

impl Render for System {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(state) = self.backend.read(cx).state() else {
            return div();
        };
        let state = &*state;
        let column = |cards: Vec<Card>| v_flex().flex_1().min_w_0().gap_4().children(cards);
        let mut right: Vec<_> = self.settings(state, cx).into_iter().collect();
        right.push(self.sensors(state, cx));
        v_flex()
            .gap_4()
            .child(heading(
                "Sistema",
                "Dati del computer, sensori e servizio in background.",
                cx,
            ))
            .child(
                h_flex()
                    .items_start()
                    .gap_4()
                    .child(column(vec![
                        self.computer(state, cx),
                        self.daemon(state, cx),
                    ]))
                    .child(column(right)),
            )
    }
}
