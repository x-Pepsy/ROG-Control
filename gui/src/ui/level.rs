use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Icon, Sizable, h_flex,
    slider::{Slider, SliderEvent, SliderState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// Cursore collegato a un valore intero del demone.
pub struct Level {
    pub slider: Entity<SliderState>,
    dragging: bool,
}

impl Level {
    pub fn new(cx: &mut App) -> Self {
        Self {
            slider: cx.new(|_| SliderState::new().min(0.).max(1.).step(1.)),
            dragging: false,
        }
    }

    pub fn value(&self, cx: &App) -> i32 {
        self.slider.read(cx).value().start().round() as i32
    }

    /// Porta il cursore sul valore indicato, se non lo si sta muovendo.
    pub fn set(&self, value: i32, min: i32, max: i32, window: &mut Window, cx: &mut App) {
        let slider = self.slider.read(cx);
        let wanted = [value, min, max.max(min + 1)].map(|v| v as f32);
        let current = [
            slider.value().start(),
            slider.min_value(),
            slider.max_value(),
        ];
        if self.dragging || current == wanted {
            return;
        }
        self.slider.update(cx, |slider, cx| {
            slider.set_min(wanted[1], window, cx);
            slider.set_max(wanted[2], window, cx);
            slider.set_value(wanted[0], window, cx);
        });
    }

    /// Segue il movimento; restituisce il valore quando si rilascia.
    pub fn track(&mut self, event: &SliderEvent) -> Option<i32> {
        match event {
            SliderEvent::Change(_) => {
                self.dragging = true;
                None
            }
            SliderEvent::Release(value) => {
                self.dragging = false;
                Some(value.start().round() as i32)
            }
        }
    }

    /// Cursore con nome a sinistra e valore a destra.
    pub fn view(
        &self,
        icon: Option<IconName>,
        name: &'static str,
        value: impl Into<SharedString>,
        disabled: bool,
        cx: &App,
    ) -> Div {
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .when_some(icon, |this, icon| {
                        let color = cx.theme().muted_foreground;
                        this.child(Icon::new(icon).small().text_color(color))
                    })
                    .child(div().flex_1().child(name))
                    .child(value.into()),
            )
            .child(
                Slider::new(&self.slider)
                    .accessibility_label(name)
                    .disabled(disabled),
            )
    }
}
