use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::device;
use crate::nvml;
use crate::protocol::*;
use crate::sysfs::Sys;

const KBD_LED: &str = "/sys/class/leds/asus::kbd_backlight";
const FW_ATTRS: &str = "/sys/class/firmware-attributes/asus-armoury/attributes";
const WMI: &str = "/sys/devices/platform/asus-nb-wmi";
const BAT: &str = "/sys/class/power_supply/BAT0";
const AC: &str = "/sys/class/power_supply/ADP0/online";
const CPU_BOOST: &str = "/sys/devices/system/cpu/cpufreq/boost";

pub type HwResult<T> = Result<T, String>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonConfig {
    #[serde(default)]
    pub operating_mode: String,
    #[serde(default)]
    pub gpu_mode: String,
    #[serde(default)]
    pub manual_enabled: bool,
    #[serde(default)]
    pub manual_ac: ManualProfile,
    #[serde(default)]
    pub manual_battery: ManualProfile,
    /// Limite di ricarica persistente (0 = non impostato).
    #[serde(default)]
    pub charge_limit: u8,
    #[serde(default = "default_nv_temp")]
    pub nv_temp_target: u8,
    #[serde(default = "default_nv_boost")]
    pub nv_dynamic_boost: u8,
    #[serde(default)]
    pub gpu_base_offset: i32,
    #[serde(default)]
    pub gpu_memory_offset: i32,
    /// Valori PPT personalizzati (None = mai impostati).
    #[serde(default)]
    pub ppt_spl: Option<u8>,
    #[serde(default)]
    pub ppt_sppt: Option<u8>,
    #[serde(default)]
    pub ppt_fppt: Option<u8>,
    /// Curve ventole della pagina Ventole.
    #[serde(default)]
    pub fan_cpu: Option<Vec<CurvePoint>>,
    #[serde(default)]
    pub fan_gpu: Option<Vec<CurvePoint>>,
    #[serde(default)]
    pub fan_cpu_enabled: Option<bool>,
    #[serde(default)]
    pub fan_gpu_enabled: Option<bool>,
    /// Altre impostazioni salvate dalla UI.
    #[serde(default)]
    pub kbd_brightness: Option<u8>,
    #[serde(default)]
    pub display_brightness: Option<u32>,
    #[serde(default)]
    pub cpu_boost: Option<bool>,
    #[serde(default)]
    pub panel_overdrive: Option<bool>,
    #[serde(default)]
    pub boot_sound: Option<bool>,
}

fn default_nv_temp() -> u8 {
    75
}

fn default_nv_boost() -> u8 {
    5
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            operating_mode: String::new(),
            gpu_mode: String::new(),
            manual_enabled: false,
            manual_ac: ManualProfile::default(),
            manual_battery: ManualProfile::default(),
            charge_limit: 0,
            nv_temp_target: default_nv_temp(),
            nv_dynamic_boost: default_nv_boost(),
            gpu_base_offset: 0,
            gpu_memory_offset: 0,
            ppt_spl: None,
            ppt_sppt: None,
            ppt_fppt: None,
            fan_cpu: None,
            fan_gpu: None,
            fan_cpu_enabled: None,
            fan_gpu_enabled: None,
            kbd_brightness: None,
            display_brightness: None,
            cpu_boost: None,
            panel_overdrive: None,
            boot_sound: None,
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn err(path: &str, e: std::io::Error) -> String {
    format!("{path}: {e}")
}

fn write_str(sys: &Sys, path: impl AsRef<Path>, value: &str) -> HwResult<()> {
    let p = path.as_ref();
    sys.write(p, value)
        .map_err(|e| err(&p.display().to_string(), e))
}

fn hwmon_by_name(sys: &Sys, name: &str) -> Option<PathBuf> {
    sys.list("/sys/class/hwmon")
        .into_iter()
        .find(|path| sys.read(path.join("name")).as_deref() == Some(name))
}

fn fw_attr(sys: &Sys, name: &str) -> Option<String> {
    sys.read(format!("{FW_ATTRS}/{name}/current_value"))
}

fn fw_attr_available(sys: &Sys, name: &str) -> bool {
    fw_attr(sys, name).is_some()
}

fn set_fw_attr(sys: &Sys, name: &str, value: &str) -> HwResult<()> {
    write_str(sys, format!("{FW_ATTRS}/{name}/current_value"), value)
}

fn ac_online(sys: &Sys) -> bool {
    sys.read(AC).as_deref() == Some("1")
}

fn source_name(sys: &Sys) -> &'static str {
    if ac_online(sys) {
        "ac"
    } else {
        "battery"
    }
}

/// Cerca l'hidraw del controller RGB della tastiera (0b05:19b6).
fn find_hidraw(sys: &Sys) -> Option<PathBuf> {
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
    f.write_all(&buf)
        .map_err(|e| format!("scrittura hidraw: {e}"))
}

/// Effetto Aura globale. La struttura del pacchetto è quella usata da asusctl:
/// [0x5d, 0xb3, zone, mode, r, g, b, speed, direction, 0, r2, g2, b2, ...]
fn apply_aura(sys: &Sys, cfg: &AuraState) -> HwResult<()> {
    let path = find_hidraw(sys)
        .ok_or_else(|| "controller RGB non trovato (hidraw 0b05:19b6 assente)".to_string())?;
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(sys.path(&path))
        .map_err(|e| err(&path.display().to_string(), e))?;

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

fn save_aura(sys: &Sys, cfg: &AuraState) {
    if let Some(dir) = sys.path(AURA_STATE_PATH).parent() {
        let _ = fs::create_dir_all(dir);
    }
    match serde_json::to_string_pretty(cfg) {
        Ok(json) => {
            if let Err(e) = fs::write(sys.path(AURA_STATE_PATH), json) {
                eprintln!("impossibile salvare lo stato Aura: {e}");
            }
        }
        Err(e) => eprintln!("serializzazione Aura fallita: {e}"),
    }
}

fn load_aura(sys: &Sys) -> AuraState {
    sys.read(AURA_STATE_PATH)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_config(sys: &Sys, cfg: &DaemonConfig) -> HwResult<()> {
    let path = sys.path(CONFIG_PATH);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| err(&dir.display().to_string(), e))?;
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|e| err(&tmp.display().to_string(), e))?;
    fs::rename(&tmp, &path).map_err(|e| err(CONFIG_PATH, e))
}

fn mode_from_profile(profile: &str) -> String {
    match profile.trim().to_lowercase().as_str() {
        "quiet" => "silent",
        "performance" => "turbo",
        _ => "windows",
    }
    .to_string()
}

/// Profilo ACPI da scrivere per la modalità operativa salvata.
fn profile_for_mode(mode: &str) -> Option<&'static str> {
    if mode.is_empty() {
        return None;
    }
    Some(match mode {
        "silent" => "quiet",
        "turbo" => "performance",
        "manual" => "performance",
        _ => "balanced",
    })
}

fn effective_mode(cfg: &DaemonConfig, profile: &ProfileState) -> String {
    if cfg.manual_enabled {
        return "manual".to_string();
    }
    match profile.current.trim().to_lowercase().as_str() {
        "quiet" => "silent".to_string(),
        "performance" => "turbo".to_string(),
        _ => {
            if cfg.operating_mode == "performance" {
                "performance".to_string()
            } else {
                "windows".to_string()
            }
        }
    }
}

