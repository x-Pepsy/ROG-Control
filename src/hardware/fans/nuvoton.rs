//! Ventole delle schede madri desktop ASUS (chip Nuvoton, driver `nct6775`).
//!
//! La curva gira nel chip (Smart Fan IV): se il demone si ferma le ventole
//! continuano a funzionare. Quattro punti sono modificabili; il quinto è la
//! soglia critica del BIOS e non viene mai toccato.
//!
//! Prima di cambiare una ventola si salvano i valori del BIOS, così
//! "Automatico" può ripristinarli. Valgono fino al riavvio, quando il BIOS
//! reimposta il chip.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{HwError, HwResult, Report};
use crate::hardware::file_name;
use crate::protocol::{CurvePoint, FanCurve, FanState};
use crate::store;
use crate::sysfs::Sys;

pub const POINTS: usize = 4;
const SMART_FAN_IV: &str = "5";
const SNAPSHOT: &str = "/var/lib/rog-control/bios-fans.json";
/// Da quale connettore dipenda una pompa non è rilevabile: nessuna curva può
/// scendere sotto questa velocità.
const MIN_PERCENT: u32 = 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BiosFan {
    enable: String,
    points: Vec<CurvePoint>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Snapshot {
    boot_id: String,
    fans: BTreeMap<u8, BiosFan>,
}

fn boot_id(sys: &Sys) -> String {
    sys.read("/proc/sys/kernel/random/boot_id")
        .unwrap_or_default()
}

fn load(sys: &Sys) -> Snapshot {
    let current = boot_id(sys);
    store::load(&sys.path(SNAPSHOT), |text| {
        serde_json::from_str::<Snapshot>(text).map_err(|e| e.to_string())
    })
    .filter(|s| s.boot_id == current)
    .unwrap_or(Snapshot {
        boot_id: current,
        fans: BTreeMap::new(),
    })
}

fn save(sys: &Sys, snapshot: &Snapshot) -> HwResult<()> {
    let path = sys.path(SNAPSHOT);
    store::save(&path, snapshot).map_err(|e| HwError::io(&path, e))
}

pub fn find(sys: &Sys) -> Option<PathBuf> {
    // Lo stesso chip si trova anche su schede di altri produttori.
    sys.read("/sys/devices/virtual/dmi/id/board_vendor")
        .filter(|v| v.to_uppercase().contains("ASUS"))?;
    sys.list("/sys/class/hwmon").into_iter().find(|dir| {
        sys.read(dir.join("name"))
            .is_some_and(|n| n.starts_with("nct6"))
            && sys.exists(dir.join("pwm1_auto_point4_pwm"))
    })
}

fn point_path(chip: &Path, fan: u8, point: usize, kind: &str) -> PathBuf {
    chip.join(format!("pwm{fan}_auto_point{point}_{kind}"))
}

fn enable_path(chip: &Path, fan: u8) -> PathBuf {
    chip.join(format!("pwm{fan}_enable"))
}

fn read_points(sys: &Sys, chip: &Path, fan: u8) -> Option<Vec<CurvePoint>> {
    (1..=POINTS)
        .map(|i| {
            let milli: u32 = sys.read_num(point_path(chip, fan, i, "temp"))?;
            Some(CurvePoint {
                temp: u8::try_from(milli / 1000).ok()?,
                pwm: sys.read_num(point_path(chip, fan, i, "pwm"))?,
            })
        })
        .collect()
}

/// Ventole collegate. Un connettore vuoto riporta sempre 0 giri, quindi viene
/// nascosto se non ha una curva impostata dall'utente.
pub fn states(sys: &Sys, chip: &Path, configured: &[FanCurve]) -> Vec<FanState> {
    (1..=7u8)
        .filter_map(|fan| {
            let rpm: u32 = sys.read_num(chip.join(format!("fan{fan}_input")))?;
            let custom = configured.iter().any(|c| c.fan == fan);
            if rpm == 0 && !custom {
                return None;
            }
            let points = read_points(sys, chip, fan);
            let source: Option<u8> = sys.read_num(chip.join(format!("pwm{fan}_temp_sel")));
            let source = source.map(|s| chip.join(format!("temp{s}")));
            let temp = |suffix: &str| sys.read(format!("{}_{suffix}", source.as_ref()?.display()));
            Some(FanState {
                fan,
                label: format!("Ventola {fan}"),
                rpm,
                controllable: points.is_some(),
                custom,
                points: points.unwrap_or_default(),
                temp_source: temp("label"),
                temp_c: temp("input")
                    .and_then(|v| v.parse::<f32>().ok())
                    .map(|milli| milli / 1000.0),
            })
        })
        .collect()
}

pub fn validate(points: &[CurvePoint]) -> HwResult<()> {
    super::validate(points, POINTS)?;
    if points
        .iter()
        .any(|p| u32::from(p.pwm) * 100 < MIN_PERCENT * 255)
    {
        return Err(HwError::invalid(format!(
            "velocità minima {MIN_PERCENT}%: il connettore potrebbe alimentare una pompa"
        )));
    }
    Ok(())
}

/// Porta le ventole allo stato voluto: curva per quelle elencate, valori del
/// BIOS per quelle modificate in precedenza. Le altre non vengono toccate.
pub fn apply(sys: &Sys, chip: &Path, want: &[FanCurve]) -> Report {
    let mut report = Report::default();
    let mut snapshot = load(sys);

    let released: Vec<u8> = snapshot
        .fans
        .keys()
        .copied()
        .filter(|fan| !want.iter().any(|w| w.fan == *fan))
        .collect();
    for fan in released {
        let bios = snapshot.fans[&fan].clone();
        let result = write_curve(sys, chip, fan, &bios.points, &bios.enable);
        if result.is_ok() {
            snapshot.fans.remove(&fan);
            report.add("valori BIOS", save(sys, &snapshot));
        }
        report.add(&format!("ventola {fan}"), result);
    }
    for w in want {
        let result = take_over(sys, chip, &mut snapshot, w.fan)
            .and_then(|()| validate(&w.points))
            .and_then(|()| check_critical(sys, chip, w))
            .and_then(|()| write_curve(sys, chip, w.fan, &w.points, SMART_FAN_IV));
        report.add(&format!("curva ventola {}", w.fan), result);
    }
    report
}

/// Salva i valori del BIOS su disco prima della prima modifica.
fn take_over(sys: &Sys, chip: &Path, snapshot: &mut Snapshot, fan: u8) -> HwResult<()> {
    if snapshot.fans.contains_key(&fan) {
        return Ok(());
    }
    let missing = || HwError::unsupported(format!("controllo ventola {fan}"));
    let bios = BiosFan {
        enable: sys.read(enable_path(chip, fan)).ok_or_else(missing)?,
        points: read_points(sys, chip, fan).ok_or_else(missing)?,
    };
    snapshot.fans.insert(fan, bios);
    let saved = save(sys, snapshot);
    if saved.is_err() {
        // Senza copia non si potrebbe tornare indietro.
        snapshot.fans.remove(&fan);
    }
    saved
}

fn check_critical(sys: &Sys, chip: &Path, w: &FanCurve) -> HwResult<()> {
    let critical: Option<u32> = sys.read_num(point_path(chip, w.fan, POINTS + 1, "temp"));
    let last = w.points.last().map_or(0, |p| u32::from(p.temp) * 1000);
    match critical {
        Some(critical) if last > critical => Err(HwError::invalid(format!(
            "l'ultimo punto non può superare la soglia critica del BIOS ({} °C)",
            critical / 1000
        ))),
        _ => Ok(()),
    }
}

fn write_curve(
    sys: &Sys,
    chip: &Path,
    fan: u8,
    points: &[CurvePoint],
    enable: &str,
) -> HwResult<()> {
    for (i, p) in points.iter().enumerate() {
        let milli = u32::from(p.temp) * 1000;
        sys.set(point_path(chip, fan, i + 1, "temp"), &milli.to_string())?;
        sys.set(point_path(chip, fan, i + 1, "pwm"), &p.pwm.to_string())?;
    }
    sys.set(enable_path(chip, fan), enable)
}

/// Ventole lette dal controller integrato (`asus_ec_sensors`): sola lettura.
pub fn ec_fans(sys: &Sys) -> Vec<FanState> {
    let Some(ec) = crate::hardware::hwmon_by_name(sys, "asusec") else {
        return Vec::new();
    };
    sys.list(&ec)
        .into_iter()
        .filter_map(|path| {
            let name = file_name(&path);
            let index: u8 = name
                .strip_prefix("fan")?
                .strip_suffix("_input")?
                .parse()
                .ok()?;
            let rpm: u32 = sys.read_num(&path).filter(|rpm| *rpm > 0)?;
            Some(FanState {
                // Numerazione separata da quella del chip principale.
                fan: index.checked_add(100)?,
                label: sys
                    .read(ec.join(format!("fan{index}_label")))
                    .unwrap_or_else(|| format!("EC {index}")),
                rpm,
                ..Default::default()
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sysfs::{FakeKernel, TempRoot};
    use std::sync::Arc;

    const CHIP: &str = "/sys/class/hwmon/hwmon3";

    /// Il driver rifiuta Smart Fan IV se i punti non sono crescenti.
    struct Nct;
    impl FakeKernel for Nct {
        fn before_write(&self, sys: &Sys, path: &str, value: &str) -> std::io::Result<()> {
            assert!(!path.contains("auto_point5"), "soglia critica modificata");
            let Some(fan) = path.strip_suffix("_enable").and_then(|p| p.chars().last()) else {
                return Ok(());
            };
            let fan = fan.to_digit(10).unwrap() as u8;
            let points = read_points(sys, Path::new(CHIP), fan).unwrap();
            if value == "5" && !points.is_sorted_by_key(|p| (p.temp, p.pwm)) {
                return Err(std::io::ErrorKind::InvalidInput.into());
            }
            Ok(())
        }
    }

    fn board() -> (TempRoot, Sys) {
        let r = TempRoot::new();
        r.put(
            "/sys/devices/virtual/dmi/id/board_vendor",
            "ASUSTeK COMPUTER INC.",
        )
        .put("/proc/sys/kernel/random/boot_id", "boot-1")
        .put(&format!("{CHIP}/name"), "nct6799")
        .put(&format!("{CHIP}/temp7_label"), "CPUTIN")
        .put(&format!("{CHIP}/temp7_input"), "41500");
        for fan in 1..=3 {
            r.put(
                &format!("{CHIP}/fan{fan}_input"),
                if fan == 3 { "0" } else { "900" },
            )
            .put(&format!("{CHIP}/pwm{fan}_enable"), "5")
            .put(&format!("{CHIP}/pwm{fan}_temp_sel"), "7");
            for (i, (t, p)) in [(30, 80), (50, 110), (65, 180), (75, 255), (85, 255)]
                .iter()
                .enumerate()
            {
                let i = i + 1;
                r.put(
                    &format!("{CHIP}/pwm{fan}_auto_point{i}_temp"),
                    &format!("{t}000"),
                );
                r.put(
                    &format!("{CHIP}/pwm{fan}_auto_point{i}_pwm"),
                    &p.to_string(),
                );
            }
        }
        let sys = Sys::new(r.path()).with_kernel(Arc::new(Nct));
        (r, sys)
    }

    fn curve(fan: u8, points: [(u8, u8); 4]) -> FanCurve {
        let points = points
            .iter()
            .map(|&(temp, pwm)| CurvePoint { temp, pwm })
            .collect();
        FanCurve { fan, points }
    }

    const QUIET: [(u8, u8); 4] = [(40, 60), (60, 90), (70, 150), (80, 255)];

    #[test]
    fn lists_connected_fans_with_their_temperature() {
        let (_r, sys) = board();
        let chip = find(&sys).unwrap();
        let fans = states(&sys, &chip, &[]);
        assert_eq!(fans.iter().map(|f| f.fan).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(fans[0].points.len(), POINTS);
        assert_eq!(fans[0].temp_source.as_deref(), Some("CPUTIN"));
        assert_eq!(fans[0].temp_c, Some(41.5));
        assert!(fans[0].controllable && !fans[0].custom);
    }

    #[test]
    fn auto_brings_back_the_bios_curve_even_after_a_restart() {
        let (r, sys) = board();
        let chip = find(&sys).unwrap();
        let get = |f: &str| r.get(&format!("{CHIP}/{f}"));
        assert!(apply(&sys, &chip, &[curve(1, QUIET), curve(2, QUIET)]).is_complete());
        assert_eq!(get("pwm1_auto_point2_temp"), "60000");
        // Riapplicare non deve scambiare la nostra curva per quella del BIOS.
        assert!(apply(&sys, &chip, &[curve(1, QUIET), curve(2, QUIET)]).is_complete());
        assert!(apply(&sys, &chip, &[curve(2, QUIET)]).is_complete());
        assert_eq!(get("pwm1_auto_point2_temp"), "50000");
        assert_eq!(get("pwm1_auto_point1_pwm"), "80");
        assert_eq!(get("pwm2_auto_point2_temp"), "60000");
        assert_eq!(get("pwm3_auto_point1_pwm"), "80", "mai toccata");
    }

    #[test]
    fn snapshot_is_only_valid_for_the_current_boot() {
        let (r, sys) = board();
        let chip = find(&sys).unwrap();
        apply(&sys, &chip, &[curve(1, QUIET)]);
        // Riavvio: il BIOS (con una curva nuova) ha reimpostato il chip.
        r.put("/proc/sys/kernel/random/boot_id", "boot-2")
            .put(&format!("{CHIP}/pwm1_auto_point1_pwm"), "99");
        assert!(apply(&sys, &chip, &[]).is_complete());
        assert_eq!(r.get(&format!("{CHIP}/pwm1_auto_point1_pwm")), "99");
    }

    #[test]
    fn dangerous_curves_are_refused() {
        let (r, sys) = board();
        let chip = find(&sys).unwrap();
        for bad in [
            [(40, 0), (60, 90), (70, 150), (80, 255)], // potrebbe essere una pompa
            [(40, 60), (60, 90), (70, 150), (90, 255)], // oltre la soglia critica
        ] {
            assert!(!apply(&sys, &chip, &[curve(1, bad)]).failed.is_empty());
            assert_eq!(r.get(&format!("{CHIP}/pwm1_auto_point1_pwm")), "80");
        }
    }

    #[test]
    fn other_vendors_are_left_alone() {
        let (r, sys) = board();
        r.put("/sys/devices/virtual/dmi/id/board_vendor", "Altro");
        assert!(find(&sys).is_none());
    }
}
