mod battery;
mod fans;
mod gpu;
mod home;
mod lighting;
mod performance;
mod system;

pub use battery::Battery;
pub use fans::Fans;
pub use gpu::Gpu;
pub use home::Home;
pub use lighting::Lighting;
pub use performance::Performance;
pub use system::System;

use gpui_kit::assets::IconName;
use gpui_kit::*;
use rog_control::protocol::{Command, State};

use crate::backend::{Backend, send};
use crate::text::MODES;
use crate::ui::strip;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Page {
    Home,
    Performance,
    Fans,
    Gpu,
    Aura,
    Battery,
    System,
}

impl Page {
    /// Voci della barra laterale, divise per gruppo.
    pub const GROUPS: [(&str, &[Page]); 3] = [
        ("Panoramica", &[Page::Home]),
        (
            "Controllo",
            &[Page::Performance, Page::Fans, Page::Gpu, Page::Battery],
        ),
        ("Personalizza", &[Page::Aura, Page::System]),
    ];

    pub fn title(self) -> &'static str {
        match self {
            Page::Home => "Home",
            Page::Performance => "Prestazioni",
            Page::Fans => "Ventole",
            Page::Gpu => "GPU e schermo",
            Page::Aura => "Illuminazione",
            Page::Battery => "Batteria",
            Page::System => "Sistema",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Page::Home => IconName::LayoutDashboard,
            Page::Performance => IconName::Gauge,
            Page::Fans => IconName::Fan,
            Page::Gpu => IconName::Monitor,
            Page::Aura => IconName::Palette,
            Page::Battery => IconName::BatteryCharging,
            Page::System => IconName::Settings2,
        }
    }

    /// La macchina ha qualcosa da mostrare in questa pagina.
    pub fn available(self, state: &State) -> bool {
        match self {
            Page::Home | Page::System => true,
            Page::Performance => {
                !state.profile.choices.is_empty()
                    || state.limits.ppt_supported
                    || state.gpu.nv_limits_supported
                    || state.gpu.offsets_supported
                    || state.gpu.power_limit.is_some()
                    || state.system.cpu_boost.is_some()
            }
            Page::Fans => !state.fans.is_empty(),
            Page::Gpu => {
                state.gpu.dgpu_available
                    || state.gpu.mux_available
                    || !matches!(state.gpu.nvidia_power.as_str(), "" | "absent")
                    || state.backlight.is_some()
            }
            Page::Aura => state.aura_device.is_some() || state.keyboard.is_some(),
            Page::Battery => state.battery.is_some(),
        }
    }
}

/// Scelta della modalità operativa.
fn modes(backend: &Entity<Backend>, state: &State, wide: bool, cx: &App) -> Div {
    let enabled = !backend.read(cx).busy();
    let backend = backend.clone();
    strip(
        &MODES,
        &state.operating_mode,
        enabled,
        wide,
        cx,
        move |mode, _, cx| {
            let command = Command::SetOperatingMode {
                mode: mode.id.into(),
            };
            send(
                &backend,
                command,
                format!("Modalità {} attiva", mode.title),
                cx,
            );
        },
    )
}
