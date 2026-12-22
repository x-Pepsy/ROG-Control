//! Tema di ROG Control: nero e grigi, con il colore riservato agli stati e ai
//! grafici. I colori stanno in `theme.json`.

use std::borrow::Cow;
use std::rc::Rc;

use gpui_kit::component::{ActiveTheme, Theme, ThemeMode, ThemeSet};
use gpui_kit::*;

/// Carattere del marchio.
pub const LOGO_FONT: &str = "Archivo Black";

pub fn init(cx: &mut App) {
    let set: ThemeSet =
        serde_json::from_str(include_str!("theme.json")).expect("theme.json non valido");
    let config = set.themes.into_iter().next().expect("tema mancante");
    Theme::update(cx, |theme| theme.dark_theme = Rc::new(config));
    Theme::change(ThemeMode::Dark, None, cx);

    const FONTS: [&[u8]; 4] = [
        include_bytes!("../../assets/ArchivoBlack-Regular.ttf"),
        include_bytes!("../../assets/InterROG-Regular.ttf"),
        include_bytes!("../../assets/InterROG-Medium.ttf"),
        include_bytes!("../../assets/InterROG-SemiBold.ttf"),
    ];
    // Se non si caricano, si usano i caratteri di sistema.
    let _ = (cx.text_system()).add_fonts(FONTS.map(Cow::Borrowed).into());
}

/// Colore di una temperatura: quello indicato finché è normale.
pub fn heat(celsius: f32, normal: Hsla, cx: &App) -> Hsla {
    match celsius {
        t if t >= 90. => cx.theme().danger,
        t if t >= 78. => cx.theme().warning,
        _ => normal,
    }
}
