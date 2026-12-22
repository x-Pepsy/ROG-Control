//! Illuminazione Aura tramite hidraw.
//!
//! Due famiglie di controller USB, con protocolli diversi:
//! - tastiere dei portatili ROG/TUF (report 0x5d);
//! - schede madri desktop (report 0xEC): LED integrati e connettori RGB/ARGB.
//!
//! Entrambi espongono più interfacce HID: quella giusta è riconosciuta dal
//! report descriptor, non dall'ordine in cui compaiono.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::time::Duration;

use crate::error::{HwError, HwResult};
use crate::protocol::{AuraDevice, AuraState};
use crate::sysfs::Sys;

const ASUS: u32 = 0x0B05;
const LAPTOP_IDS: [u32; 5] = [0x1854, 0x1866, 0x1869, 0x19B6, 0x1A30];
const BOARD_IDS: [u32; 5] = [0x18F3, 0x1939, 0x19AF, 0x1AA6, 0x1BED];
const LAPTOP_REPORT: u8 = 0x5D;
const BOARD_REPORT: u8 = 0xEC;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Laptop,
    Board,
}

/// Effetti delle schede madri: (modalità ROG Control, codice del controller).
/// Quelli assenti non esistono su questi controller.
const BOARD_MODES: [(u8, u8); 8] = [
    (0, 1),  // statico
    (1, 2),  // respiro
    (12, 3), // stroboscopica
    (2, 4),  // ciclo colore
    (3, 5),  // arcobaleno
    (4, 13), // stelle: sfarfallio casuale
    (6, 11), // onda
    (11, 9), // cometa: inseguimento
];
const LAPTOP_MODES: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12];

pub fn describe(kind: Kind) -> AuraDevice {
    match kind {
        Kind::Laptop => AuraDevice {
            kind: "keyboard".to_string(),
            modes: LAPTOP_MODES.to_vec(),
        },
        Kind::Board => AuraDevice {
            kind: "motherboard".to_string(),
            modes: BOARD_MODES.iter().map(|m| m.0).collect(),
        },
    }
}

/// `true` se il report descriptor dichiara il report `id`.
fn declares_report(descriptor: &[u8], id: u8) -> bool {
    let mut i = 0;
    while let Some(&prefix) = descriptor.get(i) {
        if prefix == 0xFE {
            // Elemento lungo: il byte successivo è la dimensione dei dati.
            let size = descriptor.get(i + 1).copied().unwrap_or(0);
            i += 3 + usize::from(size);
            continue;
        }
        let size = [0, 1, 2, 4][usize::from(prefix & 0b11)];
        // 0x84: elemento globale "Report ID", qualunque sia la dimensione.
        if prefix & 0xFC == 0x84 && size > 0 && descriptor.get(i + 1) == Some(&id) {
            return true;
        }
        i += 1 + size;
    }
    false
}

fn usb_id(uevent: &str) -> Option<(u32, u32)> {
    let id = uevent.lines().find_map(|l| l.strip_prefix("HID_ID="))?;
    let mut parts = id.split(':').skip(1);
    let mut hex = || u32::from_str_radix(parts.next()?, 16).ok();
    Some((hex()?, hex()?))
}

pub fn find(sys: &Sys) -> Option<(Kind, PathBuf)> {
    let mut fallback = None;
    for entry in sys.list("/sys/class/hidraw") {
        let Some((ASUS, product)) = sys
            .read(entry.join("device/uevent"))
            .as_deref()
            .and_then(usb_id)
        else {
            continue;
        };
        let (kind, report) = if LAPTOP_IDS.contains(&product) {
            (Kind::Laptop, LAPTOP_REPORT)
        } else if BOARD_IDS.contains(&product) {
            (Kind::Board, BOARD_REPORT)
        } else {
            continue;
        };
        let Some(name) = entry.file_name() else {
            continue;
        };
        let device = PathBuf::from("/dev").join(name);
        let descriptor = std::fs::read(sys.path(entry.join("device/report_descriptor")));
        if descriptor.is_ok_and(|d| declares_report(&d, report)) {
            return Some((kind, device));
        }
        // Le tastiere accettano i comandi anche dove il report non è
        // dichiarato; sulle schede madri non si scrive alla cieca.
        if kind == Kind::Laptop && fallback.is_none() {
            fallback = Some((kind, device));
        }
    }
    fallback
}

/// Canale verso il controller, sostituibile nei test.
trait Hid {
    fn send(&mut self, packet: &[u8]) -> HwResult<()>;
    /// Prossima risposta, o `None` se non arriva in tempo.
    fn receive(&mut self) -> Option<Vec<u8>>;
    fn pause(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
}

struct HidFile {
    file: File,
    path: PathBuf,
}

impl HidFile {
    fn open(sys: &Sys, path: PathBuf) -> HwResult<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(sys.path(&path))
            .map_err(|e| HwError::io(&path, e))?;
        Ok(Self { file, path })
    }
}

