//! Profili per modello: i range di PPT, GPU e clock NON sono uguali su tutti
//! i ROG Strix. Il profilo viene scelto dal DMI e può essere sovrascritto con
//! `/etc/rog-control/device.json`.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::hardware::attrs;
use crate::protocol::{DeviceLimits, ValueRange};
use crate::sysfs::Sys;

const OVERRIDE: &str = "/etc/rog-control/device.json";

fn valid_range(r: ValueRange, max_limit: i32) -> bool {
    r.min >= 0 && r.max >= r.min && r.max <= max_limit
}

/// Nome del modello. Sui PC assemblati `product_name` contiene un testo
/// generico: vale quello della scheda madre.
pub fn model_name(sys: &Sys) -> String {
    let (product, board) = dmi(sys);
    if product.is_empty() || product == "System Product Name" {
        board
    } else {
        product
    }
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

fn builtin_g713rm(sys: &Sys) -> DeviceLimits {
    DeviceLimits {
        ppt_supported: attrs::PPT_SPL.supported(sys) && attrs::PPT_SPPT.supported(sys),
        profile: "ROG Strix G713RM (G713RM)".to_string(),
        source: "builtin".to_string(),
        // Valori ufficiali Armoury Crate per G713RM.
        ppt_spl: ValueRange { min: 28, max: 90 },
        ppt_sppt: ValueRange { min: 28, max: 100 },
        ppt_fppt: ValueRange { min: 28, max: 125 },
        fppt_supported: attrs::PPT_FPPT.supported(sys),
        gpu_temp: ValueRange { min: 75, max: 87 },
        gpu_boost: ValueRange { min: 5, max: 25 },
        gpu_base: ValueRange { min: 0, max: 200 },
        gpu_mem: ValueRange { min: 0, max: 300 },
        fan_labels: BTreeMap::new(),
    }
}

/// Modello sconosciuto: si usano solo gli intervalli dichiarati dal firmware.
/// Senza di essi i limiti CPU restano disattivati, perché un valore adatto a
/// un portatile può essere sbagliato per un altro.
fn generic(sys: &Sys, profile: &str) -> DeviceLimits {
    let (spl, sppt) = (attrs::PPT_SPL.range(sys), attrs::PPT_SPPT.range(sys));
    let fppt = attrs::PPT_FPPT.range(sys);
    let none = ValueRange { min: 0, max: 0 };
    DeviceLimits {
        profile: format!("{profile} (profilo generico)"),
        source: "generic".to_string(),
        ppt_supported: spl.is_some() && sppt.is_some(),
        ppt_spl: spl.unwrap_or(none),
        ppt_sppt: sppt.unwrap_or(none),
        ppt_fppt: fppt.unwrap_or(none),
        fppt_supported: fppt.is_some(),
        // Intervalli imposti dal kernel, uguali per tutti i modelli.
        gpu_temp: attrs::NV_TEMP
            .range(sys)
            .unwrap_or(ValueRange { min: 75, max: 87 }),
        gpu_boost: attrs::NV_BOOST
            .range(sys)
            .unwrap_or(ValueRange { min: 5, max: 25 }),
        gpu_base: ValueRange { min: 0, max: 200 },
        gpu_mem: ValueRange { min: 0, max: 300 },
        fan_labels: BTreeMap::new(),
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
    /// Nomi delle ventole per numero, per esempio `{ "2": "CPU" }`.
    fan_labels: BTreeMap<u8, String>,
}

fn apply_override(sys: &Sys, base: DeviceLimits, text: &str) -> Result<DeviceLimits, String> {
    let o: DeviceOverride = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let pick = |name: &str, value: Option<ValueRange>, base: ValueRange, max: i32| match value {
        None => Ok(base),
        Some(r) if valid_range(r, max) => Ok(r),
        Some(r) => Err(format!(
            "{name}: range non valido ({}–{}, massimo {max})",
            r.min, r.max
        )),
    };
    let declares_ppt = o.ppt_spl.is_some() && o.ppt_sppt.is_some();
    Ok(DeviceLimits {
        ppt_supported: base.ppt_supported
            || (declares_ppt && attrs::PPT_SPL.supported(sys) && attrs::PPT_SPPT.supported(sys)),
        profile: o
            .profile
            .filter(|p| !p.trim().is_empty())
            .unwrap_or_else(|| base.profile.clone()),
        source: "config".to_string(),
        // 250 W è il massimo accettato dal kernel per i PPT.
        ppt_spl: pick("ppt_spl", o.ppt_spl, base.ppt_spl, 250)?,
        ppt_sppt: pick("ppt_sppt", o.ppt_sppt, base.ppt_sppt, 250)?,
        ppt_fppt: pick("ppt_fppt", o.ppt_fppt, base.ppt_fppt, 250)?,
        fppt_supported: o.fppt_supported.unwrap_or(base.fppt_supported)
            && attrs::PPT_FPPT.supported(sys),
        gpu_temp: pick("gpu_temp", o.gpu_temp, base.gpu_temp, 120)?,
        gpu_boost: pick("gpu_boost", o.gpu_boost, base.gpu_boost, 100)?,
        gpu_base: pick("gpu_base", o.gpu_base, base.gpu_base, 1000)?,
        gpu_mem: pick("gpu_mem", o.gpu_mem, base.gpu_mem, 2000)?,
        fan_labels: o.fan_labels,
    })
}

fn detect_model(sys: &Sys) -> DeviceLimits {
    let (product, board) = dmi(sys);
    let joined = format!("{product} {board}").to_uppercase();
    if joined.contains("G713RM") {
        return builtin_g713rm(sys);
    }
    let name = model_name(sys);
    generic(sys, if name.is_empty() { "ASUS" } else { &name })
}

pub fn detect(sys: &Sys) -> DeviceLimits {
    let base = detect_model(sys);
    let Some(text) = sys.read(OVERRIDE) else {
        return base;
    };
    match apply_override(sys, base.clone(), &text) {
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
    fn unknown_model_has_ppt_only_with_known_ranges() {
        let r = root("ROG Zephyrus");
        let sys = Sys::new(r.path());
        for a in ["ppt_pl1_spl", "ppt_pl2_sppt", "ppt_fppt"] {
            r.put(&format!("{}/{a}", attrs::WMI), "5");
        }
        assert!(!detect(&sys).ppt_supported);
        r.put(OVERRIDE, EXAMPLE);
        assert!(
            detect(&sys).ppt_supported,
            "intervalli dichiarati dall'utente"
        );
        r.put(OVERRIDE, "{}");
        for a in ["ppt_pl1_spl", "ppt_pl2_sppt"] {
            for (f, v) in [
                ("current_value", "35"),
                ("min_value", "15"),
                ("max_value", "45"),
            ] {
                r.put(&format!("{}/{a}/{f}", attrs::FW_ATTRS), v);
            }
        }
        let l = detect(&sys);
        assert!(l.ppt_supported);
        assert_eq!((l.ppt_spl.min, l.ppt_spl.max), (15, 45));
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
