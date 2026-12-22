//! Cornice dell'applicazione: barra del titolo, navigazione e barra di stato.

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Icon, TitleBar, WindowExt,
    alert::Alert,
    button::{Button, ButtonVariants},
    h_flex,
    notification::Notification,
    scroll::ScrollableElement,
    sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem},
    status_bar::StatusBar,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rog_control::protocol::State;

use crate::backend::{Backend, Notice};
use crate::desktop::{Action, Desktop, Session};
use crate::pages::{Battery, Fans, Gpu, Home, Lighting, Page, Performance, System};
use crate::theme::LOGO_FONT;
use crate::ui::{dot, muted};

pub struct Shell {
    backend: Entity<Backend>,
    session: Entity<Session>,
    page: Page,
    views: Vec<(Page, AnyView)>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(
        backend: Entity<Backend>,
        desktop: Desktop,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let session = cx.new(|cx| Session::new(desktop, &backend, cx));
        let subscriptions = vec![
            cx.observe(&backend, |_, _, cx| cx.notify()),
            cx.subscribe_in(&backend, window, |_, _, notice, window, cx| {
                show(notice, window, cx)
            }),
            cx.subscribe_in(&session, window, |_, _, notice, window, cx| {
                show(notice, window, cx)
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                let active = window.is_window_active();
                this.backend
                    .update(cx, |backend, _| backend.set_window_active(active));
            }),
        ];
        let views = vec![
            (
                Page::Home,
                cx.new(|cx| Home::new(backend.clone(), window, cx)).into(),
            ),
            (
                Page::Performance,
                cx.new(|cx| Performance::new(backend.clone(), window, cx))
                    .into(),
            ),
            (
                Page::Fans,
                cx.new(|cx| Fans::new(backend.clone(), cx)).into(),
            ),
            (
                Page::Gpu,
                cx.new(|cx| Gpu::new(backend.clone(), session.clone(), window, cx))
                    .into(),
            ),
            (
                Page::Battery,
                cx.new(|cx| Battery::new(backend.clone(), window, cx))
                    .into(),
            ),
            (
                Page::Aura,
                cx.new(|cx| Lighting::new(backend.clone(), window, cx))
                    .into(),
            ),
            (
                Page::System,
                cx.new(|cx| System::new(backend.clone(), session.clone(), cx))
                    .into(),
            ),
        ];
        Self {
            views,
            backend,
            session,
            page: Page::Home,
            _subscriptions: subscriptions,
        }
    }

    fn retry(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.backend.update(cx, |backend, _| backend.refresh());
    }

    fn title_bar(&self, cx: &App) -> impl IntoElement {
        TitleBar::new().bg(cx.theme().title_bar).child(
            h_flex()
                .px_1()
                .gap_2()
                .child(
                    div()
                        .font_family(LOGO_FONT)
                        .text_size(px(15.))
                        .text_color(cx.theme().foreground)
                        .child("ROG"),
                )
                .child(muted("Control", cx).text_sm()),
        )
    }