/// Alla prima esecuzione adotta i valori già presenti nell'hardware, così
/// anche le impostazioni esistenti diventano persistenti e vengono riapplicate.
fn adopt_current_settings(sys: &Sys, cfg: &mut DaemonConfig) -> bool {
    let mut changed = false;
    if cfg.kbd_brightness.is_none() {
        if let Some(v) = sys.read_num::<u8>(format!("{KBD_LED}/brightness")) {
            cfg.kbd_brightness = Some(v);
            changed = true;
        }
    }
    if cfg.display_brightness.is_none() {
        if let Some(bl) = backlight_state(sys) {
            cfg.display_brightness = Some(bl.brightness);
            changed = true;
        }
    }
    if cfg.cpu_boost.is_none() {
        if let Some(v) = cpu_boost(sys) {
            cfg.cpu_boost = Some(v);
            changed = true;
        }
    }
    if cfg.panel_overdrive.is_none() {
        if let Some(v) =
            fw_attr(sys, "panel_overdrive").or_else(|| sys.read(format!("{WMI}/panel_od")))
        {
            cfg.panel_overdrive = Some(v == "1");
            changed = true;
        }
    }
    if cfg.boot_sound.is_none() {
        if let Some(v) =
            fw_attr(sys, "boot_sound").or_else(|| sys.read(format!("{WMI}/boot_sound")))
        {
            cfg.boot_sound = Some(v == "1");
            changed = true;
        }
    }
    changed
}

fn load_config(sys: &Sys) -> DaemonConfig {
    let mut cfg: DaemonConfig = sys
        .read(CONFIG_PATH)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    if cfg.operating_mode.is_empty() {
        cfg.operating_mode = mode_from_profile(&profile_state(sys).current);
    }
    if cfg.manual_ac.cpu.len() != 8 {
        cfg.manual_ac = ManualProfile::default();
    }
    if cfg.manual_battery.cpu.len() != 8 {
        cfg.manual_battery = ManualProfile::default();
    }
    cfg
}

fn os_name(sys: &Sys) -> String {
    sys.read("/etc/os-release")
        .and_then(|s| {
            s.lines().find(|l| l.starts_with("PRETTY_NAME=")).map(|l| {
                l.trim_start_matches("PRETTY_NAME=")
                    .trim_matches('"')
                    .to_string()
            })
        })
        .unwrap_or_else(|| "Linux".to_string())
}

fn system_info(sys: &Sys, cpu_boost: Option<bool>) -> SystemInfo {
    let uptime = sys
        .read("/proc/uptime")
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
        .unwrap_or(0.0) as u64;
    let load1 = sys
        .read("/proc/loadavg")
        .and_then(|s| s.split_whitespace().next()?.parse::<f32>().ok())
        .unwrap_or(0.0);

    SystemInfo {
        model: sys
            .read("/sys/devices/virtual/dmi/id/product_name")
            .unwrap_or_default(),
        board: sys
            .read("/sys/devices/virtual/dmi/id/board_name")
            .unwrap_or_default(),
        kernel: sys.read("/proc/sys/kernel/osrelease").unwrap_or_default(),
        os: os_name(sys),
        hostname: sys.read("/proc/sys/kernel/hostname").unwrap_or_default(),
        uptime_secs: uptime,
        load1,
        cpu_governor: sys
            .read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor")
            .unwrap_or_default(),
        cpu_boost,
        daemon_version: DAEMON_VERSION.to_string(),
        socket: SOCKET_PATH.to_string(),
    }
}

fn cpu_times(sys: &Sys) -> Option<(u64, u64)> {
    let text = sys.read("/proc/stat")?;
    let line = text.lines().next()?;
    let fields: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|v| v.parse().ok())
        .collect();
    if fields.len() < 4 {
        return None;
    }
    // guest e guest_nice (campi 9 e 10) sono già inclusi in user e nice.
    let total: u64 = fields.iter().take(8).sum();
    let idle = fields[3] + fields.get(4).copied().unwrap_or(0);
    Some((total, idle))
}

/// Percentuale di tempo occupato tra due campioni `(totale, idle)`.
fn cpu_usage_pct(prev: (u64, u64), now: (u64, u64)) -> f32 {
    let total = now.0.saturating_sub(prev.0);
    if total == 0 {
        return 0.0;
    }
    let idle = now.1.saturating_sub(prev.1).min(total);
    (total - idle) as f32 / total as f32 * 100.0
}

fn cpu_freq_mhz(sys: &Sys) -> f32 {
    let mut sum = 0f32;
    let mut count = 0f32;
    for entry in sys.list("/sys/devices/system/cpu") {
        let name = file_name(&entry);
        let Some(num) = name.strip_prefix("cpu") else {
            continue;
        };
        if num.is_empty() || !num.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if let Some(khz) = sys.read_num::<u64>(entry.join("cpufreq/scaling_cur_freq")) {
            sum += khz as f32 / 1000.0;
            count += 1.0;
        }
    }
    if count > 0.0 {
        return sum / count;
    }
    // fallback: cpu MHz da /proc/cpuinfo
    if let Some(text) = sys.read("/proc/cpuinfo") {
        let mut sum = 0f32;
        let mut n = 0f32;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("cpu MHz") {
                if let Some(v) = rest
                    .split(':')
                    .nth(1)
                    .and_then(|v| v.trim().parse::<f32>().ok())
                {
                    sum += v;
                    n += 1.0;
                }
            }
        }
        if n > 0.0 {
            return sum / n;
        }
    }
    0.0
}

fn memory_state(sys: &Sys) -> MemoryState {
    let Some(text) = sys.read("/proc/meminfo") else {
        return MemoryState::default();
    };
    let mut total_kb = 0u64;
    let mut avail_kb = 0u64;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kb = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kb = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
        }
    }
    MemoryState {
        total_mb: total_kb / 1024,
        used_mb: total_kb.saturating_sub(avail_kb) / 1024,
        available_mb: avail_kb / 1024,
    }
}

fn storage_state() -> StorageState {
    unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c"/".as_ptr(), &mut stat) != 0 {
            return StorageState::default();
        }
        let frsize = stat.f_frsize as u64;
        let total = stat.f_blocks as u64 * frsize;
        let free = stat.f_bavail as u64 * frsize;
        let used = total.saturating_sub(free);
        StorageState {
            total_gb: total as f32 / 1e9,
            used_gb: used as f32 / 1e9,
            free_gb: free as f32 / 1e9,
        }
    }
}

fn keyboard_state(sys: &Sys, has_rgb: bool) -> KeyboardState {
    KeyboardState {
        brightness: sys.read_num(format!("{KBD_LED}/brightness")).unwrap_or(0),
        max_brightness: sys
            .read_num(format!("{KBD_LED}/max_brightness"))
            .unwrap_or(3),
        has_rgb,
    }
}