impl Hid for HidFile {
    fn send(&mut self, packet: &[u8]) -> HwResult<()> {
        self.file
            .write_all(packet)
            .map_err(|e| HwError::io(&self.path, e))
    }

    fn receive(&mut self) -> Option<Vec<u8>> {
        let mut poll = libc::pollfd {
            fd: self.file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: una sola struct valida per la durata della chiamata.
        if unsafe { libc::poll(&mut poll, 1, 200) } <= 0 {
            return None;
        }
        let mut buffer = vec![0; 65];
        let n = self.file.read(&mut buffer).ok()?;
        buffer.truncate(n);
        Some(buffer)
    }
}

pub fn validate(cfg: &AuraState) -> HwResult<()> {
    let bad =
        |what: &str, value: u8| Err(HwError::invalid(format!("{what} Aura non valida: {value}")));
    if !LAPTOP_MODES.contains(&cfg.mode) {
        return bad("modalità", cfg.mode);
    }
    if cfg.speed > 2 {
        return bad("velocità", cfg.speed);
    }
    if cfg.direction > 3 {
        return bad("direzione", cfg.direction);
    }
    Ok(())
}

/// Applica l'effetto scelto dall'utente.
pub fn apply(sys: &Sys, cfg: &AuraState) -> HwResult<()> {
    validate(cfg)?;
    let (kind, path) = find(sys).ok_or_else(|| HwError::unsupported("illuminazione Aura"))?;
    let mut hid = HidFile::open(sys, path)?;
    match kind {
        Kind::Laptop => apply_laptop(&mut hid, cfg),
        Kind::Board => apply_board(&mut hid, cfg),
    }
}

/// Ripristina l'effetto dopo l'avvio o il risveglio. Le schede madri lo
/// conservano nella propria memoria: riscriverlo la consumerebbe inutilmente.
pub fn restore(sys: &Sys, cfg: &AuraState) -> HwResult<()> {
    match find(sys) {
        Some((Kind::Board, _)) => Ok(()),
        _ => apply(sys, cfg),
    }
}

/// Effetto globale. Struttura del pacchetto documentata da asusctl:
/// `5d b3 zona modalità r g b velocità direzione 0 r2 g2 b2`.
fn apply_laptop(hid: &mut dyn Hid, cfg: &AuraState) -> HwResult<()> {
    let mut effect = [0u8; 64];
    effect[..2].copy_from_slice(&[LAPTOP_REPORT, 0xB3]);
    effect[3] = cfg.mode;
    effect[4..7].copy_from_slice(&cfg.colour1);
    effect[7] = match cfg.speed {
        0 => 0xE1,
        2 => 0xF5,
        _ => 0xEB,
    };
    effect[8] = cfg.direction;
    effect[10..13].copy_from_slice(&cfg.colour2);
    hid.send(&effect)?;
    for command in [0xB5, 0xB4] {
        // Conferma e applicazione.
        hid.pause(Duration::from_millis(10));
        let mut packet = [0u8; 64];
        packet[..2].copy_from_slice(&[LAPTOP_REPORT, command]);
        hid.send(&packet)?;
    }
    Ok(())
}

fn board_send(hid: &mut dyn Hid, bytes: &[u8]) -> HwResult<()> {
    let mut packet = [0u8; 65];
    packet[0] = BOARD_REPORT;
    packet[1..=bytes.len()].copy_from_slice(bytes);
    hid.send(&packet)?;
    hid.pause(Duration::from_millis(5));
    Ok(())
}

/// Invia una richiesta e attende la risposta di tipo `kind`, scartando
/// eventuali pacchetti rimasti in coda.
fn board_query(hid: &mut dyn Hid, request: u8, kind: u8) -> HwResult<Vec<u8>> {
    board_send(hid, &[request])?;
    for _ in 0..8 {
        match hid.receive() {
            Some(r) if r.len() >= 6 && r[0] == BOARD_REPORT && r[1] == kind => return Ok(r),
            Some(_) => {}
            None => break,
        }
    }
    Err(HwError::failed("il controller Aura non risponde"))
}

/// Canali di effetto e numero di LED/connettori colorabili.
struct BoardLayout {
    channels: Vec<u8>,
    slots: u8,
}

fn board_layout(hid: &mut dyn Hid) -> HwResult<BoardLayout> {
    // La versione serve solo a scegliere la numerazione di ripiego.
    let firmware = board_query(hid, 0x82, 0x02).unwrap_or_default();
    let config = board_query(hid, 0xB0, 0x30)?;
    let table = |i: usize| config.get(4 + i).copied().unwrap_or(0);
    let (argb, fixed) = (table(0x02).min(8), table(0x1B));

    let mut channels = reported_channels(hid)?;
    if channels.is_empty() {
        // Firmware che non descrivono i canali: numerazione fissa.
        let firmware = String::from_utf8_lossy(firmware.get(2..).unwrap_or_default());
        let argb_first = firmware.starts_with("AULA3-AR32");
        if fixed > 0 {
            channels.push(if argb_first { argb } else { 0 });
        }
        let first = u8::from(!argb_first);
        channels.extend((0..argb).map(|i| first + i));
    }
    if channels.is_empty() {
        return Err(HwError::unsupported("LED della scheda madre"));
    }
    // Nel pacchetto dei colori entrano al massimo 16 posizioni (maschera).
    Ok(BoardLayout {
        channels,
        slots: fixed.saturating_add(argb).min(16),
    })
}

/// Canali descritti dal controller. La lista termina con un canale di tipo 0
/// o senza risposta.
fn reported_channels(hid: &mut dyn Hid) -> HwResult<Vec<u8>> {
    let mut channels = Vec::new();
    for channel in 0..16 {
        board_send(hid, &[0x31, channel])?;
        match board_query(hid, 0xB1, 0x31) {
            Ok(r) if r[2] == channel && r[3] != 0 => channels.push(channel),
            _ => break,
        }
    }
    Ok(channels)
}

fn apply_board(hid: &mut dyn Hid, cfg: &AuraState) -> HwResult<()> {
    let Some(&(_, mode)) = BOARD_MODES.iter().find(|(m, _)| *m == cfg.mode) else {
        return Err(HwError::invalid(
            "questo effetto non è disponibile sul controller della scheda madre",
        ));
    };
    let layout = board_layout(hid)?;
    // Gli effetti gestiti dal controller usano il protocollo di prima
    // generazione; i firmware che conoscono solo quello ignorano il comando.
    board_send(hid, &[0x52, 0x53, 0x00, 0x01])?;
    hid.pause(Duration::from_millis(50));
    for channel in layout.channels {
        board_send(hid, &[0x35, channel, 0, 0, mode])?;
    }
    // Stesso colore per tutti i LED: maschera delle posizioni e poi RGB.
    let mask = ((1u32 << layout.slots) - 1) as u16;
    let [high, low] = mask.to_be_bytes();
    let mut colour = vec![0x36, high, low, 0];
    for _ in 0..layout.slots {
        colour.extend_from_slice(&cfg.colour1);
    }
    board_send(hid, &colour)?;
    // Salva nella memoria del controller: sopravvive allo spegnimento.
    board_send(hid, &[0x3F, 0x55])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sysfs::TempRoot;

    #[derive(Default)]
    struct FakeHid {
        sent: Vec<Vec<u8>>,
        replies: std::collections::VecDeque<Vec<u8>>,
        firmware: &'static str,
        leds: u8,
        headers: u8,
        silent: bool,
        /// Canali che il firmware sa descrivere.
        described: u8,
        selected: u8,
    }

    impl Hid for FakeHid {
        fn send(&mut self, packet: &[u8]) -> HwResult<()> {
            self.sent.push(packet.to_vec());
            let mut reply = vec![0u8; 65];
            reply[0] = 0xEC;
            match packet[1] {
                _ if self.silent => return Ok(()),
                0x82 => {
                    reply[1] = 0x02;
                    reply[2..2 + self.firmware.len()].copy_from_slice(self.firmware.as_bytes());
                }
                0xB0 => {
                    reply[1] = 0x30;
                    reply[4 + 0x02] = self.headers;
                    reply[4 + 0x1B] = self.leds;
                }
                0x31 => {
                    self.selected = packet[2];
                    return Ok(());
                }
                0xB1 if self.described > 0 => {
                    reply[1] = 0x31;
                    reply[2] = self.selected;
                    reply[3] = if self.selected < self.described {
                        0x10
                    } else {
                        0
                    };
                }
                _ => return Ok(()),
            }
            self.replies.push_back(reply);
            Ok(())
        }
        fn receive(&mut self) -> Option<Vec<u8>> {
            self.replies.pop_front()
        }
        fn pause(&mut self, _: Duration) {}
    }

    fn red(mode: u8) -> AuraState {
        AuraState {
            mode,
            colour1: [255, 0, 10],
            ..Default::default()
        }
    }

    fn device(r: &TempRoot, n: u8, product: &str, descriptor: &[u8]) {
        let dir = format!("/sys/class/hidraw/hidraw{n}/device");
        r.put(
            &format!("{dir}/uevent"),
            &format!("DRIVER=hid-generic\nHID_ID=0003:00000B05:0000{product}\n"),
        );
        let path = r
            .path()
            .join(dir.trim_start_matches('/'))
            .join("report_descriptor");
        std::fs::write(path, descriptor).unwrap();
    }

    #[test]
    fn report_ids_are_parsed_not_searched() {
        // Il primo 0x5d è un dato di un altro elemento, il secondo è l'ID.
        assert!(!declares_report(&[0x26, 0x85, 0x5D, 0xC0], 0x5D));
        assert!(declares_report(
            &[0x06, 0x31, 0xFF, 0x09, 0x76, 0x85, 0x5D, 0xC0],
            0x5D
        ));
        assert!(!declares_report(&[0x85], 0x5D));
    }

    #[test]
    fn picks_the_interface_with_the_right_report() {
        let r = TempRoot::new();
        device(&r, 0, "19B6", &[0x05, 0x01, 0x85, 0x01]);
        device(&r, 1, "19B6", &[0x06, 0x31, 0xFF, 0x85, 0x5D]);
        let sys = Sys::new(r.path());
        assert_eq!(find(&sys), Some((Kind::Laptop, "/dev/hidraw1".into())));
    }

    #[test]
    fn never_writes_blindly_to_a_motherboard() {
        let r = TempRoot::new();
        device(&r, 0, "19AF", &[0x05, 0x01, 0x85, 0x01]);
        device(&r, 1, "1234", &[0x85, 0xEC]);
        let sys = Sys::new(r.path());
        assert_eq!(find(&sys), None);
        device(&r, 2, "19AF", &[0x06, 0x72, 0xFF, 0x85, 0xEC]);
        assert_eq!(find(&sys), Some((Kind::Board, "/dev/hidraw2".into())));
    }

    #[test]
    fn laptop_packets() {
        let mut hid = FakeHid::default();
        apply_laptop(&mut hid, &red(3)).unwrap();
        assert!(hid.sent.iter().all(|p| p.len() == 64));
        assert_eq!(
            hid.sent[0][..13],
            [0x5D, 0xB3, 0, 3, 255, 0, 10, 0xEB, 0, 0, 0, 0, 255]
        );
        assert_eq!(hid.sent[1][..2], [0x5D, 0xB5]);
        assert_eq!(hid.sent[2][..2], [0x5D, 0xB4]);
    }

    fn effects(hid: &FakeHid) -> Vec<(u8, u8)> {
        let effect = |p: &&Vec<u8>| p[1] == 0x35;
        hid.sent
            .iter()
            .filter(effect)
            .map(|p| (p[2], p[5]))
            .collect()
    }

    #[test]
    fn motherboard_packets() {
        let mut hid = FakeHid {
            firmware: "AULA3-AR42-0207",
            leds: 3,
            headers: 2,
            ..Default::default()
        };
        apply_board(&mut hid, &red(0)).unwrap();
        assert!(hid.sent.iter().all(|p| p.len() == 65 && p[0] == 0xEC));
        assert_eq!(effects(&hid), [(0, 1), (1, 1), (2, 1)]);
        let colour = hid.sent.iter().find(|p| p[1] == 0x36).unwrap();
        assert_eq!(colour[2..5], [0, 0b11111, 0]);
        assert_eq!(colour[5..20], [255, 0, 10].repeat(5));
        assert_eq!(colour[20..], [0; 45]);
        assert_eq!(hid.sent.last().unwrap()[1..3], [0x3F, 0x55]);
    }

    #[test]
    fn ar32_firmware_numbers_the_headers_first() {
        let mut hid = FakeHid {
            firmware: "AULA3-AR32-0213",
            leds: 1,
            headers: 3,
            ..Default::default()
        };
        apply_board(&mut hid, &red(2)).unwrap();
        assert_eq!(effects(&hid), [(3, 4), (0, 4), (1, 4), (2, 4)]);
    }

    #[test]
    fn channels_described_by_the_firmware_win() {
        let mut hid = FakeHid {
            firmware: "AULA3-AR32-0304",
            leds: 5,
            headers: 3,
            described: 6,
            ..Default::default()
        };
        apply_board(&mut hid, &red(0)).unwrap();
        let channels: Vec<u8> = effects(&hid).iter().map(|e| e.0).collect();
        assert_eq!(channels, [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn motherboard_errors_write_nothing() {
        let mut hid = FakeHid {
            firmware: "X",
            leds: 1,
            ..Default::default()
        };
        assert!(apply_board(&mut hid, &red(8)).is_err());
        assert!(hid.sent.is_empty());
        let mut hid = FakeHid {
            silent: true,
            ..Default::default()
        };
        assert!(apply_board(&mut hid, &red(0)).is_err());
        assert_eq!(hid.sent.len(), 2, "solo le richieste iniziali");
    }
}