    fn sidebar(&self, state: Option<&State>, cx: &mut Context<Self>) -> impl IntoElement {
        let groups = Page::GROUPS.into_iter().filter_map(|(name, pages)| {
            let items: Vec<_> = (pages.iter().copied())
                .filter(|page| state.is_none_or(|s| page.available(s)))
                .map(|page| {
                    SidebarMenuItem::new(page.title())
                        .icon(page.icon())
                        .active(page == self.page)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.page = page;
                            cx.notify();
                        }))
                })
                .collect();
            (!items.is_empty()).then(|| {
                SidebarGroup::new(name).child(SidebarMenu::new().gap_1().pb_3().children(items))
            })
        });
        Sidebar::new("navigazione")
            .w(px(208.))
            .children(groups.collect::<Vec<_>>())
    }

    fn status_bar(&self, state: Option<&State>, cx: &App) -> impl IntoElement {
        let backend = self.backend.read(cx);
        let (color, text) = match (state, backend.error()) {
            (_, Some(_)) => (cx.theme().danger, "Demone non raggiungibile".to_string()),
            (Some(_), None) if backend.busy() => {
                (cx.theme().warning, "Applico la modifica…".to_string())
            }
            (Some(s), None) => (
                cx.theme().success,
                format!("Connesso al demone {}", s.system.daemon_version),
            ),
            (None, None) => (cx.theme().warning, "Connessione al demone…".to_string()),
        };
        StatusBar::new()
            .left(h_flex().gap_2().child(dot(color)).child(text))
            .when_some(state, |this, s| {
                let system = &s.system;
                this.right(if system.kernel.is_empty() {
                    system.os.clone()
                } else {
                    format!("{} · kernel {}", system.os, system.kernel)
                })
            })
    }

    /// Schermata mostrata finché non arriva il primo stato.
    fn disconnected(&self, error: Option<SharedString>, cx: &mut Context<Self>) -> Div {
        let content = v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .p_6();
        let Some(error) = error else {
            return content.child(muted("Lettura dell'hardware…", cx));
        };
        content
            .child(
                Icon::new(IconName::ServerOff)
                    .size(px(40.))
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Il demone non risponde"),
            )
            .child(
                div()
                    .max_w(px(460.))
                    .text_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(error),
            )
            .child(
                h_flex()
                    .mt_2()
                    .gap_2()
                    .child(
                        Button::new("avvia-demone")
                            .label("Riavvia il demone")
                            .tooltip("Chiede la password di amministratore")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.session.read(cx).send(Action::RestartDaemon);
                            })),
                    )
                    .child(
                        Button::new("riprova")
                            .primary()
                            .icon(IconName::RefreshCw)
                            .label("Riprova")
                            .on_click(cx.listener(Self::retry)),
                    ),
            )
    }

    /// Pagina scelta, o la Home se la macchina non la offre più.
    fn content(&self, state: &State) -> Option<AnyView> {
        let page = Some(self.page).filter(|page| page.available(state));
        let find = |page| self.views.iter().find(|v| v.0 == page).map(|v| v.1.clone());
        page.and_then(find).or_else(|| find(Page::Home))
    }
}

fn show(notice: &Notice, window: &mut Window, cx: &mut App) {
    let notification = match &notice.0 {
        Ok(text) => Notification::success(text.clone()),
        Err(text) => Notification::error(text.clone())
            .title("Modifica non applicata")
            .autohide(false),
    };
    window.push_notification(notification, cx);
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.backend.read(cx).state();
        let error = self.backend.read(cx).error();
        let state = state.as_deref();
        let body = match state {
            None => self.disconnected(error, cx).into_any_element(),
            Some(state) => v_flex()
                .id("contenuto")
                .size_full()
                .child(
                    v_flex()
                        .w_full()
                        .max_w(px(1500.))
                        .mx_auto()
                        .p_6()
                        .gap_4()
                        .when_some(error, |this, error| {
                            this.child(
                                Alert::error("non-aggiornato", error)
                                    .title("Dati non aggiornati: il demone non risponde"),
                            )
                        })
                        .when(state.gpu.pending_reboot, |this| {
                            this.child(
                                Alert::warning(
                                    "riavvio",
                                    "La nuova modalità della GPU sarà attiva dopo il riavvio.",
                                )
                                .title("Riavvio necessario"),
                            )
                        })
                        .children(self.content(state)),
                )
                .overflow_y_scrollbar()
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .bg(cx.theme().title_bar)
            .text_color(cx.theme().foreground)
            .child(self.title_bar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(self.sidebar(state, cx))
                    .child(
                        div()
                            // Ogni pagina ricorda il proprio scorrimento.
                            .id(self.page.title())
                            .flex_1()
                            .min_w_0()
                            .mr_2()
                            .rounded(cx.theme().radius_lg)
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().background)
                            .overflow_hidden()
                            .child(body),
                    ),
            )
            .child(self.status_bar(state, cx))
    }
}
