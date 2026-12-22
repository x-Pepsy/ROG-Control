//! Regole delle curve delle ventole, usate dal demone e dall'interfaccia.

use crate::error::{HwError, HwResult};
use crate::protocol::CurvePoint;

/// Punti delle curve sulle schede madri desktop.
pub const BOARD_POINTS: usize = 4;
/// Da quale connettore dipenda una pompa non è rilevabile: sulle schede madri
/// nessuna curva può scendere sotto questa velocità.
pub const BOARD_MIN_PERCENT: u32 = 20;

/// Regole complete per una scheda madre desktop.
pub fn validate_board(points: &[CurvePoint]) -> HwResult<()> {
    validate(points, BOARD_POINTS)?;
    if (points.iter()).any(|p| u32::from(p.pwm) * 100 < BOARD_MIN_PERCENT * 255) {
        return Err(HwError::invalid(format!(
            "velocità minima {BOARD_MIN_PERCENT}%: il connettore potrebbe alimentare una pompa"
        )));
    }
    Ok(())
}

/// PWM prodotto dalla curva a una temperatura, interpolando tra i punti.
/// Sotto il primo punto si assume ventola ferma: è il caso peggiore.
pub fn pwm_at(points: &[CurvePoint], temp: u8) -> u32 {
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
pub const SAFETY: [(u8, u32); 2] = [(80, 20), (90, 40)];

pub fn validate(points: &[CurvePoint], expected: usize) -> HwResult<()> {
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
