mod home;

pub use home::Home;

use gpui_kit::assets::IconName;
use rog_control::protocol::State;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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
            }
            Page::Fans => !state.fans.is_empty(),
            Page::Gpu => {
                state.gpu.dgpu_available
                    || state.gpu.mux_available
                    || state.gpu.offsets_supported
                    || state.gpu.power_limit.is_some()
                    || state.backlight.is_some()
            }
            Page::Aura => state.aura_device.is_some() || state.keyboard.is_some(),
            Page::Battery => state.battery.is_some(),
        }
    }
}
