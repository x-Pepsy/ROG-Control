//! GPU NVIDIA: letture, offset dei clock e limite di potenza.
//!
//! La dGPU di un portatile si spegne quando nessuno la usa: qui si evita di
//! svegliarla solo per leggerne la temperatura.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::error::{HwError, HwResult};
use crate::nvml::{Clock, Limit, NvError, NvResult, Nvml};
use crate::protocol::{GpuOffsets, GpuPowerLimit, NvidiaInfo};
use crate::sysfs::Sys;

use super::file_name;

const PCI: &str = "/sys/bus/pci/devices";
/// Intervallo tra le letture quando la GPU può sospendersi: abbastanza lungo
/// da lasciarle il tempo di farlo.
const LAZY_INTERVAL: Duration = Duration::from_secs(20);
/// Senza letture per questo tempo la sessione NVML viene chiusa.
const IDLE_RELEASE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Power {
    /// Nessuna GPU NVIDIA visibile (assente o disattivata).
    Absent,
    /// Sospesa dal kernel: leggerla la sveglierebbe.
    Suspended,
    /// Accesa, ma si può sospendere quando non serve.
    Lazy,
    AlwaysOn,
}

impl Power {
    pub fn name(self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::Suspended => "suspended",
            Self::Lazy | Self::AlwaysOn => "active",
        }
    }
}

#[derive(Default, Clone)]
pub struct Sample {
    pub info: Option<NvidiaInfo>,
    pub offsets: Option<GpuOffsets>,
    pub limit: Option<Limit>,
}

#[derive(Default)]
pub struct Nvidia {
    nvml: Nvml,
    last: Sample,
    last_read: Option<Instant>,
    /// Sessione in cui le impostazioni salvate sono state applicate.
    applied_in: Option<u32>,
}

/// Indirizzo PCI della GPU, cercato in sysfs senza svegliarla.
pub fn pci_device(sys: &Sys) -> Option<PathBuf> {
    sys.list(PCI).into_iter().find(|dev| {
        sys.read(dev.join("vendor")).as_deref() == Some("0x10de")
            && sys
                .read(dev.join("class"))
                .is_some_and(|c| c.starts_with("0x03"))
    })
}

pub fn power(sys: &Sys) -> Power {
    let Some(dev) = pci_device(sys) else {
        return Power::Absent;
    };
    let status = sys.read(dev.join("power/runtime_status"));
    let control = sys.read(dev.join("power/control"));
    match (status.as_deref(), control.as_deref()) {
        (Some("suspended"), _) => Power::Suspended,
        (_, Some("auto")) => Power::Lazy,
        _ => Power::AlwaysOn,
    }
}

/// Permette al kernel di sospendere la dGPU quando nessuno la usa. Vale per
/// tutte le funzioni della scheda (audio, USB): ne basta una sempre accesa per
/// tenere alimentato il resto. Non fa nulla se la dGPU è disattivata.
pub fn allow_sleep(sys: &Sys) -> HwResult<()> {
    let Some(gpu) = pci_device(sys).map(|p| file_name(&p)) else {
        return Ok(());
    };
    let slot = gpu.rsplit_once('.').map_or(gpu.as_str(), |(slot, _)| slot);
    for dev in sys.list(PCI) {
        let same_card = file_name(&dev)
            .rsplit_once('.')
            .is_some_and(|(s, _)| s == slot);
        if same_card {
            sys.set(dev.join("power/control"), "auto")?;
        }
    }
    Ok(())
}

fn hw_error(what: &str, e: NvError) -> HwError {
    if e.is_unsupported() {
        HwError::unsupported(format!("{what}: {e}"))
    } else {
        HwError::failed(format!("{what}: {e}"))
    }
}

impl Nvidia {
    #[cfg(test)]
    pub fn with_nvml(nvml: Nvml) -> Self {
        Self {
            nvml,
            ..Default::default()
        }
    }

    fn with<T>(
        &mut self,
        sys: &Sys,
        f: impl FnOnce(&crate::nvml::Gpu) -> NvResult<T>,
    ) -> NvResult<T> {
        let bus = pci_device(sys).map(|p| file_name(&p)).unwrap_or_default();
        self.nvml.with(&bus, f)
    }

