//! Testi mostrati all'utente e formattazione dei numeri.

use gpui_kit::SharedString;
use gpui_kit::assets::IconName;
use rog_control::protocol::{NvLimits, PptLimits};

/// Voce di una scelta tra poche alternative.
pub struct Choice {
    pub id: &'static str,
    pub title: &'static str,
    pub detail: &'static str,
    pub icon: IconName,
}

pub const MODES: [Choice; 5] = [
    Choice {
        id: "windows",
        title: "Automatica",
        detail: "Decide il sistema",
        icon: IconName::AppWindow,
    },
    Choice {
        id: "silent",
        title: "Silenziosa",
        detail: "Meno rumore",
        icon: IconName::Leaf,
    },
    Choice {
        id: "performance",
        title: "Prestazioni",
        detail: "Equilibrata",
        icon: IconName::CircleGauge,
    },
    Choice {
        id: "turbo",
        title: "Turbo",
        detail: "Massima potenza",
        icon: IconName::Rocket,
    },
    Choice {
        id: "manual",
        title: "Manuale",
        detail: "Curve e limiti tuoi",
        icon: IconName::SlidersVertical,
    },
];

pub const GPU_MODES: [Choice; 4] = [
    Choice {
        id: "eco",
        title: "Eco",
        detail: "Solo grafica integrata",
        icon: IconName::Leaf,
    },
    Choice {
        id: "optimized",
        title: "Ottimizzata",
        detail: "Dedicata spenta a riposo",
        icon: IconName::Moon,
    },
    Choice {
        id: "standard",
        title: "Standard",
        detail: "Decide il sistema",
        icon: IconName::Layers,
    },
    Choice {
        id: "ultimate",
        title: "Ultimate",
        detail: "Solo scheda dedicata",
        icon: IconName::CircuitBoard,
    },
];

pub fn gpu_mode(id: &str) -> &'static str {
    let mode = GPU_MODES.iter().find(|mode| mode.id == id);
    mode.map_or("Standard", |mode| mode.title)
}

pub fn keyboard_level(level: i32) -> String {
    match level {
        0 => "Spenta".into(),
        level => format!("Livello {level}"),
    }
}

pub fn battery_status(status: &str) -> SharedString {
    match status.trim().to_lowercase().as_str() {
        "charging" => "In carica".into(),
        "discharging" => "In uso".into(),
        "full" => "Carica".into(),
        "not charging" => "Carica in pausa".into(),
        _ => "Stato sconosciuto".into(),
    }
}

/// Ordine in cui si mostrano gli effetti, dai più comuni.
pub const AURA_ORDER: [u8; 12] = [0, 1, 2, 3, 6, 4, 5, 8, 11, 7, 10, 12];

pub fn aura_mode(mode: u8) -> &'static str {
    match mode {
        0 => "Statico",
        1 => "Respiro",
        2 => "Ciclo colore",
        3 => "Arcobaleno",
        4 => "Stelle",
        5 => "Pioggia",
        6 => "Onda",
        7 => "Laser",
        8 => "Reattivo",
        10 => "Flash",
        11 => "Cometa",
        12 => "Stroboscopio",
        _ => "Personalizzato",
    }
}

pub fn ppt(limits: Option<PptLimits>) -> String {
    limits.map_or_else(
        || "Automatica".into(),
        |p| format!("{} / {} / {} W", p.spl, p.sppt, p.fppt),
    )
}

pub fn nv(limits: Option<NvLimits>) -> String {
    limits.map_or_else(
        || "Automatica".into(),
        |n| format!("{} °C, boost {} W", n.temp_target, n.dynamic_boost),
    )
}

/// Numero con virgola decimale e punto per le migliaia.
pub fn number(value: f32, decimals: usize) -> String {
    let text = format!("{:.*}", decimals, value.abs());
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let mut out = String::new();
    for (i, digit) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(digit);
    }
    if !fraction.is_empty() {
        out.push(',');
        out.push_str(fraction);
    }
    if value < 0. && out.chars().any(|c| ('1'..='9').contains(&c)) {
        out.insert(0, '-');
    }
    out
}

pub fn uptime(secs: u64) -> String {
    let (days, hours, minutes) = (secs / 86400, secs / 3600 % 24, secs / 60 % 60);
    match (days, hours) {
        (0, 0) => format!("{minutes} min"),
        (0, _) => format!("{hours} h {minutes} min"),
        _ => format!("{days} g {hours} h"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_follow_italian_conventions() {
        assert_eq!(number(2300., 0), "2.300");
        assert_eq!(number(1234567.8, 1), "1.234.567,8");
        assert_eq!(number(999.4, 0), "999");
        assert_eq!(number(4.856, 2), "4,86");
        assert_eq!(number(-12.5, 1), "-12,5");
        assert_eq!(number(-0.01, 1), "0,0");
    }

    #[test]
    fn uptime_shows_two_units() {
        assert_eq!(uptime(59 * 60), "59 min");
        assert_eq!(uptime(5 * 3600 + 120), "5 h 2 min");
        assert_eq!(uptime(3 * 86400 + 4 * 3600), "3 g 4 h");
    }
}
