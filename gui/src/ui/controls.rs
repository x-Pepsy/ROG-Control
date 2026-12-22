use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Sizable, h_flex, switch::Switch, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::text::Choice;
use crate::ui::muted;

/// Titolo di una pagina con una riga di spiegazione.
pub fn heading(title: impl Into<SharedString>, detail: impl Into<SharedString>, cx: &App) -> Div {
    v_flex()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .truncate()
                .text_xl()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(detail.into()),
        )
}

/// Scelte affiancate, una sola attiva. In una finestra stretta l'icona va sopra.
pub fn strip(
    choices: impl IntoIterator<Item = &'static Choice>,
    active: &str,
    enabled: bool,
    wide: bool,
    cx: &App,
    pick: impl Fn(&'static Choice, &mut Window, &mut App) + 'static,
) -> Div {
    let theme = cx.theme();
    let pick = Rc::new(pick);
    h_flex()
        .p_1()
        .gap_1()
        .items_stretch()
        .rounded(theme.radius_lg)
        .border_1()
        .border_color(theme.border)
        .bg(theme.group_box)
        .children(choices.into_iter().map(|choice| {
            let active = active == choice.id;
            let ink = if active {
                theme.foreground
            } else {
                theme.muted_foreground
            };
            let (hover, pick) = (theme.secondary, pick.clone());
            h_flex()
                .when(!wide, |this| this.flex_col().items_start())
                .id(choice.id)
                .test_support()
                .role(Role::RadioButton)
                .aria_label(choice.title)
                .flex_1()
                .min_w_0()
                .px_3()
                .py(px(10.))
                .gap_3()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.transparent)
                .when(active, |this| {
                    this.bg(theme.muted).border_color(theme.input)
                })
                .child(Icon::new(choice.icon).text_color(ink))
                .child(
                    v_flex()
                        .min_w_0()
                        .max_w_full()
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .text_color(ink)
                                .font_weight(FontWeight::MEDIUM)
                                .child(choice.title),
                        )
                        .child(muted(choice.detail, cx).truncate()),
                )
                .when(!active && enabled, |this| {
                    this.hover(|style| style.bg(hover))
                        .on_click(move |_, window, cx| pick(choice, window, cx))
                })
        }))
}

/// Interruttore con nome e, se serve, una spiegazione.
pub struct Toggle {
    pub id: &'static str,
    pub icon: IconName,
    pub name: &'static str,
    pub detail: &'static str,
    pub on: bool,
}

impl Toggle {
    pub fn view(
        self,
        disabled: bool,
        cx: &App,
        change: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Div {
        h_flex()
            .gap_2()
            .text_sm()
            .child(
                Icon::new(self.icon)
                    .small()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(self.name)
                    .when(!self.detail.is_empty(), |this| {
                        this.child(muted(self.detail, cx))
                    }),
            )
            .child(
                Switch::new(self.id)
                    .accessibility_label(self.name)
                    .checked(self.on)
                    .color(cx.theme().primary)
                    .disabled(disabled)
                    .on_change(move |on, window, cx| change(*on, window, cx)),
            )
    }
}