    /// Ultimi dati disponibili, riletti solo quando è opportuno.
    /// `keep_open`: ci sono impostazioni che il driver perderebbe chiudendo
    /// l'ultima sessione.
    pub fn sample(&mut self, sys: &Sys, now: Instant, keep_open: bool) -> &Sample {
        let power = power(sys);
        let due = |every: Duration| self.last_read.is_none_or(|t| now >= t + every);
        match power {
            Power::Absent => {
                self.last = Sample::default();
                return &self.last;
            }
            Power::Suspended => {
                self.last.info = None;
                return &self.last;
            }
            Power::Lazy if !due(LAZY_INTERVAL) => return &self.last,
            Power::Lazy | Power::AlwaysOn => {}
        }
        self.last_read = Some(now);
        self.last = self.with(sys, read).unwrap_or_default();
        if power == Power::Lazy && !keep_open {
            self.nvml.release();
        }
        &self.last
    }

    /// Chiude la sessione se nessuno legge più i dati.
    pub fn idle(&mut self, now: Instant, keep_open: bool) {
        let unused = self.last_read.is_none_or(|t| now >= t + IDLE_RELEASE);
        if unused && !keep_open {
            self.nvml.release();
        }
    }

    /// Da chiamare prima di spegnere la dGPU: il kernel rifiuta se è in uso.
    pub fn release(&mut self) {
        self.nvml.release();
        self.last = Sample::default();
        self.last_read = None;
    }

    /// Le impostazioni salvate vanno riscritte: driver ricaricato o sessione
    /// persa dopo l'ultima applicazione.
    pub fn needs_restore(&self) -> bool {
        self.applied_in.is_some_and(|s| s != self.nvml.sessions())
    }

    fn mark_applied(&mut self) {
        self.applied_in = Some(self.nvml.sessions());
        self.last_read = None;
    }

    pub fn set_offsets(&mut self, sys: &Sys, o: GpuOffsets) -> HwResult<()> {
        if pci_device(sys).is_none() {
            return Err(HwError::unsupported("GPU NVIDIA"));
        }
        self.with(sys, |gpu| gpu.set_offset(Clock::Core, o.base))
            .map_err(|e| hw_error("offset core", e))?;
        self.with(sys, |gpu| gpu.set_offset(Clock::Memory, o.memory))
            .map_err(|e| hw_error("offset memoria", e))?;
        self.mark_applied();
        Ok(())
    }

    /// `None` ripristina il limite predefinito.
    pub fn set_limit(&mut self, sys: &Sys, watts: Option<u32>) -> HwResult<()> {
        if pci_device(sys).is_none() {
            return Err(HwError::unsupported("GPU NVIDIA"));
        }
        let what = "limite di potenza";
        let limit = self
            .with(sys, |g| g.limit())
            .map_err(|e| hw_error(what, e))?;
        let value = watts.unwrap_or(limit.default);
        if !(limit.min..=limit.max).contains(&value) {
            return Err(HwError::invalid(format!(
                "{what}: {value} W fuori dall'intervallo {}–{} W",
                limit.min, limit.max
            )));
        }
        self.with(sys, |g| g.set_limit(value))
            .map_err(|e| hw_error(what, e))?;
        self.mark_applied();
        Ok(())
    }
}

impl From<Limit> for GpuPowerLimit {
    fn from(l: Limit) -> Self {
        Self {
            current: l.current,
            min: l.min,
            max: l.max,
            default: l.default,
        }
    }
}