fn fan_states(sys: &Sys) -> Vec<FanState> {
    let Some(base) = hwmon_by_name(sys, "asus") else {
        return Vec::new();
    };
    let curve = hwmon_by_name(sys, "asus_custom_fan_curve");
    let mut out = Vec::new();

    for fan in 1u8..=2 {
        let rpm = sys
            .read_num::<u32>(base.join(format!("fan{fan}_input")))
            .unwrap_or(0);
        let raw_label = sys
            .read(base.join(format!("fan{fan}_label")))
            .unwrap_or_default();
        let label = if raw_label.to_lowercase().contains("cpu") {
            "CPU".to_string()
        } else if raw_label.to_lowercase().contains("gpu") {
            "GPU".to_string()
        } else if fan == 1 {
            "CPU".to_string()
        } else {
            "GPU".to_string()
        };

        let mut custom = false;
        let mut points = Vec::new();
        if let Some(c) = curve.as_ref() {
            custom = sys.read_num::<u8>(c.join(format!("pwm{fan}_enable"))) == Some(1);
            for i in 1..=8u8 {
                let temp = sys.read_num::<u8>(c.join(format!("pwm{fan}_auto_point{i}_temp")));
                let pwm = sys.read_num::<u8>(c.join(format!("pwm{fan}_auto_point{i}_pwm")));
                if let (Some(temp), Some(pwm)) = (temp, pwm) {
                    points.push(CurvePoint { temp, pwm });
                }
            }
        }
        if points.len() != 8 {
            points = defaults_for(fan);
        }

        out.push(FanState {
            fan,
            label,
            rpm,
            custom,
            points,
        });
    }
    out
}

fn defaults_for(fan: u8) -> Vec<CurvePoint> {
    let base: [(u8, u8); 8] = if fan == 1 {
        [
            (40, 0),
            (50, 30),
            (60, 50),
            (70, 80),
            (78, 120),
            (84, 160),
            (90, 200),
            (96, 255),
        ]
    } else {
        [
            (40, 0),
            (50, 40),
            (60, 60),
            (70, 90),
            (78, 130),
            (84, 170),
            (90, 210),
            (96, 255),
        ]
    };
    base.iter()
        .map(|&(temp, pwm)| CurvePoint { temp, pwm })
        .collect()
}

fn profile_state(sys: &Sys) -> ProfileState {
    let current = sys
        .read("/sys/firmware/acpi/platform_profile")
        .unwrap_or_default();
    let choices = sys
        .read("/sys/firmware/acpi/platform_profile_choices")
        .map(|s| s.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default();
    ProfileState { current, choices }
}

fn battery_state(sys: &Sys) -> BatteryState {
    let power_now_w = sys
        .read_num::<i64>(format!("{BAT}/power_now"))
        .map(|uw| uw as f32 / 1_000_000.0)
        .or_else(|| {
            let v = sys.read_num::<i64>(format!("{BAT}/voltage_now"))? as f32 / 1_000_000.0;
            let i = sys.read_num::<i64>(format!("{BAT}/current_now"))? as f32 / 1_000_000.0;
            Some((v * i).abs())
        })
        .unwrap_or(0.0);

    BatteryState {
        charge_limit: sys
            .read_num(format!("{BAT}/charge_control_end_threshold"))
            .unwrap_or(100),
        capacity: sys.read_num(format!("{BAT}/capacity")).unwrap_or(0),
        status: sys.read(format!("{BAT}/status")).unwrap_or_default(),
        power_now_w,
        ac_online: ac_online(sys),
    }
}

fn ppt_state(sys: &Sys) -> PptState {
    let spl = sys
        .read_num::<u8>(format!("{WMI}/ppt_pl1_spl"))
        .unwrap_or(5);
    let sppt = sys
        .read_num::<u8>(format!("{WMI}/ppt_pl2_sppt"))
        .unwrap_or(5);
    let fppt = sys.read_num::<u8>(format!("{WMI}/ppt_fppt")).unwrap_or(5);
    PptState {
        spl,
        sppt,
        fppt,
        auto: spl == 5 && sppt == 5 && fppt == 5,
    }
}

/// Modalità GPU effettiva. L'hardware ha sempre la precedenza sulla config:
/// "optimized" è uno Standard scelto esplicitamente dall'utente.
fn gpu_mode_name(saved: &str, dgpu_disabled: bool, mux_mode: Option<u8>) -> &'static str {
    match (dgpu_disabled, mux_mode) {
        (true, _) => "eco",
        // gpu_mux_mode: 0 = solo dGPU (Ultimate), 1 = Optimus/Hybrid.
        (false, Some(0)) => "ultimate",
        _ if saved == "optimized" => "optimized",
        _ => "standard",
    }
}

fn gpu_state(sys: &Sys, cfg: &DaemonConfig) -> GpuState {
    let panel_overdrive = fw_attr(sys, "panel_overdrive")
        .or_else(|| sys.read(format!("{WMI}/panel_od")))
        .map(|v| v == "1")
        .unwrap_or(false);
    let boot_sound = fw_attr(sys, "boot_sound")
        .or_else(|| sys.read(format!("{WMI}/boot_sound")))
        .map(|v| v == "1")
        .unwrap_or(false);
    let dgpu_disabled = fw_attr(sys, "dgpu_disable").as_deref() == Some("1");
    // None = il portatile non ha un MUX (o il kernel non lo espone).
    let mux_mode: Option<u8> = fw_attr(sys, "gpu_mux_mode").and_then(|v| v.parse().ok());
    let offsets = nvml::get_offsets();
    let (base_clock_offset, memory_clock_offset, offsets_supported) = match offsets {
        Some((base, mem)) => (base, mem, true),
        None => (0, 0, false),
    };

    let mode = gpu_mode_name(&cfg.gpu_mode, dgpu_disabled, mux_mode).to_string();

    GpuState {
        mode,
        dgpu_disabled,
        mux_mode,
        panel_overdrive,
        boot_sound,
        charge_mode: fw_attr(sys, "charge_mode")
            .and_then(|v| v.parse().ok())
            .unwrap_or(1),
        pending_reboot: sys
            .read(format!("{FW_ATTRS}/pending_reboot"))
            .map(|v| v == "1")
            .unwrap_or(false),
        dgpu_available: fw_attr_available(sys, "dgpu_disable"),
        mux_available: fw_attr_available(sys, "gpu_mux_mode"),
        nv_temp_target: sys.read_num(format!("{WMI}/nv_temp_target")).unwrap_or(75),
        nv_dynamic_boost: sys.read_num(format!("{WMI}/nv_dynamic_boost")).unwrap_or(5),
        base_clock_offset,
        memory_clock_offset,
        offsets_supported,
    }
}

fn backlight_path(sys: &Sys) -> Option<PathBuf> {
    let mut best: Option<PathBuf> = None;
    for p in sys.list("/sys/class/backlight") {
        if file_name(&p).contains("nvidia") {
            return Some(p);
        }
        if best.is_none() {
            best = Some(p);
        }
    }
    best
}

fn backlight_state(sys: &Sys) -> Option<BacklightState> {
    let p = backlight_path(sys)?;
    Some(BacklightState {
        brightness: sys.read_num(p.join("brightness")).unwrap_or(0),
        max_brightness: sys.read_num(p.join("max_brightness")).unwrap_or(100),
    })
}

fn temp_label(module: &str, index: u32, explicit: Option<String>) -> String {
    match module {
        "k10temp" => {
            if index == 1 {
                "CPU Tctl".into()
            } else {
                format!("CPU CCD{index}")
            }
        }
        "amdgpu" => match index {
            1 => "iGPU edge".into(),
            2 => "iGPU junction".into(),
            3 => "iGPU mem".into(),
            _ => format!("iGPU {index}"),
        },
        "nvme" => "NVMe".into(),
        "acpitz_0" | "acpitz" => "ACPI".into(),
        "spd5118" => "RAM".into(),
        "BAT0" => "Batteria".into(),
        "mt7921_phy0" => "Wi-Fi".into(),
        m if m.starts_with("r8169") => "LAN".into(),
        other => explicit
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| other.to_string()),
    }
}

