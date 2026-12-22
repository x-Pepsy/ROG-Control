//! Profili per modello: i range di PPT, GPU e clock NON sono uguali su tutti
//! i ROG Strix. Il profilo viene scelto dal DMI e può essere sovrascritto con
//! `/etc/rog-control/device.json`.

use serde::Deserialize;

use crate::protocol::{DeviceLimits, ValueRange};
use crate::sysfs::Sys;

const FW_ATTRS: &str = "/sys/class/firmware-attributes/asus-armoury/attributes";
const WMI: &str = "/sys/devices/platform/asus-nb-wmi";
const OVERRIDE: &str = "/etc/rog-control/device.json";

fn fw_num(sys: &Sys, attr: &str, field: &str) -> Option<i32> {
    sys.read_num(format!("{FW_ATTRS}/{attr}/{field}"))
}

fn range_from_fw(sys: &Sys, attr: &str) -> Option<ValueRange> {
    let min = fw_num(sys, attr, "min_value")?;
    let max = fw_num(sys, attr, "max_value")?;
    if max >= min && min >= 0 {
        Some(ValueRange { min, max })
    } else {
        None
    }
}

fn valid_range(r: ValueRange, max_limit: i32) -> bool {
    r.min >= 0 && r.max >= r.min && r.max <= max_limit
}

fn dmi(sys: &Sys) -> (String, String) {
    let product = sys
        .read("/sys/devices/virtual/dmi/id/product_name")
        .unwrap_or_default();
    let board = sys
        .read("/sys/devices/virtual/dmi/id/board_name")
        .unwrap_or_default();
    (product, board)
}

fn builtin_g713rm() -> DeviceLimits {
    DeviceLimits {
        profile: "ROG Strix G713RM (G713RM)".to_string(),
        source: "builtin".to_string(),
        // Valori ufficiali Armoury Crate per G713RM.
        ppt_spl: ValueRange { min: 28, max: 90 },
        ppt_sppt: ValueRange { min: 28, max: 100 },
        ppt_fppt: ValueRange { min: 28, max: 125 },
        fppt_supported: true,
        gpu_temp: ValueRange { min: 75, max: 87 },
        gpu_boost: ValueRange { min: 5, max: 25 },
        gpu_base: ValueRange { min: 0, max: 200 },
        gpu_mem: ValueRange { min: 0, max: 300 },
    }
}

fn generic(sys: &Sys, profile: &str) -> DeviceLimits {
    let spl = range_from_fw(sys, "ppt_pl1_spl");
    let sppt = range_from_fw(sys, "ppt_pl2_sppt");
    let fppt = range_from_fw(sys, "ppt_pl3_fppt");
    let fppt_supported = fppt.is_some() || sys.exists(format!("{WMI}/ppt_fppt"));

    DeviceLimits {
        profile: format!("{profile} (profilo generico)"),
        source: "generic".to_string(),
        // Se il firmware espone i range (asus-armoury) li usiamo, altrimenti
        // ripieghiamo su limiti prudenti.
        ppt_spl: spl.unwrap_or(ValueRange { min: 28, max: 90 }),
        ppt_sppt: sppt.unwrap_or(ValueRange { min: 28, max: 90 }),
        ppt_fppt: fppt.unwrap_or(ValueRange { min: 28, max: 90 }),
        fppt_supported,
        gpu_temp: ValueRange { min: 75, max: 87 },
        gpu_boost: ValueRange { min: 5, max: 25 },
        gpu_base: ValueRange { min: 0, max: 200 },
        gpu_mem: ValueRange { min: 0, max: 300 },
    }
}

/// Contenuto di `device.json`: ogni campo è facoltativo e sostituisce solo il
/// valore corrispondente del profilo rilevato.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct DeviceOverride {
    profile: Option<String>,
    /// Accettato per compatibilità, ma ignorato: la sorgente è sempre "config".
    #[allow(dead_code)]
    source: Option<String>,
    ppt_spl: Option<ValueRange>,
    ppt_sppt: Option<ValueRange>,
    ppt_fppt: Option<ValueRange>,
    fppt_supported: Option<bool>,
    gpu_temp: Option<ValueRange>,
    gpu_boost: Option<ValueRange>,
    gpu_base: Option<ValueRange>,
    gpu_mem: Option<ValueRange>,
}

