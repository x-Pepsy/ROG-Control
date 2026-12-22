//! Illuminazione Aura.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use crate::error::{HwError, HwResult};
use crate::protocol::AuraState;
use crate::sysfs::Sys;

/// Cerca l'hidraw del controller RGB della tastiera (0b05:19b6).
pub fn find_hidraw(sys: &Sys) -> Option<PathBuf> {
    for entry in sys.list("/sys/class/hidraw") {
        let Some(name) = entry.file_name() else {
            continue;
        };
        let Some(text) = sys.read(entry.join("device/uevent")) else {
            continue;
        };
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("HID_ID=") {
                let parts: Vec<&str> = rest.split(':').collect();
                if parts.len() == 3 {
                    let vid = u32::from_str_radix(parts[1], 16).unwrap_or(0);
                    let pid = u32::from_str_radix(parts[2], 16).unwrap_or(0);
                    if vid == 0x0B05 && pid == 0x19B6 {
                        return Some(PathBuf::from("/dev").join(name));
                    }
                }
            }
        }
    }
    None
}

fn write_padded(f: &mut File, data: &[u8]) -> HwResult<()> {
    // Il controller si aspetta report da 64 byte: i pacchetti Aura sono 17 byte.
    let mut buf = [0u8; 64];
    let len = data.len().min(64);
    buf[..len].copy_from_slice(&data[..len]);
    f.write_all(&buf).map_err(|e| HwError::io("hidraw", e))
}

/// Effetto Aura globale. La struttura del pacchetto è quella usata da asusctl:
/// [0x5d, 0xb3, zone, mode, r, g, b, speed, direction, 0, r2, g2, b2, ...]
pub fn apply_aura(sys: &Sys, cfg: &AuraState) -> HwResult<()> {
    let path = find_hidraw(sys).ok_or_else(|| HwError::unsupported("illuminazione Aura"))?;
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(sys.path(&path))
        .map_err(|e| HwError::io(&path, e))?;

    let mut effect = [0u8; 17];
    effect[0] = 0x5d;
    effect[1] = 0xb3;
    effect[2] = 0; // globale
    effect[3] = cfg.mode;
    effect[4..7].copy_from_slice(&cfg.colour1);
    effect[7] = speed_byte(cfg.speed);
    effect[8] = cfg.direction;
    effect[10..13].copy_from_slice(&cfg.colour2);

    write_padded(&mut f, &effect)?;
    std::thread::sleep(Duration::from_millis(10));
    write_padded(&mut f, &[0x5d, 0xb5])?; // set
    std::thread::sleep(Duration::from_millis(10));
    write_padded(&mut f, &[0x5d, 0xb4])?; // apply
    Ok(())
}

fn speed_byte(speed: u8) -> u8 {
    match speed {
        0 => 0xe1,
        2 => 0xf5,
        _ => 0xeb,
    }
}

pub fn validate(cfg: &AuraState) -> HwResult<()> {
    if cfg.mode > 12 || cfg.mode == 9 {
        return Err(HwError::invalid(format!(
            "modalità Aura non valida: {}",
            cfg.mode
        )));
    }
    if cfg.speed > 2 {
        return Err(HwError::invalid(format!(
            "velocità Aura non valida: {}",
            cfg.speed
        )));
    }
    if cfg.direction > 3 {
        return Err(HwError::invalid(format!(
            "direzione Aura non valida: {}",
            cfg.direction
        )));
    }
    Ok(())
}