fn temps(sys: &Sys) -> Vec<TempReading> {
    let mut out: Vec<TempReading> = Vec::new();
    for dir in sys.list("/sys/class/hwmon") {
        let module = sys.read(dir.join("name")).unwrap_or_default();
        for f in sys.list(&dir) {
            let fname = file_name(&f);
            let Some(stem) = fname.strip_suffix("_input") else {
                continue;
            };
            if !stem.starts_with("temp") {
                continue;
            }
            let Ok(index) = stem.trim_start_matches("temp").parse::<u32>() else {
                continue;
            };
            let Some(milli) = sys.read_num::<i64>(&f) else {
                continue;
            };
            let celsius = milli as f32 / 1000.0;
            if !(0.0..150.0).contains(&celsius) {
                continue;
            }
            let explicit = sys.read(dir.join(format!("{stem}_label")));
            let mut label = temp_label(&module, index, explicit);
            if out.iter().any(|t| t.label == label) {
                let mut suffix = 2;
                loop {
                    let candidate = format!("{label} {suffix}");
                    if !out.iter().any(|t| t.label == candidate) {
                        label = candidate;
                        break;
                    }
                    suffix += 1;
                }
            }
            out.push(TempReading { label, celsius });
        }
    }

    out.sort_by(|a, b| a.label.cmp(&b.label));
    out
}

fn nvidia_info() -> Option<NvidiaInfo> {
    let output = Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,temperature.gpu,utilization.gpu,power.draw,clocks.sm,clocks.mem,memory.used,memory.total,power.limit,power.max_limit",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first = stdout.lines().next()?.trim();
    let parts: Vec<&str> = first.split(',').map(str::trim).collect();
    if parts.len() < 10 {
        return None;
    }
    let num = |s: &str| s.replace("N/A", "0").parse::<f32>().unwrap_or(0.0);
    Some(NvidiaInfo {
        name: parts[0].to_string(),
        temp_c: num(parts[1]),
        util_pct: num(parts[2]),
        power_w: num(parts[3]),
        clock_mhz: num(parts[4]),
        mem_clock_mhz: num(parts[5]),
        mem_used_mb: num(parts[6]),
        mem_total_mb: num(parts[7]),
        power_limit_w: num(parts[8]),
        max_power_limit_w: num(parts[9]),
    })
}

fn cpu_boost(sys: &Sys) -> Option<bool> {
    sys.read_num::<u8>(CPU_BOOST).map(|v| v == 1)
}

fn clamp_range(value: u8, range: ValueRange) -> u8 {
    let min = range.min.clamp(0, 255) as u8;
    let max = range.max.clamp(0, 255) as u8;
    value.clamp(min, max)
}

/// 5 è il valore "auto/default" del firmware; gli altri vengono limitati al
/// range specifico del modello.
fn norm_ppt(value: u8, range: ValueRange) -> u8 {
    if value == 5 {
        5
    } else {
        clamp_range(value, range)
    }
}

fn validate_curve(points: &[CurvePoint]) -> Result<(), String> {
    if points.len() != 8 {
        return Err("la curva deve avere esattamente 8 punti".to_string());
    }
    let mut prev_temp = 0u8;
    let mut prev_pwm = 0u8;
    for (i, p) in points.iter().enumerate() {
        if p.temp > 120 {
            return Err(format!(
                "punto {}: temperatura troppo alta ({}°C)",
                i + 1,
                p.temp
            ));
        }
        if p.temp < prev_temp {
            return Err(format!(
                "punto {}: le temperature devono essere crescenti",
                i + 1
            ));
        }
        if p.pwm < prev_pwm {
            return Err(format!(
                "punto {}: i valori PWM devono essere crescenti",
                i + 1
            ));
        }
        prev_temp = p.temp;
        prev_pwm = p.pwm;
    }
    Ok(())
}

pub struct Hardware {
    sys: Sys,
    pub aura: AuraState,
    pub config: DaemonConfig,
    pub limits: DeviceLimits,
    hidraw: Option<PathBuf>,
    aura_saved: bool,
    cpu_prev: Option<(u64, u64)>,
    last_state_at: Instant,
}

impl Hardware {
    pub fn new(sys: Sys) -> Self {
        Self::build(sys, true)
    }

    /// Costruisce l'oggetto senza riapplicare le impostazioni.
    /// Usato dai retry di avvio, che riapplicano solo ciò che dipende dal driver.
    pub fn new_without_restore(sys: Sys) -> Self {
        Self::build(sys, false)
    }

    fn build(sys: Sys, restore: bool) -> Self {
        let aura_saved = sys.exists(AURA_STATE_PATH);
        let mut config = load_config(&sys);
        // Adotta il limite di ricarica già presente nell'EC alla prima esecuzione,
        // così l'impostazione esistente diventa persistente.
        if !(20..=100).contains(&config.charge_limit) {
            if let Some(v) = sys.read_num::<u8>(format!("{BAT}/charge_control_end_threshold")) {
                if (20..=100).contains(&v) {
                    config.charge_limit = v;
                    let _ = save_config(&sys, &config);
                }
            }
        }
        let mut hw = Self {
            aura: load_aura(&sys),
            config,
            limits: device::detect(&sys),
            hidraw: find_hidraw(&sys),
            aura_saved,
            cpu_prev: cpu_times(&sys),
            last_state_at: Instant::now(),
            sys,
        };
        if adopt_current_settings(&hw.sys, &mut hw.config) {
            let _ = save_config(&hw.sys, &hw.config);
        }
        if restore {
            hw.restore_persisted();
        }
        hw
    }

    /// Riapplica tutte le impostazioni salvate su disco.
    ///
    /// Viene chiamato all'avvio del demone e può essere richiamato più volte:
    /// al boot driver e dispositivi (NVIDIA, hidraw, WMI) possono non essere
    /// ancora pronti.
    pub fn restore_persisted(&mut self) {
        let errors = self.reapply_all();
        for e in errors {
            eprintln!("ripristino impostazioni: {e}");
        }
    }

    /// Riapplica solo le impostazioni che dipendono dal driver NVIDIA.
    /// Usato dai retry di avvio senza toccare luminosità o altri valori che
    /// l'utente potrebbe aver appena modificato.
    pub fn retry_gpu_settings(&self) {
        let mut errors = Vec::new();
        if let Err(e) = self.apply_power_settings() {
            errors.push(e);
        }
        if self.config.gpu_base_offset != 0 || self.config.gpu_memory_offset != 0 {
            if let Err(e) =
                nvml::set_offsets(self.config.gpu_base_offset, self.config.gpu_memory_offset)
            {
                errors.push(format!("offset GPU: {e}"));
            }
        }
        for e in errors {
            eprintln!("retry impostazioni GPU: {e}");
        }
    }

