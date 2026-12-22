//! Cornice dell'applicazione: barra del titolo, navigazione e barra di stato.

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Icon, TitleBar, WindowExt,
    alert::Alert,
    button::{Button, ButtonVariants},
    h_flex,
    notification::Notification,
    scroll::ScrollableElement,
    sidebar::{Sidebar, SidebarGroup, SidebarHeader, SidebarMenu, SidebarMenuItem},
    status_bar::StatusBar,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rog_control::protocol::State;

use crate::backend::{Backend, Notice};
use crate::pages::{Home, Page};
use crate::theme::LOGO_FONT;
use crate::ui::muted;

pub struct Shell {
    backend: Entity<Backend>,
    page: Page,
    home: Entity<Home>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(backend: Entity<Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&backend, |_, _, cx| cx.notify()),
            cx.subscribe_in(&backend, window, |_, _, notice: &Notice, window, cx| {
                let notification = match &notice.0 {
                    Ok(text) => Notification::success(text.clone()),
                    Err(text) => Notification::error(text.clone())
                        .title("Modifica non applicata")
                        .autohide(false),
                };
                window.push_notification(notification, cx);
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                let active = window.is_window_active();
                this.backend
                    .update(cx, |backend, _| backend.set_window_active(active));
            }),
        ];
        Self {
            home: cx.new(|cx| Home::new(backend.clone(), window, cx)),
            backend,
            page: Page::Home,
            _subscriptions: subscriptions,
        }
    }

    fn retry(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.backend.update(cx, |backend, _| backend.refresh());
    }

    fn title_bar(&self, cx: &App) -> impl IntoElement {
        TitleBar::new().child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("ROG Control"),
        )
    }

    fn sidebar(&self, state: Option<&State>, cx: &mut Context<Self>) -> impl IntoElement {
        let brand = v_flex()
            .px_2()
            .pt_2()
            .pb_1()
            .child(
                div()
                    .font_family(LOGO_FONT)
                    .text_size(px(30.))
                    .line_height(relative(1.))
                    .text_color(cx.theme().link)
                    .child("ROG"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Control"),
            );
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
            .w(px(216.))
            .header(SidebarHeader::new().child(brand))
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
            .left(
                h_flex()
                    .gap_2()
                    .child(div().size(px(8.)).rounded_full().bg(color))
                    .child(text),
            )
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
                div()
                    .mt_2()
                    .px_3()
                    .py_2()
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().muted)
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_sm()
                    .child("sudo systemctl restart rog-control-daemon"),
            )
            .child(
                Button::new("riprova")
                    .primary()
                    .mt_2()
                    .icon(IconName::RefreshCw)
                    .label("Riprova")
                    .on_click(cx.listener(Self::retry)),
            )
    }

    fn content(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.page {
            Page::Home => self.home.clone().into_any_element(),
            page => v_flex()
                .size_full()
                .min_h(px(420.))
                .items_center()
                .justify_center()
                .gap_3()
                .child(
                    Icon::new(page.icon())
                        .size(px(36.))
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(page.title()),
                )
                .child(muted("Questa pagina è in costruzione.", cx))
                .into_any_element(),
        }
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.backend.read(cx).state();
        let error = self.backend.read(cx).error();
        let state = state.as_deref();
        let body = match state {
            None => self.disconnected(error, cx).into_any_element(),
            Some(state) => v_flex()
                .id("pagina")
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
                        .child(self.content(cx)),
                )
                .overflow_y_scrollbar()
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.title_bar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(self.sidebar(state, cx))
                    .child(div().flex_1().min_w_0().h_full().child(body)),
            )
            .child(self.status_bar(state, cx))
    }
}
