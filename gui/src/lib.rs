//! Interfaccia grafica di ROG Control.

mod assets;
mod backend;
pub mod gpu_env;
mod history;
mod pages;
mod shell;
mod text;
mod theme;
mod ui;

pub use assets::Assets;
pub use backend::{Socket, Transport};

use gpui_kit::component::TitleBar;
use gpui_kit::*;

/// Va chiamata una volta, prima di aprire la finestra.
pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
    theme::init(cx);
}

/// Apre la finestra principale.
pub fn open(transport: impl Transport, size: Size<Pixels>, cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
        window_min_size: Some(gpui_kit::size(px(1040.), px(640.))),
        app_id: Some("rog-control".into()),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        window.set_window_title("ROG Control");
        let backend = cx.new(|cx| backend::Backend::new(transport, cx));
        cx.new(|cx| shell::Shell::new(backend, window, cx))
    })
    .detach_and_log_err(cx);
}