    /// Applica curve, PPT e limiti NVIDIA della modalità attiva.
    ///
    /// Profilo manuale e impostazioni globali scrivono gli stessi registri:
    /// passare sempre da qui garantisce che non si sovrascrivano a vicenda.
    fn apply_power_settings(&self) -> HwResult<()> {
        if self.config.manual_enabled {
            return self.apply_manual_for_current_source();
        }
        let mut errors = Vec::new();
        if let Some(spl) = self.config.ppt_spl {
            let sppt = self.config.ppt_sppt.unwrap_or(spl);
            let fppt = self.config.ppt_fppt.unwrap_or(spl);
            if let Err(e) = self.write_ppt(spl, sppt, fppt) {
                errors.push(format!("PPT: {e}"));
            }
        }
        if let Err(e) =
            self.write_nv_limits(self.config.nv_temp_target, self.config.nv_dynamic_boost)
        {
            errors.push(format!("limiti NVIDIA: {e}"));
        }
        if let Err(e) = self.reapply_active_curves() {
            errors.push(e);
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    fn reapply_all(&self) -> Vec<String> {
        let mut errors = Vec::new();

        if let Some(profile) = profile_for_mode(&self.config.operating_mode) {
            if let Err(e) = self.write_profile(profile) {
                errors.push(format!("profilo: {e}"));
            }
        }

        if (20..=100).contains(&self.config.charge_limit) {
            if let Err(e) = write_str(
                &self.sys,
                format!("{BAT}/charge_control_end_threshold"),
                &self.config.charge_limit.to_string(),
            ) {
                errors.push(format!("limite di ricarica: {e}"));
            }
        }

        if let Err(e) = self.apply_power_settings() {
            errors.push(e);
        }
        if self.config.gpu_base_offset != 0 || self.config.gpu_memory_offset != 0 {
            if let Err(e) =
                nvml::set_offsets(self.config.gpu_base_offset, self.config.gpu_memory_offset)
            {
                errors.push(format!("offset GPU: {e}"));
            }
        }

        if let Some(v) = self.config.kbd_brightness {
            if let Err(e) = self.write_kbd_brightness(v) {
                errors.push(format!("luminosità tastiera: {e}"));
            }
        }
        if let Some(v) = self.config.display_brightness {
            if let Err(e) = self.write_display_brightness(v) {
                errors.push(format!("luminosità schermo: {e}"));
            }
        }
        if let Some(v) = self.config.cpu_boost {
            if let Err(e) = write_str(&self.sys, CPU_BOOST, if v { "1" } else { "0" }) {
                errors.push(format!("CPU boost: {e}"));
            }
        }
        if let Some(v) = self.config.panel_overdrive {
            if let Err(e) = self.write_panel_overdrive(v) {
                errors.push(format!("panel overdrive: {e}"));
            }
        }
        if let Some(v) = self.config.boot_sound {
            if let Err(e) = self.write_boot_sound(v) {
                errors.push(format!("boot sound: {e}"));
            }
        }

        errors
    }

    pub fn reload_config(&mut self) {
        self.config = load_config(&self.sys);
        self.limits = device::detect(&self.sys);
    }

    pub fn has_saved_aura(&self) -> bool {
        self.aura_saved
    }

    pub fn reapply_saved_aura(&self) -> HwResult<()> {
        if !self.aura_saved {
            return Ok(());
        }
        apply_aura(&self.sys, &self.aura)
    }

    pub fn has_rgb(&self) -> bool {
        self.hidraw.is_some() || find_hidraw(&self.sys).is_some()
    }

    pub fn state(&mut self) -> State {
        let profile = profile_state(&self.sys);
        let battery = battery_state(&self.sys);
        let gpu = gpu_state(&self.sys, &self.config);
        let operating_mode = effective_mode(&self.config, &profile);

        let now = cpu_times(&self.sys);
        let usage_pct = match (self.cpu_prev, now) {
            (Some(prev), Some(now)) => cpu_usage_pct(prev, now),
            _ => 0.0,
        };
        self.cpu_prev = now;
        self.last_state_at = Instant::now();

        let cpu = CpuState {
            freq_mhz: cpu_freq_mhz(&self.sys),
            usage_pct,
        };

        State {
            system: system_info(&self.sys, cpu_boost(&self.sys)),
            cpu,
            memory: memory_state(&self.sys),
            storage: storage_state(),
            keyboard: keyboard_state(&self.sys, self.has_rgb()),
            aura: self.aura.clone(),
            fans: fan_states(&self.sys),
            profile,
            battery,
            gpu,
            ppt: ppt_state(&self.sys),
            manual: ManualState {
                enabled: self.config.manual_enabled,
                source: source_name(&self.sys).to_string(),
                ac: self.config.manual_ac.clone(),
                battery: self.config.manual_battery.clone(),
            },
            operating_mode,
            limits: self.limits.clone(),
            backlight: backlight_state(&self.sys),
            temps: temps(&self.sys),
            nvidia: nvidia_info(),
        }
    }

    fn write_kbd_brightness(&self, value: u8) -> HwResult<()> {
        let max: u8 = self
            .sys
            .read_num(format!("{KBD_LED}/max_brightness"))
            .unwrap_or(3);
        write_str(
            &self.sys,
            format!("{KBD_LED}/brightness"),
            &value.min(max).to_string(),
        )
    }

    pub fn set_kbd_brightness(&mut self, value: u8) -> HwResult<()> {
        let max: u8 = self
            .sys
            .read_num(format!("{KBD_LED}/max_brightness"))
            .unwrap_or(3);
        let value = value.min(max);
        self.write_kbd_brightness(value)?;
        self.config.kbd_brightness = Some(value);
        save_config(&self.sys, &self.config)
    }

    pub fn set_aura(
        &mut self,
        mode: u8,
        colour1: [u8; 3],
        colour2: [u8; 3],
        speed: u8,
        direction: u8,
    ) -> HwResult<()> {
        if mode > 12 || mode == 9 {
            return Err(format!("modalità Aura non valida: {mode}"));
        }
        if speed > 2 {
            return Err(format!("velocità Aura non valida: {speed}"));
        }
        if direction > 3 {
            return Err(format!("direzione Aura non valida: {direction}"));
        }
        let cfg = AuraState {
            mode,
            colour1,
            colour2,
            speed,
            direction,
        };
        apply_aura(&self.sys, &cfg)?;
        self.aura = cfg;
        save_aura(&self.sys, &self.aura);
        Ok(())
    }

    fn write_display_brightness(&self, value: u32) -> HwResult<()> {
        let bl = backlight_state(&self.sys).ok_or_else(|| "backlight non trovato".to_string())?;
        let p = backlight_path(&self.sys).ok_or_else(|| "backlight non trovato".to_string())?;
        write_str(
            &self.sys,
            p.join("brightness"),
            &value.min(bl.max_brightness).to_string(),
        )
    }

    pub fn set_display_brightness(&mut self, value: u32) -> HwResult<()> {
        let bl = backlight_state(&self.sys).ok_or_else(|| "backlight non trovato".to_string())?;
        let value = value.min(bl.max_brightness);
        self.write_display_brightness(value)?;
        self.config.display_brightness = Some(value);
        save_config(&self.sys, &self.config)
    }

    fn write_fan_curve(&self, fan: u8, points: &[CurvePoint], enabled: bool) -> HwResult<()> {
        if !(1..=2).contains(&fan) {
            return Err(format!("ventola non valida: {fan}"));
        }
        let curve = hwmon_by_name(&self.sys, "asus_custom_fan_curve")
            .ok_or_else(|| "driver asus_custom_fan_curve non disponibile".to_string())?;

        // In modalità automatica non tocchiamo i punti: la curva BIOS può non
        // essere monotona e non va sovrascritta.
        if !enabled {
            return write_str(&self.sys, curve.join(format!("pwm{fan}_enable")), "2");
        }

        validate_curve(points)?;

        for (i, p) in points.iter().enumerate() {
            write_str(
                &self.sys,
                curve.join(format!("pwm{fan}_auto_point{}_pwm", i + 1)),
                &p.pwm.to_string(),
            )?;
        }
        for (i, p) in points.iter().enumerate() {
            write_str(
                &self.sys,
                curve.join(format!("pwm{fan}_auto_point{}_temp", i + 1)),
                &p.temp.to_string(),
            )?;
        }
        write_str(&self.sys, curve.join(format!("pwm{fan}_enable")), "1")
    }

    /// Riattiva le curve che devono restare in funzione.
    ///
    /// Nel driver asus-wmi sia la scrittura del profilo termico sia
    /// `pwmN_enable=2` disattivano le curve di *tutte* le ventole, quindi dopo
    /// ognuna di queste operazioni vanno riapplicate quelle ancora attive.
    fn reapply_active_curves(&self) -> HwResult<()> {
        if self.config.manual_enabled {
            return Ok(()); // le curve arrivano dal profilo manuale
        }
        let mut errors = Vec::new();
        for (fan, points, enabled) in [
            (1u8, &self.config.fan_cpu, self.config.fan_cpu_enabled),
            (2, &self.config.fan_gpu, self.config.fan_gpu_enabled),
        ] {
            if let (Some(points), Some(true)) = (points, enabled) {
                if let Err(e) = self.write_fan_curve(fan, points, true) {
                    errors.push(format!("curva ventola {fan}: {e}"));
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    pub fn set_fan_curve(&mut self, fan: u8, points: &[CurvePoint], enabled: bool) -> HwResult<()> {
        self.write_fan_curve(fan, points, enabled)?;
        match fan {
            1 => {
                self.config.fan_cpu = Some(points.to_vec());
                self.config.fan_cpu_enabled = Some(enabled);
            }
            2 => {
                self.config.fan_gpu = Some(points.to_vec());
                self.config.fan_gpu_enabled = Some(enabled);
            }
            other => return Err(format!("ventola non valida: {other}")),
        }
        if !enabled {
            // enable=2 ha spento anche la curva dell'altra ventola.
            self.reapply_active_curves()?;
        }
        save_config(&self.sys, &self.config)
    }

    fn write_profile(&self, profile: &str) -> HwResult<()> {
        write_str(&self.sys, "/sys/firmware/acpi/platform_profile", profile)
    }

    /// Riporta ventole, PPT e limiti NVIDIA ai valori automatici.
    fn release_manual_hardware(&self) -> HwResult<()> {
        let mut errors = Vec::new();
        if hwmon_by_name(&self.sys, "asus_custom_fan_curve").is_some() {
            for fan in 1..=2 {
                if let Err(e) = self.write_fan_curve(fan, &[], false) {
                    errors.push(e);
                }
            }
        }
        if let Err(e) = self.write_ppt(5, 5, 5) {
            errors.push(format!("PPT: {e}"));
        }
        if let Err(e) = self.write_nv_limits(default_nv_temp(), default_nv_boost()) {
            errors.push(format!("NVIDIA: {e}"));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    /// Passa a una modalità non manuale. La config viene aggiornata solo se il
    /// cambio è riuscito: in caso di errore resta attiva la modalità precedente.
    fn leave_manual_for(&mut self, mode: &str) -> HwResult<()> {
        let profile =
            profile_for_mode(mode).ok_or_else(|| format!("modalità non valida: {mode}"))?;
        let mut next = self.config.clone();
        let was_manual = next.manual_enabled;
        next.manual_enabled = false;
        next.operating_mode = mode.to_string();

        if was_manual {
            self.release_manual_hardware()?;
        }
        // Per ultimo: ricarica i limiti del firmware per il nuovo profilo.
        self.write_profile(profile)?;
        self.config = next;
        save_config(&self.sys, &self.config)?;
        if was_manual {
            self.apply_power_settings()
        } else {
            self.reapply_active_curves()
        }
    }

    pub fn set_profile(&mut self, profile: &str) -> HwResult<()> {
        let state = profile_state(&self.sys);
        if !state.choices.iter().any(|c| c == profile) {
            return Err(format!("profilo non valido: {profile}"));
        }
        self.leave_manual_for(&mode_from_profile(profile))
    }

    pub fn set_operating_mode(&mut self, mode: &str) -> HwResult<()> {
        match mode {
            "windows" | "performance" | "silent" | "turbo" => self.leave_manual_for(mode),
            "manual" => {
                self.write_profile("performance")?;
                self.config.manual_enabled = true;
                self.config.operating_mode = "manual".to_string();
                save_config(&self.sys, &self.config)?;
                self.apply_manual_for_current_source()
            }
            other => Err(format!("modalità operativa non valida: {other}")),
        }
    }

    /// Cambia modalità GPU rispettando i vincoli del kernel:
    /// - il MUX non può passare alla dGPU mentre questa è disattivata;
    /// - la dGPU non si può disattivare mentre il MUX è su di essa.
    ///
    /// Ci si ferma al primo errore, senza lasciare il passaggio a metà.
    pub fn set_gpu_mode(&mut self, mode: &str) -> HwResult<()> {
        let steps: &[(&str, &str)] = match mode {
            "ultimate" => &[("dgpu_disable", "0"), ("gpu_mux_mode", "0")],
            "standard" | "optimized" => &[("dgpu_disable", "0"), ("gpu_mux_mode", "1")],
            "eco" => &[("gpu_mux_mode", "1"), ("dgpu_disable", "1")],
            other => return Err(format!("modalità GPU non valida: {other}")),
        };
        let required = match mode {
            "ultimate" => "gpu_mux_mode",
            "eco" => "dgpu_disable",
            _ => "",
        };
        if !required.is_empty() && fw_attr(&self.sys, required).is_none() {
            return Err(format!(
                "modalità {mode} non supportata: {required} assente"
            ));
        }
        for (attr, value) in steps {
            match fw_attr(&self.sys, attr) {
                // Attributo assente (niente MUX) o già al valore richiesto.
                None => continue,
                Some(current) if current == *value => continue,
                Some(_) => {}
            }
            set_fw_attr(&self.sys, attr, value).map_err(|e| {
                format!("{e} — riavvia per completare il cambio precedente, poi riprova")
            })?;
        }
        self.config.gpu_mode = mode.to_string();
        save_config(&self.sys, &self.config)
    }

    pub fn set_ppt(&mut self, spl: u8, sppt: u8, fppt: u8) -> HwResult<()> {
        let spl = norm_ppt(spl, self.limits.ppt_spl);
        let sppt = norm_ppt(sppt, self.limits.ppt_sppt);
        let fppt = norm_ppt(fppt, self.limits.ppt_fppt);
        self.write_ppt(spl, sppt, fppt)?;
        self.config.ppt_spl = Some(spl);
        self.config.ppt_sppt = Some(sppt);
        self.config.ppt_fppt = Some(fppt);
        save_config(&self.sys, &self.config)
    }

    fn write_ppt(&self, spl: u8, sppt: u8, fppt: u8) -> HwResult<()> {
        let spl = norm_ppt(spl, self.limits.ppt_spl);
        let sppt = norm_ppt(sppt, self.limits.ppt_sppt);
        let fppt = norm_ppt(fppt, self.limits.ppt_fppt);
        if !self.sys.exists(format!("{WMI}/ppt_pl1_spl")) {
            return Ok(());
        }
        write_str(&self.sys, format!("{WMI}/ppt_pl1_spl"), &spl.to_string())?;
        write_str(&self.sys, format!("{WMI}/ppt_pl2_sppt"), &sppt.to_string())?;
        if self.limits.fppt_supported && self.sys.exists(format!("{WMI}/ppt_fppt")) {
            write_str(&self.sys, format!("{WMI}/ppt_fppt"), &fppt.to_string())?;
        }
        Ok(())
    }

    fn write_nv_limits(&self, temp_target: u8, dynamic_boost: u8) -> HwResult<()> {
        let temp = clamp_range(temp_target, self.limits.gpu_temp);
        let boost = clamp_range(dynamic_boost, self.limits.gpu_boost);
        for (attr, value) in [("nv_temp_target", temp), ("nv_dynamic_boost", boost)] {
            let path = format!("{WMI}/{attr}");
            // Assente su GPU AMD o con la dGPU spenta: non è un errore.
            if self.sys.exists(&path) {
                write_str(&self.sys, path, &value.to_string())?;
            }
        }
        Ok(())
    }

    pub fn set_nv_limits(&mut self, temp_target: u8, dynamic_boost: u8) -> HwResult<()> {
        let temp = clamp_range(temp_target, self.limits.gpu_temp);
        let boost = clamp_range(dynamic_boost, self.limits.gpu_boost);
        self.write_nv_limits(temp, boost)?;
        self.config.nv_temp_target = temp;
        self.config.nv_dynamic_boost = boost;
        save_config(&self.sys, &self.config)
    }

    pub fn set_gpu_offsets(&mut self, base_clock: i32, memory_clock: i32) -> HwResult<()> {
        let base = base_clock.clamp(self.limits.gpu_base.min, self.limits.gpu_base.max);
        let mem = memory_clock.clamp(self.limits.gpu_mem.min, self.limits.gpu_mem.max);
        nvml::set_offsets(base, mem)?;
        self.config.gpu_base_offset = base;
        self.config.gpu_memory_offset = mem;
        save_config(&self.sys, &self.config)
    }

    pub fn save_manual_profile(&mut self, source: &str, requested: ManualProfile) -> HwResult<()> {
        validate_curve(&requested.cpu)?;
        validate_curve(&requested.gpu)?;
        let profile = ManualProfile {
            nv_temp_target: clamp_range(requested.nv_temp_target, self.limits.gpu_temp),
            nv_dynamic_boost: clamp_range(requested.nv_dynamic_boost, self.limits.gpu_boost),
            spl: norm_ppt(requested.spl, self.limits.ppt_spl),
            sppt: norm_ppt(requested.sppt, self.limits.ppt_sppt),
            fppt: norm_ppt(requested.fppt, self.limits.ppt_fppt),
            ..requested
        };
        match source {
            "ac" => self.config.manual_ac = profile.clone(),
            "battery" => self.config.manual_battery = profile.clone(),
            other => return Err(format!("sorgente non valida: {other}")),
        }
        save_config(&self.sys, &self.config)?;
        if self.config.manual_enabled && source == source_name(&self.sys) {
            self.apply_manual_profile(&profile)?;
        }
        Ok(())
    }

    pub fn set_manual_enabled(&mut self, enabled: bool) -> HwResult<()> {
        if enabled {
            self.set_operating_mode("manual")
        } else if self.config.manual_enabled {
            self.set_operating_mode("windows")
        } else {
            Ok(())
        }
    }

    pub fn apply_manual_for_current_source(&self) -> HwResult<()> {
        let profile = if ac_online(&self.sys) {
            &self.config.manual_ac
        } else {
            &self.config.manual_battery
        };
        self.apply_manual_profile(profile)
    }

    fn apply_manual_profile(&self, profile: &ManualProfile) -> HwResult<()> {
        let mut errors = Vec::new();
        if let Err(e) = self.write_fan_curve(1, &profile.cpu, true) {
            errors.push(format!("CPU fan: {e}"));
        }
        if let Err(e) = self.write_fan_curve(2, &profile.gpu, true) {
            errors.push(format!("GPU fan: {e}"));
        }
        if let Err(e) = self.write_ppt(profile.spl, profile.sppt, profile.fppt) {
            errors.push(format!("PPT: {e}"));
        }
        if let Err(e) = self.write_nv_limits(profile.nv_temp_target, profile.nv_dynamic_boost) {
            errors.push(format!("NVIDIA: {e}"));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    pub fn set_charge_limit(&mut self, value: u8) -> HwResult<()> {
        let v = value.clamp(20, 100);
        write_str(
            &self.sys,
            format!("{BAT}/charge_control_end_threshold"),
            &v.to_string(),
        )?;
        self.config.charge_limit = v;
        save_config(&self.sys, &self.config)
    }

    fn write_panel_overdrive(&self, value: bool) -> HwResult<()> {
        let v = if value { "1" } else { "0" };
        if self
            .sys
            .exists(format!("{FW_ATTRS}/panel_overdrive/current_value"))
        {
            set_fw_attr(&self.sys, "panel_overdrive", v)
        } else {
            write_str(&self.sys, format!("{WMI}/panel_od"), v)
        }
    }

    pub fn set_panel_overdrive(&mut self, value: bool) -> HwResult<()> {
        self.write_panel_overdrive(value)?;
        self.config.panel_overdrive = Some(value);
        save_config(&self.sys, &self.config)
    }

    fn write_boot_sound(&self, value: bool) -> HwResult<()> {
        let v = if value { "1" } else { "0" };
        if self
            .sys
            .exists(format!("{FW_ATTRS}/boot_sound/current_value"))
        {
            set_fw_attr(&self.sys, "boot_sound", v)
        } else {
            write_str(&self.sys, format!("{WMI}/boot_sound"), v)
        }
    }

    pub fn set_boot_sound(&mut self, value: bool) -> HwResult<()> {
        self.write_boot_sound(value)?;
        self.config.boot_sound = Some(value);
        save_config(&self.sys, &self.config)
    }

    pub fn set_dgpu_disabled(&self, value: bool) -> HwResult<()> {
        set_fw_attr(&self.sys, "dgpu_disable", if value { "1" } else { "0" })
    }

    pub fn set_gpu_mux(&self, value: u8) -> HwResult<()> {
        if value > 1 {
            return Err(format!("modalità mux non valida: {value}"));
        }
        set_fw_attr(&self.sys, "gpu_mux_mode", &value.to_string())
    }

    pub fn set_cpu_boost(&mut self, value: bool) -> HwResult<()> {
        write_str(&self.sys, CPU_BOOST, if value { "1" } else { "0" })?;
        self.config.cpu_boost = Some(value);
        save_config(&self.sys, &self.config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sysfs::{FakeKernel, TempRoot};
    use std::io::{Error, ErrorKind};
    use std::sync::Arc;

    const PROFILE: &str = "/sys/firmware/acpi/platform_profile";
    const CURVE: &str = "/sys/class/hwmon/hwmon5";

    /// Riproduce i comportamenti di asus-wmi/asus-armoury verificati nei
    /// sorgenti del kernel.
    struct AsusKernel;

    impl FakeKernel for AsusKernel {
        fn before_write(&self, sys: &Sys, path: &str, value: &str) -> std::io::Result<()> {
            let busy = || Err(Error::from(ErrorKind::ResourceBusy));
            let invalid = || Err(Error::from(ErrorKind::InvalidInput));
            let n: i64 = value.parse().unwrap_or(-1);
            if path.ends_with("gpu_mux_mode/current_value")
                && value == "0"
                && fw_attr(sys, "dgpu_disable").as_deref() == Some("1")
            {
                return busy();
            }
            if path.ends_with("dgpu_disable/current_value")
                && value == "1"
                && fw_attr(sys, "gpu_mux_mode").as_deref() == Some("0")
            {
                return busy();
            }
            if path.ends_with("nv_dynamic_boost") && !(5..=25).contains(&n) {
                return invalid();
            }
            if path.ends_with("nv_temp_target") && !(75..=87).contains(&n) {
                return invalid();
            }
            Ok(())
        }

        fn after_write(&self, sys: &Sys, path: &str, value: &str) {
            let policy = path == PROFILE || (path.ends_with("_enable") && value == "2");
            if policy {
                // throttle_thermal_policy_write() spegne tutte le curve.
                for fan in 1..=2 {
                    let _ = fs::write(sys.path(format!("{CURVE}/pwm{fan}_enable")), "2");
                }
            }
        }
    }

    fn laptop() -> TempRoot {
        let r = TempRoot::new();
        r.put(
            "/sys/devices/virtual/dmi/id/product_name",
            "ROG Strix G713RM_G713RM",
        )
        .put(PROFILE, "balanced")
        .put(
            "/sys/firmware/acpi/platform_profile_choices",
            "quiet balanced performance",
        )
        .put(&format!("{BAT}/charge_control_end_threshold"), "80")
        .put(AC, "1")
        .put(&format!("{CURVE}/name"), "asus_custom_fan_curve");
        for fan in 1..=2 {
            r.put(&format!("{CURVE}/pwm{fan}_enable"), "2");
            for i in 1..=8 {
                r.put(&format!("{CURVE}/pwm{fan}_auto_point{i}_pwm"), "0");
                r.put(&format!("{CURVE}/pwm{fan}_auto_point{i}_temp"), "0");
            }
        }
        for a in [
            "ppt_pl1_spl",
            "ppt_pl2_sppt",
            "ppt_fppt",
            "nv_dynamic_boost",
        ] {
            r.put(&format!("{WMI}/{a}"), "5");
        }
        r.put(&format!("{WMI}/nv_temp_target"), "75");
        r.put(&format!("{FW_ATTRS}/gpu_mux_mode/current_value"), "1");
        r.put(&format!("{FW_ATTRS}/dgpu_disable/current_value"), "0");
        r
    }

    fn hw(r: &TempRoot) -> Hardware {
        Hardware::new(Sys::new(r.path()).with_kernel(Arc::new(AsusKernel)))
    }

    fn enabled(r: &TempRoot, fan: u8) -> bool {
        r.get(&format!("{CURVE}/pwm{fan}_enable")) == "1"
    }

    #[test]
    fn cpu_usage_is_busy_time() {
        assert_eq!(cpu_usage_pct((10_000, 8_000), (11_000, 8_900)), 10.0);
        assert_eq!(cpu_usage_pct((10_000, 8_000), (11_000, 8_000)), 100.0);
        assert_eq!(cpu_usage_pct((10_000, 8_000), (11_000, 9_000)), 0.0);
        assert_eq!(cpu_usage_pct((10, 5), (10, 5)), 0.0);
        // I contatori possono tornare indietro di poco: niente valori assurdi.
        assert_eq!(cpu_usage_pct((10, 5), (20, 3)), 100.0);
    }

    #[test]
    fn auto_on_one_fan_keeps_the_other_curve() {
        let r = laptop();
        let mut hw = hw(&r);
        hw.set_fan_curve(1, &defaults_for(1), true).unwrap();
        hw.set_fan_curve(2, &defaults_for(2), true).unwrap();
        hw.set_fan_curve(2, &[], false).unwrap();
        assert!(enabled(&r, 1), "la curva CPU deve restare attiva");
        assert!(!enabled(&r, 2));
    }

    #[test]
    fn mode_change_keeps_custom_curves() {
        let r = laptop();
        let mut hw = hw(&r);
        hw.set_fan_curve(1, &defaults_for(1), true).unwrap();
        hw.set_operating_mode("silent").unwrap();
        assert_eq!(r.get(PROFILE), "quiet");
        assert!(enabled(&r, 1));
    }

    #[test]
    fn boot_retry_does_not_override_manual_nvidia_limits() {
        let r = laptop();
        let mut first = hw(&r);
        let curve = defaults_for(1);
        first
            .save_manual_profile(
                "ac",
                ManualProfile {
                    cpu: curve.clone(),
                    gpu: curve,
                    nv_temp_target: 87,
                    nv_dynamic_boost: 25,
                    spl: 60,
                    sppt: 70,
                    fppt: 80,
                },
            )
            .unwrap();
        first.set_operating_mode("manual").unwrap();

        let boot = hw(&r);
        boot.retry_gpu_settings();
        assert_eq!(r.get(&format!("{WMI}/nv_temp_target")), "87");
        assert_eq!(r.get(&format!("{WMI}/nv_dynamic_boost")), "25");
        assert_eq!(r.get(&format!("{WMI}/ppt_pl1_spl")), "60");
        assert!(enabled(&r, 1) && enabled(&r, 2));
    }

    #[test]
    fn manual_can_be_left_without_nvidia_attributes() {
        let r = laptop();
        let mut hw = hw(&r);
        hw.set_operating_mode("manual").unwrap();
        for a in ["nv_temp_target", "nv_dynamic_boost"] {
            fs::remove_file(r.path().join(format!("{WMI}/{a}").trim_start_matches('/'))).unwrap();
        }
        hw.set_operating_mode("turbo").unwrap();
        assert!(!hw.config.manual_enabled);
        assert_eq!(hw.config.operating_mode, "turbo");
        assert!(!enabled(&r, 1) && !enabled(&r, 2));
    }

    #[test]
    fn failed_mode_change_keeps_previous_mode() {
        let r = laptop();
        let mut hw = hw(&r);
        hw.set_operating_mode("silent").unwrap();
        fs::remove_file(r.path().join(PROFILE.trim_start_matches('/'))).unwrap();
        assert!(hw.set_operating_mode("turbo").is_err());
        assert!(hw.set_operating_mode("manual").is_err());
        assert_eq!(hw.config.operating_mode, "silent");
        assert!(!hw.config.manual_enabled);
    }

    #[test]
    fn gpu_mode_steps_respect_kernel_order() {
        let r = laptop();
        let mut hw = hw(&r);
        let attr = |n: &str| r.get(&format!("{FW_ATTRS}/{n}/current_value"));
        for (mode, mux, off) in [
            ("eco", "1", "1"),
            ("ultimate", "0", "0"),
            ("eco", "1", "1"),
            ("standard", "1", "0"),
        ] {
            hw.set_gpu_mode(mode).unwrap();
            assert_eq!(
                (attr("gpu_mux_mode"), attr("dgpu_disable")),
                (mux.into(), off.into()),
                "{mode}"
            );
            assert_eq!(gpu_state(&hw.sys, &hw.config).mode, mode);
        }
    }

    #[test]
    fn gpu_mode_names() {
        assert_eq!(
            gpu_mode_name("", false, None),
            "standard",
            "senza MUX non è Ultimate"
        );
        assert_eq!(gpu_mode_name("", false, Some(0)), "ultimate");
        assert_eq!(gpu_mode_name("optimized", false, Some(1)), "optimized");
        assert_eq!(gpu_mode_name("optimized", true, Some(1)), "eco");
    }

    #[test]
    fn dynamic_boost_never_goes_below_the_kernel_minimum() {
        let r = laptop();
        hw(&r).set_nv_limits(80, 0).unwrap();
        assert_eq!(r.get(&format!("{WMI}/nv_dynamic_boost")), "5");
    }
}
