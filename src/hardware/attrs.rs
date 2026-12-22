//! Attributi firmware ASUS.
//!
//! Lo stesso valore può essere esposto da `asus-armoury` (kernel ≥ 6.19) e
//! dagli attributi storici di `asus-nb-wmi`, deprecati e disattivabili nella
//! configurazione del kernel. Si preferisce il primo quando è leggibile: su
//! alcuni modelli esiste ma risponde ENODEV.

use crate::error::{HwError, HwResult};
use crate::protocol::ValueRange;
use crate::sysfs::Sys;

pub const FW_ATTRS: &str = "/sys/class/firmware-attributes/asus-armoury/attributes";
pub const WMI: &str = "/sys/devices/platform/asus-nb-wmi";

pub struct Attr {
    armoury: &'static str,
    legacy: &'static str,
}

pub const PPT_SPL: Attr = Attr::new("ppt_pl1_spl", "ppt_pl1_spl");
pub const PPT_SPPT: Attr = Attr::new("ppt_pl2_sppt", "ppt_pl2_sppt");
pub const PPT_FPPT: Attr = Attr::new("ppt_pl3_fppt", "ppt_fppt");
pub const NV_TEMP: Attr = Attr::new("nv_temp_target", "nv_temp_target");
pub const NV_BOOST: Attr = Attr::new("nv_dynamic_boost", "nv_dynamic_boost");
pub const GPU_MUX: Attr = Attr::new("gpu_mux_mode", "gpu_mux_mode");
pub const DGPU_DISABLE: Attr = Attr::new("dgpu_disable", "dgpu_disable");
pub const PANEL_OVERDRIVE: Attr = Attr::new("panel_overdrive", "panel_od");
pub const BOOT_SOUND: Attr = Attr::new("boot_sound", "boot_sound");
pub const CHARGE_MODE: Attr = Attr::new("charge_mode", "charge_mode");

impl Attr {
    const fn new(armoury: &'static str, legacy: &'static str) -> Self {
        Self { armoury, legacy }
    }

    fn armoury_path(&self, field: &str) -> String {
        format!("{FW_ATTRS}/{}/{field}", self.armoury)
    }

    fn path(&self, sys: &Sys) -> Option<String> {
        [
            self.armoury_path("current_value"),
            format!("{WMI}/{}", self.legacy),
        ]
        .into_iter()
        .find(|p| sys.read(p).is_some())
    }

    pub fn supported(&self, sys: &Sys) -> bool {
        self.path(sys).is_some()
    }

    pub fn read(&self, sys: &Sys) -> Option<String> {
        sys.read(self.path(sys)?)
    }

    pub fn read_num<T: std::str::FromStr>(&self, sys: &Sys) -> Option<T> {
        self.read(sys)?.parse().ok()
    }

    pub fn read_bool(&self, sys: &Sys) -> Option<bool> {
        self.read(sys).map(|v| v == "1")
    }

    pub fn write(&self, sys: &Sys, value: impl ToString) -> HwResult<()> {
        let path = self
            .path(sys)
            .ok_or_else(|| HwError::unsupported(self.armoury))?;
        sys.set(path, &value.to_string())
    }

    /// Intervallo dichiarato dal firmware per l'alimentazione in uso.
    pub fn range(&self, sys: &Sys) -> Option<ValueRange> {
        sys.read(self.armoury_path("current_value"))?;
        let min: i32 = sys.read_num(self.armoury_path("min_value"))?;
        let max: i32 = sys.read_num(self.armoury_path("max_value"))?;
        (0 <= min && min <= max).then_some(ValueRange { min, max })
    }

    /// Riscrive il valore predefinito dichiarato dal firmware, se esiste.
    pub fn write_default(&self, sys: &Sys) -> HwResult<bool> {
        if sys.read(self.armoury_path("current_value")).is_none() {
            return Ok(false);
        }
        match sys.read_num::<i32>(self.armoury_path("default_value")) {
            Some(value) => self.write(sys, value).map(|()| true),
            None => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sysfs::TempRoot;

    #[test]
    fn prefers_armoury_and_falls_back_to_legacy() {
        let r = TempRoot::new();
        let sys = Sys::new(r.path());
        assert!(PPT_FPPT.write(&sys, 40).unwrap_err().is_unsupported());

        r.put(&format!("{WMI}/ppt_fppt"), "5");
        PPT_FPPT.write(&sys, 40).unwrap();
        assert_eq!(r.get(&format!("{WMI}/ppt_fppt")), "40");
        assert!(PPT_FPPT.range(&sys).is_none());

        for (f, v) in [
            ("current_value", "50"),
            ("min_value", "15"),
            ("max_value", "90"),
            ("default_value", "65"),
        ] {
            r.put(&format!("{FW_ATTRS}/ppt_pl3_fppt/{f}"), v);
        }
        PPT_FPPT.write(&sys, 70).unwrap();
        assert_eq!(
            r.get(&format!("{FW_ATTRS}/ppt_pl3_fppt/current_value")),
            "70"
        );
        assert_eq!(r.get(&format!("{WMI}/ppt_fppt")), "40");
        assert_eq!(PPT_FPPT.range(&sys).map(|r| (r.min, r.max)), Some((15, 90)));
        assert!(PPT_FPPT.write_default(&sys).unwrap());
        assert_eq!(
            r.get(&format!("{FW_ATTRS}/ppt_pl3_fppt/current_value")),
            "65"
        );
    }
}
