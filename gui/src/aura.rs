//! Effetti Aura: impostazioni usate da ciascuno e colori dell'anteprima.

use std::f32::consts::TAU;

use rog_control::protocol::{AuraDevice, AuraState};

pub type Rgb = [u8; 3];

/// Impostazioni che cambiano davvero un effetto.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Uses {
    pub colours: u8,
    pub speed: bool,
    pub direction: bool,
}

pub fn uses(device: &AuraDevice, mode: u8) -> Uses {
    let keyboard = device.kind == "keyboard";
    let colours = match mode {
        2 | 3 | 5 => 0,
        // Onda: sulle schede madri i colori li sceglie il controller.
        6 if !keyboard => 0,
        1 | 4 if keyboard => 2,
        _ => 1,
    };
    Uses {
        colours,
        speed: keyboard && matches!(mode, 1..=8),
        direction: keyboard && mode == 3,
    }
}

pub fn hex(c: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

fn scale(c: Rgb, light: f32) -> Rgb {
    c.map(|v| (f32::from(v) * light.clamp(0., 1.)) as u8)
}

/// Colore dell'arcobaleno; `turn` in giri.
pub fn rainbow(turn: f32) -> Rgb {
    [0., 1. / 3., 2. / 3.].map(|shift| {
        let wave = 0.5 + 0.5 * (TAU * (turn - shift)).cos();
        (wave * 255.) as u8
    })
}

/// Numero ripetibile tra 0 e 1.
fn noise(seed: u32) -> f32 {
    let mut x = seed.wrapping_add(1).wrapping_mul(0x9E37_79B9);
    x ^= x >> 15;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    (x % 10_000) as f32 / 10_000.
}

/// Un LED dell'anteprima: posizione da 0 a 1 e numero d'ordine.
#[derive(Clone, Copy)]
pub struct Led {
    pub x: f32,
    pub y: f32,
    pub index: u32,
}

/// Colore indicativo di un LED dopo `secs` secondi.
pub fn colour(effect: &AuraState, uses: Uses, led: Led, secs: f32) -> Rgb {
    let rate = match (uses.speed, effect.speed) {
        (true, 0) => 0.5,
        (true, 2) => 2.,
        _ => 1.,
    };
    let t = secs * rate;
    let first = effect.colour1;
    let pulse = |turn: f32| 0.5 - 0.5 * (TAU * turn).cos();
    let Led { x, y, index } = led;
    match effect.mode {
        0 => first,
        1 => {
            let turn = t / 3.;
            let second = uses.colours == 2 && turn as u32 % 2 == 1;
            scale(if second { effect.colour2 } else { first }, pulse(turn))
        }
        2 => rainbow(t / 8.),
        3 => {
            let along = match effect.direction {
                1 => x,
                2 => y / 2.,
                3 => -y / 2.,
                _ => -x,
            };
            rainbow(along + t / 4.)
        }
        4 => {
            let turn = t / 2. + noise(index) * 7.;
            let round = turn as u32;
            let second = uses.colours == 2 && noise(index ^ (round << 9)) > 0.5;
            let lit = noise(index.wrapping_add(round << 11)) > 0.6;
            let light = if lit { pulse(turn) } else { 0. };
            scale(if second { effect.colour2 } else { first }, 0.05 + light)
        }
        5 => {
            let column = (x * 15.) as u32;
            let turn = t / 2. + noise(column) * 5.;
            let distance = (turn.fract() * 1.6 - y).rem_euclid(1.6);
            scale(
                rainbow(noise(column ^ ((turn as u32) << 8))),
                1. - distance * 2.,
            )
        }
        6 if uses.colours == 0 => rainbow(t / 4. - x),
        6 => scale(first, pulse(t / 2. - x).powi(2)),
        7 => {
            let spread = (t / 1.5).fract();
            scale(first, 1. - ((x - 0.5).abs() * 2. - spread).abs() * 4.)
        }
        8 => {
            let round = (t / 1.5) as u32;
            let (cx, cy) = (noise(round), noise(round ^ 0xA5));
            let distance = (x - cx).hypot((y - cy) * 0.4);
            let ring = (t / 1.5).fract();
            scale(first, (1. - (distance - ring).abs() * 7.) * (1.2 - ring))
        }
        10 => scale(first, pulse(t).powi(3)),
        11 => {
            let tail = ((t / 2.).fract() * 1.4 - x).rem_euclid(1.4);
            scale(first, 1. - tail * 2.5)
        }
        _ if (t * 3.).fract() < 0.4 => first,
        _ => scale(first, 0.04),
    }
}

/// Tasti di una tastiera da portatile: x, y, larghezza e altezza tra 0 e 1.
pub fn keyboard() -> Vec<[f32; 4]> {
    let one = |n: usize| vec![1f32; n];
    let rows = [
        one(15),
        [one(13), vec![2.]].concat(),
        [vec![1.5], one(12), vec![1.5]].concat(),
        [vec![1.75], one(11), vec![2.25]].concat(),
        [vec![2.25], one(10), vec![2.75]].concat(),
        vec![1.25, 1.25, 1.25, 6.25, 1.25, 1.25, 1.25, 1.25],
    ];
    let mut keys = Vec::new();
    for (line, row) in rows.iter().enumerate() {
        let mut x = 0.;
        for width in row {
            keys.push([x / 15., line as f32 / 6., width / 15., 1. / 6.]);
            x += width;
        }
    }
    keys
}

/// Strisce di LED, per le schede madri.
pub fn strips() -> Vec<[f32; 4]> {
    let (rows, columns) = (3, 32);
    (0..rows * columns)
        .map(|i| {
            let (x, y) = ((i % columns) as f32, (i / columns) as f32);
            let (w, h) = (1. / columns as f32, 1. / rows as f32);
            [x * w, y * h, w, h]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(kind: &str) -> AuraDevice {
        AuraDevice {
            kind: kind.into(),
            modes: Vec::new(),
        }
    }

    #[test]
    fn boards_only_take_one_colour() {
        for mode in 0..=12 {
            let uses = uses(&device("motherboard"), mode);
            assert!(uses.colours <= 1 && !uses.speed && !uses.direction);
        }
        assert_eq!(uses(&device("keyboard"), 1).colours, 2);
        assert!(uses(&device("keyboard"), 3).direction);
    }

    #[test]
    fn every_animated_effect_moves() {
        let keyboard = device("keyboard");
        for mode in [1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12] {
            let effect = AuraState {
                mode,
                ..AuraState::default()
            };
            let frame = |secs: f32| -> Vec<Rgb> {
                (self::keyboard().iter().enumerate())
                    .map(|(i, k)| {
                        let led = Led {
                            x: k[0],
                            y: k[1],
                            index: i as u32,
                        };
                        colour(&effect, uses(&keyboard, mode), led, secs)
                    })
                    .collect()
            };
            let first = frame(0.1);
            let moves = [0.5, 0.75, 1.1].iter().any(|t| frame(*t) != first);
            assert!(moves, "effetto {mode}");
        }
    }

    #[test]
    fn keys_fill_the_keyboard() {
        for key in keyboard() {
            assert!(key[0] + key[2] <= 1.001, "{key:?}");
        }
        let last = *keyboard().last().unwrap();
        assert!((last[0] + last[2] - 1.).abs() < 0.001);
    }
}
