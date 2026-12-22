//! Profilo energetico e alimentazione.

use std::path::PathBuf;

use crate::error::{HwError, HwResult};
use crate::protocol::{BatteryState, ProfileState};
use crate::sysfs::Sys;

const PROFILE: &str = "/sys/firmware/acpi/platform_profile";
const CHOICES: &str = "/sys/firmware/acpi/platform_profile_choices";
const SUPPLIES: &str = "/sys/class/power_supply";

/// Livelli usati dal demone, tradotti nei nomi offerti dal driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Quiet,
    Balanced,
    Performance,
}

impl Level {
    fn names(self) -> &'static [&'static str] {
        match self {
            Self::Quiet => &["quiet", "low-power", "cool"],
            Self::Balanced => &["balanced"],
            Self::Performance => &["performance", "balanced-performance"],
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Quiet, Self::Balanced, Self::Performance]
            .into_iter()
            .find(|l| l.names().contains(&name))
    }
}

pub fn profile(sys: &Sys) -> ProfileState {
    ProfileState {
        current: sys.read(PROFILE).unwrap_or_default(),
        choices: sys
            .read(CHOICES)
            .map(|s| s.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default(),
    }
}

pub fn current_profile(sys: &Sys) -> Option<String> {
    sys.read(PROFILE).filter(|p| !p.is_empty())
}

pub fn write_level(sys: &Sys, level: Level) -> HwResult<()> {
    let choices = profile(sys).choices;
    let name = level
        .names()
        .iter()
        .find(|n| choices.iter().any(|c| c == *n))
        .ok_or_else(|| HwError::unsupported("profilo energetico"))?;
    sys.set(PROFILE, name)
}

/// Riscrive il profilo corrente: il firmware ricarica i propri limiti.
pub fn rewrite_profile(sys: &Sys) -> HwResult<()> {
    match current_profile(sys) {
        // "custom" indica più driver con profili diversi: non è scrivibile.
        Some(p) if p != "custom" => sys.set(PROFILE, &p),
        _ => Ok(()),
    }
}

/// Alimentatori e batterie del computer, escluse quelle di mouse e cuffie.
fn supplies(sys: &Sys) -> Vec<(PathBuf, String)> {
    sys.list(SUPPLIES)
        .into_iter()
        .filter(|p| sys.read(p.join("scope")).as_deref() != Some("Device"))
        .filter_map(|p| sys.read(p.join("type")).map(|t| (p, t)))
        .collect()
}

pub fn battery_path(sys: &Sys) -> Option<PathBuf> {
    supplies(sys)
        .into_iter()
        .find(|(p, t)| t == "Battery" && sys.exists(p.join("capacity")))
        .map(|(p, _)| p)
}

pub fn ac_online(sys: &Sys) -> bool {
    let online: Vec<bool> = supplies(sys)
        .iter()
        .filter(|(_, t)| t == "Mains" || t.starts_with("USB"))
        .filter_map(|(p, _)| sys.read(p.join("online")))
        .map(|v| v != "0")
        .collect();
    if !online.is_empty() {
        return online.contains(&true);
    }
    // Nessun alimentatore esposto: un desktop è sempre alimentato, un
    // portatile lo è se la batteria non si sta scaricando.
    battery_path(sys)
        .and_then(|b| sys.read(b.join("status")))
        .is_none_or(|status| status != "Discharging")
}

pub fn source_name(ac: bool) -> &'static str {
    if ac {
        "ac"
    } else {
        "battery"
    }
}

pub fn battery(sys: &Sys) -> Option<BatteryState> {
    let bat = battery_path(sys)?;
    let micro = |name: &str| {
        sys.read_num::<i64>(bat.join(name))
            .map(|v| v as f32 / 1_000_000.0)
    };
    let power_now_w = micro("power_now")
        .or_else(|| Some(micro("voltage_now")? * micro("current_now")?))
        .unwrap_or(0.0)
        .abs();
    Some(BatteryState {
        charge_limit: sys.read_num(bat.join("charge_control_end_threshold")),
        capacity: sys.read_num(bat.join("capacity")).unwrap_or(0),
        status: sys.read(bat.join("status")).unwrap_or_default(),
        power_now_w,
    })
}

pub fn set_charge_limit(sys: &Sys, percent: u8) -> HwResult<()> {
    let path = battery_path(sys)
        .map(|b| b.join("charge_control_end_threshold"))
        .filter(|p| sys.exists(p))
        .ok_or_else(|| HwError::unsupported("limite di ricarica"))?;
    sys.set(path, &percent.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sysfs::TempRoot;

    fn supply(r: &TempRoot, name: &str, fields: &[(&str, &str)]) {
        for (f, v) in fields {
            r.put(&format!("{SUPPLIES}/{name}/{f}"), v);
        }
    }

    #[test]
    fn finds_supplies_by_type_whatever_the_name() {
        let r = TempRoot::new();
        let sys = Sys::new(r.path());
        supply(&r, "ACAD", &[("type", "Mains"), ("online", "0")]);
        supply(
            &r,
            "BAT1",
            &[
                ("type", "Battery"),
                ("capacity", "55"),
                ("status", "Discharging"),
            ],
        );
        supply(
            &r,
            "hidpp_battery_0",
            &[("type", "Battery"), ("scope", "Device"), ("capacity", "9")],
        );
        assert!(!ac_online(&sys));
        assert_eq!(battery(&sys).unwrap().capacity, 55);

        // Ricarica via USB-C con l'alimentatore a barilotto scollegato.
        supply(
            &r,
            "ucsi-source-psy-USBC000:001",
            &[("type", "USB"), ("online", "1")],
        );
        assert!(ac_online(&sys));
    }

    #[test]
    fn desktop_is_always_on_ac_and_has_no_battery() {
        let r = TempRoot::new();
        let sys = Sys::new(r.path());
        supply(
            &r,
            "hidpp_battery_0",
            &[
                ("type", "Battery"),
                ("scope", "Device"),
                ("capacity", "9"),
                ("status", "Discharging"),
            ],
        );
        assert!(ac_online(&sys));
        assert!(battery(&sys).is_none());
        assert!(set_charge_limit(&sys, 80).unwrap_err().is_unsupported());
    }

    #[test]
    fn level_uses_the_name_offered_by_the_driver() {
        let r = TempRoot::new();
        let sys = Sys::new(r.path());
        assert!(write_level(&sys, Level::Quiet)
            .unwrap_err()
            .is_unsupported());
        r.put(PROFILE, "balanced")
            .put(CHOICES, "low-power balanced performance");
        write_level(&sys, Level::Quiet).unwrap();
        assert_eq!(r.get(PROFILE), "low-power");
        assert_eq!(Level::from_name("low-power"), Some(Level::Quiet));
        assert_eq!(Level::from_name("custom"), None);
    }
}