fn read(gpu: &crate::nvml::Gpu) -> NvResult<Sample> {
    let temp_c = gpu.temperature()?;
    let limit = gpu.limit().ok();
    let (used, total) = gpu.memory_mb().unwrap_or_default();
    let (core, memory) = (gpu.offset(Clock::Core).ok(), gpu.offset(Clock::Memory).ok());
    Ok(Sample {
        info: Some(NvidiaInfo {
            name: gpu.name().unwrap_or_else(|| "NVIDIA".to_string()),
            temp_c,
            util_pct: gpu.utilization().unwrap_or(0.0),
            power_w: gpu.power_w().unwrap_or(0.0),
            clock_mhz: gpu.core_clock().unwrap_or(0.0),
            mem_clock_mhz: gpu.memory_clock().unwrap_or(0.0),
            mem_used_mb: used,
            mem_total_mb: total,
            power_limit_w: limit.map_or(0.0, |l| l.current as f32),
            max_power_limit_w: limit.map_or(0.0, |l| l.max as f32),
        }),
        offsets: core
            .zip(memory)
            .map(|(c, m)| GpuOffsets { base: c, memory: m }),
        // Molti portatili dichiarano un intervallo nullo: non è regolabile.
        limit: limit.filter(|l| l.min < l.max),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nvml::fake::{self, driver};
    use crate::sysfs::TempRoot;

    const DEV: &str = "/sys/bus/pci/devices/0000:01:00.0";

    fn gpu(status: &str, control: &str) -> TempRoot {
        let r = TempRoot::new();
        r.put(&format!("{PCI}/0000:00:02.0/vendor"), "0x1002")
            .put(&format!("{PCI}/0000:00:02.0/class"), "0x030000")
            .put(&format!("{DEV}/vendor"), "0x10de")
            .put(&format!("{DEV}/class"), "0x030200")
            .put(&format!("{DEV}/power/runtime_status"), status)
            .put(&format!("{DEV}/power/control"), control);
        r
    }

    #[test]
    fn a_suspended_gpu_is_never_touched() {
        let r = gpu("suspended", "auto");
        let mut nv = Nvidia::with_nvml(fake::nvml());
        let start = Instant::now();
        for i in 0..100 {
            let sample = nv.sample(
                &Sys::new(r.path()),
                start + Duration::from_secs(i * 2),
                false,
            );
            assert!(sample.info.is_none());
        }
        assert_eq!(driver(|d| d.inits), 0);
    }

    #[test]
    fn a_gpu_that_can_sleep_is_read_rarely_and_released() {
        let r = gpu("active", "auto");
        let sys = Sys::new(r.path());
        let mut nv = Nvidia::with_nvml(fake::nvml());
        let start = Instant::now();
        for i in 0..30 {
            assert!(nv
                .sample(&sys, start + Duration::from_secs(i * 2), false)
                .info
                .is_some());
            assert_eq!(
                driver(|d| d.open),
                0,
                "nessuna sessione tra una lettura e l'altra"
            );
        }
        assert_eq!(driver(|d| d.inits), 3, "60 secondi, una lettura ogni 20");
    }

    #[test]
    fn session_closes_when_nobody_reads() {
        let r = gpu("active", "on");
        let sys = Sys::new(r.path());
        let mut nv = Nvidia::with_nvml(fake::nvml());
        let start = Instant::now();
        nv.sample(&sys, start, false);
        nv.idle(start + Duration::from_secs(2), false);
        assert_eq!(driver(|d| d.open), 1);
        nv.idle(start + Duration::from_secs(11), true);
        assert_eq!(driver(|d| d.open), 1, "gli offset attivi vanno conservati");
        nv.idle(start + Duration::from_secs(11), false);
        assert_eq!(driver(|d| d.open), 0);
    }

    #[test]
    fn driver_reload_asks_for_a_restore() {
        let r = gpu("active", "on");
        let sys = Sys::new(r.path());
        let mut nv = Nvidia::with_nvml(fake::nvml());
        assert!(!nv.needs_restore());
        nv.set_offsets(
            &sys,
            GpuOffsets {
                base: 100,
                memory: 200,
            },
        )
        .unwrap();
        assert!(!nv.needs_restore());
        driver(|d| d.error = 9);
        assert!(nv.sample(&sys, Instant::now(), true).info.is_none());
        driver(|d| d.error = 0);
        nv.sample(&sys, Instant::now(), true);
        assert!(nv.needs_restore());
    }

    #[test]
    fn power_limit_respects_the_range() {
        let r = gpu("active", "on");
        let sys = Sys::new(r.path());
        let mut nv = Nvidia::with_nvml(fake::nvml());
        nv.set_limit(&sys, Some(140)).unwrap();
        assert_eq!(driver(|d| d.limit_mw), 140_000);
        assert!(nv.set_limit(&sys, Some(300)).is_err());
        assert_eq!(driver(|d| d.limit_mw), 140_000);
        nv.set_limit(&sys, None).unwrap();
        assert_eq!(driver(|d| d.limit_mw), 160_000);
    }

    #[test]
    fn missing_gpu() {
        let r = TempRoot::new();
        let sys = Sys::new(r.path());
        assert_eq!(power(&sys), Power::Absent);
        let mut nv = Nvidia::with_nvml(fake::nvml());
        assert!(nv.sample(&sys, Instant::now(), false).info.is_none());
        assert!(nv
            .set_offsets(&sys, GpuOffsets::default())
            .unwrap_err()
            .is_unsupported());
        assert_eq!(driver(|d| d.inits), 0);
    }

    #[test]
    fn allow_sleep_covers_the_whole_card_only() {
        let r = gpu("active", "on");
        r.put(&format!("{PCI}/0000:01:00.1/power/control"), "on")
            .put(&format!("{PCI}/0000:02:00.0/power/control"), "on");
        let sys = Sys::new(r.path());
        allow_sleep(&sys).unwrap();
        let control = |dev: &str| r.get(&format!("{PCI}/{dev}/power/control"));
        assert_eq!(control("0000:01:00.0"), "auto");
        assert_eq!(control("0000:01:00.1"), "auto");
        assert_eq!(control("0000:02:00.0"), "on");
        assert_eq!(power(&sys), Power::Lazy);
    }
}