fn apply_override(base: DeviceLimits, text: &str) -> Result<DeviceLimits, String> {
    let o: DeviceOverride = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let pick = |name: &str, value: Option<ValueRange>, base: ValueRange, max: i32| match value {
        None => Ok(base),
        Some(r) if valid_range(r, max) => Ok(r),
        Some(r) => Err(format!(
            "{name}: range non valido ({}–{}, massimo {max})",
            r.min, r.max
        )),
    };
    Ok(DeviceLimits {
        profile: o
            .profile
            .filter(|p| !p.trim().is_empty())
            .unwrap_or_else(|| base.profile.clone()),
        source: "config".to_string(),
        // 250 W è il massimo accettato dal kernel per i PPT.
        ppt_spl: pick("ppt_spl", o.ppt_spl, base.ppt_spl, 250)?,
        ppt_sppt: pick("ppt_sppt", o.ppt_sppt, base.ppt_sppt, 250)?,
        ppt_fppt: pick("ppt_fppt", o.ppt_fppt, base.ppt_fppt, 250)?,
        fppt_supported: o.fppt_supported.unwrap_or(base.fppt_supported),
        gpu_temp: pick("gpu_temp", o.gpu_temp, base.gpu_temp, 120)?,
        gpu_boost: pick("gpu_boost", o.gpu_boost, base.gpu_boost, 100)?,
        gpu_base: pick("gpu_base", o.gpu_base, base.gpu_base, 1000)?,
        gpu_mem: pick("gpu_mem", o.gpu_mem, base.gpu_mem, 2000)?,
    })
}

fn detect_model(sys: &Sys) -> DeviceLimits {
    let (product, board) = dmi(sys);
    let joined = format!("{product} {board}").to_uppercase();
    if joined.contains("G713RM") {
        return builtin_g713rm();
    }
    let name = if product.is_empty() {
        "ASUS ROG".to_string()
    } else {
        product
    };
    generic(sys, &name)
}

pub fn detect(sys: &Sys) -> DeviceLimits {
    let base = detect_model(sys);
    let Some(text) = sys.read(OVERRIDE) else {
        return base;
    };
    match apply_override(base.clone(), &text) {
        Ok(limits) => limits,
        Err(e) => {
            eprintln!("{OVERRIDE} ignorato: {e}");
            base
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sysfs::TempRoot;

    const EXAMPLE: &str = include_str!("../packaging/device.json.example");

    fn root(product: &str) -> TempRoot {
        let r = TempRoot::new();
        r.put("/sys/devices/virtual/dmi/id/product_name", product);
        r
    }

    #[test]
    fn shipped_example_is_accepted() {
        let r = root("Altro modello");
        r.put(OVERRIDE, EXAMPLE);
        let l = detect(&Sys::new(r.path()));
        assert_eq!(l.source, "config");
        assert_eq!((l.ppt_fppt.min, l.ppt_fppt.max), (28, 125));
        assert_eq!(
            l.gpu_boost.min, 5,
            "il kernel rifiuta Dynamic Boost sotto 5 W"
        );
    }

    #[test]
    fn partial_override_keeps_detected_values() {
        let r = root("ROG Strix G713RM_G713RM");
        r.put(OVERRIDE, r#"{ "ppt_spl": { "min": 30, "max": 60 } }"#);
        let l = detect(&Sys::new(r.path()));
        assert_eq!((l.ppt_spl.min, l.ppt_spl.max), (30, 60));
        assert_eq!(l.ppt_fppt.max, 125);
    }

    #[test]
    fn invalid_override_falls_back_to_model() {
        for bad in [
            "{",
            r#"{ "ppt_spl": { "min": 90, "max": 10 } }"#,
            r#"{ "ppt_slp": 1 }"#,
        ] {
            let r = root("ROG Strix G713RM_G713RM");
            r.put(OVERRIDE, bad);
            assert_eq!(detect(&Sys::new(r.path())).source, "builtin", "{bad}");
        }
    }
}
