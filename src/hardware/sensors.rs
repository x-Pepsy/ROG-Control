//! Sensori e informazioni di sistema (sola lettura).

use crate::error::{HwError, HwResult};
use crate::protocol::*;
use crate::sysfs::Sys;

use super::file_name;

const CPU_BOOST: &str = "/sys/devices/system/cpu/cpufreq/boost";
/// Intel: logica invertita rispetto a `boost`.
const NO_TURBO: &str = "/sys/devices/system/cpu/intel_pstate/no_turbo";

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

pub fn system_info(sys: &Sys) -> SystemInfo {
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
        cpu_boost: cpu_boost(sys),
        daemon_version: DAEMON_VERSION.to_string(),
        socket: SOCKET_PATH.to_string(),
    }
}

pub fn cpu_times(sys: &Sys) -> Option<(u64, u64)> {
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
pub fn cpu_usage_pct(prev: (u64, u64), now: (u64, u64)) -> f32 {
    let total = now.0.saturating_sub(prev.0);
    if total == 0 {
        return 0.0;
    }
    let idle = now.1.saturating_sub(prev.1).min(total);
    (total - idle) as f32 / total as f32 * 100.0
}

pub fn cpu_freq_mhz(sys: &Sys) -> f32 {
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

pub fn memory_state(sys: &Sys) -> MemoryState {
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

pub fn storage_state() -> StorageState {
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

fn temp_label(module: &str, index: u32, explicit: Option<String>) -> String {
    let explicit = explicit.filter(|l| !l.is_empty());
    match (module, explicit) {
        ("k10temp", Some(l)) => format!("CPU {l}"),
        ("k10temp", None) => format!("CPU {index}"),
        ("coretemp", Some(l)) => format!("CPU {l}"),
        ("amdgpu", Some(l)) => format!("GPU AMD {l}"),
        ("amdgpu", None) => format!("GPU AMD {index}"),
        ("nvme", Some(l)) => format!("NVMe {l}"),
        ("nvme", None) => "NVMe".into(),
        ("spd5118", _) => "RAM".into(),
        (m, _) if m.starts_with("acpitz") => "ACPI".into(),
        (m, _) if m.starts_with("BAT") => "Batteria".into(),
        (m, _) if m.starts_with("mt79") || m.starts_with("iwlwifi") => "Wi-Fi".into(),
        (m, _) if m.starts_with("r8169") => "LAN".into(),
        ("asusec", Some(l)) => format!("Scheda madre {l}"),
        (_, Some(l)) => l,
        (m, None) => m.to_string(),
    }
}

/// I chip Super I/O riportano anche ingressi non collegati, con valori privi
/// di significato: si tengono solo quelli con un'origine nota.
fn is_meaningful(module: &str, label: Option<&str>) -> bool {
    !module.starts_with("nct67")
        || label.is_some_and(|l| {
            ["SYSTIN", "CPUTIN", "SMBUSMASTER", "TSI", "PECI"]
                .iter()
                .any(|known| l.contains(known))
        })
}

pub fn temps(sys: &Sys) -> Vec<TempReading> {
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
            if !is_meaningful(&module, explicit.as_deref()) {
                continue;
            }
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

pub fn cpu_boost(sys: &Sys) -> Option<bool> {
    let read = |path| sys.read_num::<u8>(path);
    read(CPU_BOOST)
        .map(|v| v == 1)
        .or_else(|| read(NO_TURBO).map(|v| v == 0))
}

pub fn set_cpu_boost(sys: &Sys, on: bool) -> HwResult<()> {
    if sys.exists(CPU_BOOST) {
        sys.set(CPU_BOOST, if on { "1" } else { "0" })
    } else if sys.exists(NO_TURBO) {
        sys.set(NO_TURBO, if on { "0" } else { "1" })
    } else {
        Err(HwError::unsupported("CPU Boost"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sysfs::TempRoot;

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
    fn guest_time_is_not_counted_twice() {
        let r = TempRoot::new();
        r.put(
            "/proc/stat",
            "cpu  100 0 50 800 50 0 0 0 90 0\ncpu0 1 1 1 1",
        );
        assert_eq!(cpu_times(&Sys::new(r.path())), Some((1000, 850)));
    }

    #[test]
    fn labels_come_from_the_driver_and_unconnected_inputs_are_hidden() {
        let r = TempRoot::new();
        let h = "/sys/class/hwmon";
        for (path, value) in [
            ("hwmon0/name", "k10temp"),
            ("hwmon0/temp1_input", "61500"),
            ("hwmon0/temp1_label", "Tctl"),
            ("hwmon0/temp3_input", "58000"),
            ("hwmon0/temp3_label", "Tccd1"),
            ("hwmon1/name", "nct6799"),
            ("hwmon1/temp1_input", "34000"),
            ("hwmon1/temp1_label", "SYSTIN"),
            ("hwmon1/temp4_input", "109000"),
            ("hwmon1/temp4_label", "AUXTIN1"),
        ] {
            r.put(&format!("{h}/{path}"), value);
        }
        let labels: Vec<String> = temps(&Sys::new(r.path()))
            .into_iter()
            .map(|t| t.label)
            .collect();
        assert_eq!(labels, ["CPU Tccd1", "CPU Tctl", "SYSTIN"]);
    }

    #[test]
    fn boost_supports_both_kernel_interfaces() {
        let r = TempRoot::new();
        let sys = Sys::new(r.path());
        assert!(set_cpu_boost(&sys, true).unwrap_err().is_unsupported());
        r.put(NO_TURBO, "0");
        assert_eq!(cpu_boost(&sys), Some(true));
        set_cpu_boost(&sys, false).unwrap();
        assert_eq!(r.get(NO_TURBO), "1");
        r.put(CPU_BOOST, "1");
        set_cpu_boost(&sys, false).unwrap();
        assert_eq!(r.get(CPU_BOOST), "0");
    }
}
