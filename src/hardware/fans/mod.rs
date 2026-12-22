//! Ventole: portatili ASUS (`asus` + `asus_custom_fan_curve`, 8 punti) e
//! schede madri desktop ([`nuvoton`], 4 punti).

use crate::error::{HwError, HwResult, Report};
use crate::protocol::{CurvePoint, FanCurve, FanState};
use crate::sysfs::Sys;

use super::hwmon_by_name;

mod nuvoton;

const POINTS: usize = 8;
const FANS: std::ops::RangeInclusive<u8> = 1..=3;

pub(super) fn default_curve(fan: u8) -> Vec<CurvePoint> {
    let pwm: [u8; POINTS] = if fan == 1 {
        [0, 30, 50, 80, 120, 160, 200, 255]
    } else {
        [0, 40, 60, 90, 130, 170, 210, 255]
    };
    [40, 50, 60, 70, 78, 84, 90, 96]
        .into_iter()
        .zip(pwm)
        .map(|(temp, pwm)| CurvePoint { temp, pwm })
        .collect()
}

/// PWM prodotto dalla curva a una temperatura, interpolando tra i punti.
/// Sotto il primo punto si assume ventola ferma: è il caso peggiore.
fn pwm_at(points: &[CurvePoint], temp: u8) -> u32 {
    let mut result = 0;
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if temp >= a.temp && temp < b.temp {
            let (span, step) = (u32::from(b.temp - a.temp), u32::from(temp - a.temp));
            let rise = u32::from(b.pwm.saturating_sub(a.pwm));
            return u32::from(a.pwm) + rise * step / span;
        }
    }
    if let Some(last) = points.last().filter(|p| temp >= p.temp) {
        result = u32::from(last.pwm);
    }
    result
}

/// Raffreddamento minimo garantito: (temperatura, percentuale).
const SAFETY: [(u8, u32); 2] = [(80, 20), (90, 40)];

fn validate(points: &[CurvePoint], expected: usize) -> HwResult<()> {
    if points.len() != expected {
        return Err(HwError::invalid(format!(
            "la curva deve avere esattamente {expected} punti"
        )));
    }
    for (i, pair) in points.windows(2).enumerate() {
        if pair[1].temp < pair[0].temp {
            return Err(HwError::invalid(format!(
                "punto {}: le temperature devono essere crescenti",
                i + 2
            )));
        }
        if pair[1].pwm < pair[0].pwm {
            return Err(HwError::invalid(format!(
                "punto {}: le velocità devono essere crescenti",
                i + 2
            )));
        }
    }
    if let Some(p) = points.iter().find(|p| p.temp > 110) {
        return Err(HwError::invalid(format!(
            "temperatura troppo alta: {} °C",
            p.temp
        )));
    }
    for (temp, percent) in SAFETY {
        if pwm_at(points, temp) * 100 < percent * 255 {
            return Err(HwError::invalid(format!(
                "curva non sicura: a {temp} °C serve almeno il {percent}%"
            )));
        }
    }
    Ok(())
}

/// Controlla una curva per la macchina in uso. All'avvio il driver può non
/// essere ancora caricato: in quel caso decide il numero di punti.
pub fn check(sys: &Sys, curve: &FanCurve) -> HwResult<()> {
    let desktop = if hwmon_by_name(sys, "asus_custom_fan_curve").is_some() {
        false
    } else {
        nuvoton::find(sys).is_some() || curve.points.len() == nuvoton::POINTS
    };
    let result = if desktop {
        nuvoton::validate(&curve.points)
    } else {
        validate(&curve.points, POINTS)
    };
    result.map_err(|e| HwError::invalid(format!("ventola {}: {e}", curve.fan)))
}

/// Ventole rilevate. `configured` sono le curve in vigore.
pub fn states(sys: &Sys, configured: &[FanCurve]) -> Vec<FanState> {
    if hwmon_by_name(sys, "asus").is_some() {
        return laptop_states(sys);
    }
    let mut fans = nuvoton::find(sys)
        .map(|chip| nuvoton::states(sys, &chip, configured))
        .unwrap_or_default();
    fans.extend(nuvoton::ec_fans(sys));
    fans
}

/// Porta le ventole allo stato voluto: curva per quelle elencate, automatico
/// per le altre.
///
/// `release` va passato solo se sui portatili le curve attive possono essere
/// del demone: quelle impostate da altri programmi non vanno toccate.
pub fn apply(sys: &Sys, want: &[FanCurve], release: bool) -> Report {
    if hwmon_by_name(sys, "asus_custom_fan_curve").is_none() {
        if let Some(chip) = nuvoton::find(sys) {
            return nuvoton::apply(sys, &chip, want);
        }
    }
    laptop_apply(sys, want, release)
}

