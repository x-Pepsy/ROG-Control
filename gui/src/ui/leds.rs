use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use rog_control::protocol::{AuraDevice, AuraState};

use crate::aura::{self, Led, Rgb};

pub fn paint(c: Rgb) -> Hsla {
    rgb(u32::from_be_bytes([0, c[0], c[1], c[2]])).into()
}

/// Anteprima di un effetto, disegnata sui tasti o su strisce di LED.
pub fn leds(device: &AuraDevice, effect: &AuraState, secs: f32, cx: &App) -> impl IntoElement {
    let keyboard = device.kind == "keyboard";
    let uses = aura::uses(device, effect.mode);
    let effect = effect.clone();
    let (base, edge) = (cx.theme().title_bar, cx.theme().border);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let cells = if keyboard {
                aura::keyboard()
            } else {
                aura::strips()
            };
            let gap = px(if keyboard { 5. } else { 8. });
            for (i, [x, y, w, h]) in cells.into_iter().enumerate() {
                let led = Led {
                    x: x + w / 2.,
                    y: y + h / 2.,
                    index: i as u32,
                };
                let color = paint(aura::colour(&effect, uses, led, secs));
                let cell = Bounds::new(
                    bounds.origin + point(bounds.size.width * x, bounds.size.height * y),
                    size(bounds.size.width * w - gap, bounds.size.height * h - gap),
                );
                let radius = px(if keyboard { 4. } else { 3. });
                window.paint_quad(fill(cell, base).corner_radii(radius));
                window.paint_quad(quad(
                    cell,
                    radius,
                    color.opacity(0.85),
                    px(1.),
                    edge,
                    BorderStyle::default(),
                ));
            }
        },
    )
    .size_full()
}
