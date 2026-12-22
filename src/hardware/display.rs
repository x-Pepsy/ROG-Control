//! Retroilluminazione del pannello e della tastiera.

use std::path::PathBuf;

use crate::error::{HwError, HwResult};
use crate::protocol::{BacklightState, KeyboardState};
use crate::sysfs::Sys;

use super::file_name;

const KBD_LED: &str = "/sys/class/leds/asus::kbd_backlight";
const BACKLIGHT: &str = "/sys/class/backlight";

/// Sotto questa soglia il pannello può risultare illeggibile.
const MIN_PERCENT: u8 = 1;

/// Pannello attivo. In modalità ibrida possono convivere i dispositivi di
/// entrambe le GPU: vale quello il cui connettore è acceso.
fn active_panel(sys: &Sys) -> Option<PathBuf> {
    let all: Vec<PathBuf> = sys
        .list(BACKLIGHT)
        .into_iter()
        .filter(|p| {
            sys.read_num::<u32>(p.join("max_brightness"))
                .is_some_and(|m| m > 0)
        })
        .collect();
    let connector = |p: &PathBuf| sys.read(p.join("device/enabled"));
    if let Some(p) = all
        .iter()
        .find(|p| connector(p).as_deref() == Some("enabled"))
    {
        return Some(p.clone());
    }
    // Senza un connettore acceso si scartano quelli spenti. Il dispositivo
    // NVIDIA conta solo se è l'unico rimasto (MUX sulla dGPU).
    let usable: Vec<&PathBuf> = all
        .iter()
        .filter(|p| connector(p).as_deref() != Some("disabled"))
        .collect();
    usable
        .iter()
        .find(|p| !file_name(p).contains("nvidia"))
        .or_else(|| usable.first())
        .map(|p| p.to_path_buf())
}

pub fn backlight(sys: &Sys) -> Option<BacklightState> {
    let panel = active_panel(sys)?;
    let value: u32 = sys.read_num(panel.join("brightness"))?;
    let max: u32 = sys.read_num(panel.join("max_brightness"))?;
    Some(BacklightState {
        percent: to_percent(value, max),
    })
}

fn to_percent(value: u32, max: u32) -> u8 {
    let percent = (u64::from(value.min(max)) * 100 + u64::from(max) / 2) / u64::from(max.max(1));
    percent as u8
}

fn from_percent(percent: u8, max: u32) -> u32 {
    let percent = u64::from(percent.clamp(MIN_PERCENT, 100));
    // Arrotondato per eccesso: 1% non deve mai diventare 0.
    (u64::from(max) * percent).div_ceil(100) as u32
}

pub fn set_backlight(sys: &Sys, percent: u8) -> HwResult<()> {
    let panel = active_panel(sys).ok_or_else(|| HwError::unsupported("luminosità schermo"))?;
    let max: u32 = sys
        .read_num(panel.join("max_brightness"))
        .ok_or_else(|| HwError::unsupported("luminosità schermo"))?;
    sys.set(
        panel.join("brightness"),
        &from_percent(percent, max).to_string(),
    )
}

pub fn keyboard(sys: &Sys) -> Option<KeyboardState> {
    Some(KeyboardState {
        brightness: sys.read_num(format!("{KBD_LED}/brightness"))?,
        max_brightness: sys
            .read_num(format!("{KBD_LED}/max_brightness"))
            .unwrap_or(3),
    })
}

pub fn set_keyboard(sys: &Sys, value: u8) -> HwResult<()> {
    let state = keyboard(sys).ok_or_else(|| HwError::unsupported("luminosità tastiera"))?;
    sys.set(
        format!("{KBD_LED}/brightness"),
        &value.min(state.max_brightness).to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sysfs::TempRoot;

    fn panel(r: &TempRoot, name: &str, max: &str, enabled: Option<&str>) {
        r.put(&format!("{BACKLIGHT}/{name}/brightness"), "0")
            .put(&format!("{BACKLIGHT}/{name}/max_brightness"), max);
        if let Some(e) = enabled {
            r.put(&format!("{BACKLIGHT}/{name}/device/enabled"), e);
        }
    }

    #[test]
    fn percent_is_independent_from_the_scale() {
        for max in [100, 255, 65_535] {
            for percent in [1, 50, 100] {
                assert_eq!(
                    to_percent(from_percent(percent, max), max),
                    percent,
                    "max {max}"
                );
            }
            assert!(from_percent(0, max) > 0, "mai schermo spento");
        }
    }

    #[test]
    fn writes_to_the_panel_in_use() {
        let r = TempRoot::new();
        let sys = Sys::new(r.path());
        assert!(set_backlight(&sys, 50).unwrap_err().is_unsupported());
        panel(&r, "nvidia_0", "100", None);
        set_backlight(&sys, 40).unwrap();
        assert_eq!(r.get(&format!("{BACKLIGHT}/nvidia_0/brightness")), "40");

        panel(&r, "amdgpu_bl1", "65535", None);
        set_backlight(&sys, 50).unwrap();
        assert_eq!(
            r.get(&format!("{BACKLIGHT}/amdgpu_bl1/brightness")),
            "32768"
        );

        // MUX sulla dGPU: il connettore della iGPU è spento.
        panel(&r, "amdgpu_bl1", "65535", Some("disabled"));
        set_backlight(&sys, 70).unwrap();
        assert_eq!(r.get(&format!("{BACKLIGHT}/nvidia_0/brightness")), "70");
    }
}