fn laptop_states(sys: &Sys) -> Vec<FanState> {
    let Some(base) = hwmon_by_name(sys, "asus") else {
        return Vec::new();
    };
    let curve = hwmon_by_name(sys, "asus_custom_fan_curve");
    FANS.filter_map(|fan| {
        let rpm = sys.read_num(base.join(format!("fan{fan}_input")))?;
        let raw = sys
            .read(base.join(format!("fan{fan}_label")))
            .unwrap_or_default()
            .to_lowercase();
        let label = match fan {
            _ if raw.contains("cpu") => "CPU",
            _ if raw.contains("gpu") => "GPU",
            _ if raw.contains("mid") => "Centrale",
            1 => "CPU",
            2 => "GPU",
            _ => "Centrale",
        };
        let curve = curve
            .as_ref()
            .filter(|c| sys.exists(c.join(format!("pwm{fan}_enable"))));
        let points: Vec<CurvePoint> = curve
            .map(|c| {
                (1..=POINTS)
                    .filter_map(|i| {
                        Some(CurvePoint {
                            temp: sys.read_num(c.join(format!("pwm{fan}_auto_point{i}_temp")))?,
                            pwm: sys.read_num(c.join(format!("pwm{fan}_auto_point{i}_pwm")))?,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(FanState {
            fan,
            label: label.to_string(),
            rpm,
            controllable: curve.is_some(),
            custom: curve.is_some_and(|c| is_custom(sys, c, fan)),
            points: if points.len() == POINTS {
                points
            } else {
                default_curve(fan)
            },
            ..Default::default()
        })
    })
    .collect()
}

fn is_custom(sys: &Sys, curve: &std::path::Path, fan: u8) -> bool {
    sys.read(curve.join(format!("pwm{fan}_enable"))).as_deref() == Some("1")
}

/// Nel driver asus-wmi `pwmN_enable=2` (e ogni scrittura del profilo termico)
/// disattiva le curve di *tutte* le ventole: prima si liberano quelle che
/// tornano automatiche, poi si scrivono le curve richieste.
fn laptop_apply(sys: &Sys, want: &[FanCurve], release: bool) -> Report {
    let mut report = Report::default();
    let Some(curve) = hwmon_by_name(sys, "asus_custom_fan_curve") else {
        if !want.is_empty() {
            report.add("ventole", Err(HwError::unsupported("curve personalizzate")));
        }
        return report;
    };
    let to_release = FANS
        .filter(|_| release)
        .filter(|fan| !want.iter().any(|w| w.fan == *fan))
        .find(|fan| is_custom(sys, &curve, *fan));
    if let Some(fan) = to_release {
        report.add(
            &format!("ventola {fan}"),
            sys.set(curve.join(format!("pwm{fan}_enable")), "2"),
        );
    }
    for w in want {
        report.add(
            &format!("curva ventola {}", w.fan),
            write_curve(sys, &curve, w),
        );
    }
    report
}

fn write_curve(sys: &Sys, curve: &std::path::Path, w: &FanCurve) -> HwResult<()> {
    let enable = curve.join(format!("pwm{}_enable", w.fan));
    if !sys.exists(&enable) {
        return Err(HwError::unsupported(format!("controllo ventola {}", w.fan)));
    }
    validate(&w.points, POINTS)?;
    for (i, p) in w.points.iter().enumerate() {
        let point = |kind: &str| curve.join(format!("pwm{}_auto_point{}_{kind}", w.fan, i + 1));
        sys.set(point("pwm"), &p.pwm.to_string())?;
        sys.set(point("temp"), &p.temp.to_string())?;
    }
    sys.set(enable, "1")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve(points: &[(u8, u8)]) -> Vec<CurvePoint> {
        points
            .iter()
            .map(|&(temp, pwm)| CurvePoint { temp, pwm })
            .collect()
    }

    #[test]
    fn defaults_are_valid() {
        for fan in FANS {
            validate(&default_curve(fan), POINTS).unwrap();
        }
    }

    #[test]
    fn rejects_unsafe_or_malformed_curves() {
        let bad: [&[(u8, u8)]; 5] = [
            &[(40, 0), (120, 0)],     // sempre ferma
            &[(40, 0), (100, 60)],    // troppo lenta a 90 °C
            &[(95, 255), (100, 255)], // parte troppo tardi
            &[(60, 100), (50, 255)],  // temperature decrescenti
            &[(50, 200), (60, 100)],  // velocità decrescenti
        ];
        for points in bad {
            assert!(validate(&curve(points), 2).is_err(), "{points:?}");
        }
        assert!(validate(&curve(&[(40, 0)]), 2).is_err());
        // Una curva tranquilla ma sicura resta permessa.
        validate(&curve(&[(50, 0), (90, 110)]), 2).unwrap();
    }

    #[test]
    fn interpolation() {
        let c = curve(&[(40, 0), (80, 100), (80, 120), (90, 200)]);
        assert_eq!(pwm_at(&c, 30), 0);
        assert_eq!(pwm_at(&c, 60), 50);
        assert_eq!(pwm_at(&c, 80), 120);
        assert_eq!(pwm_at(&c, 100), 200);
    }
}
