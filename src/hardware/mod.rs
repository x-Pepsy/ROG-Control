//! Stato e controllo dell'hardware.
//!
//! `Hardware` ha un solo proprietario (il motore in `engine.rs`): nessun altro
//! thread legge la config o scrive su sysfs.

pub mod attrs;
mod aura;
mod display;
mod fans;
mod gpu;
mod nvidia;
mod power;
mod sensors;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::config::{self, DaemonConfig};
use crate::device;
use crate::error::{HwError, HwResult, Report};
use crate::protocol::*;
use crate::store;
use crate::sysfs::Sys;

use nvidia::Nvidia;
use power::Level;

/// Dopo un cambio di alimentazione o un risveglio, un profilo cambiato da
/// altri è quasi sempre opera di power-profiles-daemon o simili, non
/// dell'utente: in questa finestra si ripristina la modalità scelta.
const GRACE: Duration = Duration::from_secs(10);
/// Finestra analoga all'avvio, quando gli altri servizi ripristinano i propri
/// valori.
const STARTUP_GRACE: Duration = Duration::from_secs(30);
/// Ogni quanto verificare che il driver NVIDIA non sia stato ricaricato.
const NVIDIA_CHECK: Duration = Duration::from_secs(60);
/// Scarto minimo tra i due orologi per riconoscere una sospensione.
const SUSPEND_THRESHOLD: Duration = Duration::from_secs(1);

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

pub(crate) fn hwmon_by_name(sys: &Sys, name: &str) -> Option<PathBuf> {
    sys.list("/sys/class/hwmon")
        .into_iter()
        .find(|path| sys.read(path.join("name")).as_deref() == Some(name))
}

/// Gruppi di impostazioni ripristinabili separatamente.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Domain {
    /// Profilo, PPT, limiti NVIDIA e ventole: condividono gli stessi registri.
    Power,
    Charge,
    /// Offset e limite di potenza della GPU NVIDIA.
    GpuClocks,
    Toggles,
    Aura,
}

impl Domain {
    pub const ALL: [Domain; 5] = [
        Domain::Power,
        Domain::Charge,
        Domain::GpuClocks,
        Domain::Toggles,
        Domain::Aura,
    ];
}

/// Istante letto da entrambi gli orologi del kernel: `CLOCK_MONOTONIC` si
/// ferma in sospensione, `CLOCK_BOOTTIME` no.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    pub now: Instant,
    pub suspended: Duration,
}

impl Clock {
    pub fn read() -> Self {
        let get = |id| {
            let mut t = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            // SAFETY: `t` è valido per tutta la durata della chiamata.
            unsafe { libc::clock_gettime(id, &mut t) };
            Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
        };
        let monotonic = get(libc::CLOCK_MONOTONIC);
        Self {
            now: Instant::now(),
            suspended: get(libc::CLOCK_BOOTTIME).saturating_sub(monotonic),
        }
    }
}

/// Ciò che la modalità attiva richiede ai registri di potenza.
struct Desired {
    level: Option<Level>,
    fans: Vec<FanCurve>,
    ppt: Option<PptLimits>,
    nv: Option<NvLimits>,
}

pub struct Hardware {
    sys: Sys,
    config: DaemonConfig,
    aura: Option<AuraState>,
    limits: DeviceLimits,
    nvidia: Nvidia,
    /// Prossimo controllo della sessione NVIDIA.
    nvidia_check: Instant,
    cpu_prev: Option<(u64, u64)>,
    ac: bool,
    /// Ultimo profilo scritto o accettato dal demone.
    expected_profile: Option<String>,
    grace_until: Option<Instant>,
    suspended: Duration,
    /// PPT e limiti NVIDIA sono stati modificati: per tornare ad "auto" il
    /// firmware deve ricaricare i propri valori.
    ppt_applied: bool,
    nv_applied: bool,
    /// Il demone ha (o deve liberare) curve attive.
    fans_applied: bool,
}

const MODES: [&str; 5] = ["windows", "silent", "performance", "turbo", "manual"];

/// Profilo imposto da una modalità. "windows" non ne impone nessuno: decide il
/// sistema, e un cambio fatto altrove non viene né annullato né adottato.
fn level_for_mode(mode: &str) -> Option<Level> {
    match mode {
        "silent" => Some(Level::Quiet),
        "performance" => Some(Level::Balanced),
        "turbo" | "manual" => Some(Level::Performance),
        _ => None,
    }
}

fn mode_for_level(level: Level) -> &'static str {
    match level {
        Level::Quiet => "silent",
        Level::Balanced => "windows",
        Level::Performance => "turbo",
    }
}

fn clamp(value: u8, range: ValueRange) -> u8 {
    i32::from(value)
        .clamp(range.min, range.max.max(range.min))
        .clamp(0, 255) as u8
}

impl Hardware {
    pub fn new(sys: Sys, clock: Clock) -> Self {
        let config = store::load(&sys.path(CONFIG_PATH), config::parse).unwrap_or_default();
        let aura = store::load(&sys.path(AURA_STATE_PATH), |text| {
            let aura: AuraState = serde_json::from_str(text).map_err(|e| e.to_string())?;
            aura::validate(&aura).map_err(|e| e.to_string())?;
            Ok(aura)
        });
        let mut hw = Self {
            limits: device::detect(&sys),
            nvidia: Nvidia::default(),
            nvidia_check: clock.now,
            cpu_prev: sensors::cpu_times(&sys),
            ac: power::ac_online(&sys),
            expected_profile: power::current_profile(&sys),
            config,
            aura,
            grace_until: Some(clock.now + STARTUP_GRACE),
            suspended: clock.suspended,
            ppt_applied: false,
            nv_applied: false,
            fans_applied: false,
            sys,
        };
        hw.drop_unsafe_settings();
        hw
    }

    /// Scarta dalla config ciò che non supererebbe la validazione di oggi:
    /// può arrivare da una versione precedente o da una modifica a mano.
    fn drop_unsafe_settings(&mut self) {
        fn keep(what: &str, result: HwResult<()>) -> bool {
            if let Err(e) = &result {
                eprintln!("impostazione salvata ignorata ({what}): {e}");
            }
            result.is_ok()
        }
        let (sys, cfg) = (&self.sys, &mut self.config);
        cfg.fans
            .retain(|f| keep("curva ventola", fans::check(sys, f)));
        cfg.ppt = cfg.ppt.filter(|p| keep("PPT", check_ppt(p)));
        cfg.charge_limit = cfg
            .charge_limit
            .filter(|v| keep("limite di ricarica", check_charge(*v)));
        for m in [&mut cfg.manual_ac, &mut cfg.manual_battery] {
            m.fans
                .retain(|f| keep("curva manuale", fans::check(sys, f)));
            m.ppt = m.ppt.filter(|p| keep("PPT manuale", check_ppt(p)));
        }
    }

    fn save(&self) -> HwResult<()> {
        let path = self.sys.path(CONFIG_PATH);
        store::save(&path, &self.config).map_err(|e| HwError::io(&path, e))
    }

    // --- Ripristino ed eventi ---------------------------------------------

    /// Riapplica i gruppi indicati e restituisce quelli da ritentare: al boot
    /// driver e dispositivi possono non essere ancora pronti.
    pub fn restore(&mut self, domains: &[Domain]) -> Vec<(Domain, String)> {
        self.limits = device::detect(&self.sys);
        let mut pending = Vec::new();
        for &domain in domains {
            let report = match domain {
                Domain::Power => self.apply_power(),
                Domain::Charge => self.restore_one("limite di ricarica", |hw| {
                    hw.config
                        .charge_limit
                        .map(|v| power::set_charge_limit(&hw.sys, v))
                }),
                Domain::GpuClocks => self.restore_gpu_clocks(),
                Domain::Toggles => self.restore_toggles(),
                Domain::Aura => self.restore_one("Aura", |hw| {
                    hw.aura.as_ref().map(|a| aura::restore(&hw.sys, a))
                }),
            };
            if !report.is_complete() {
                let text: Vec<&str> = report.messages().map(String::as_str).collect();
                pending.push((domain, text.join("; ")));
            }
        }
        pending
    }

    fn restore_one(&self, name: &str, apply: impl FnOnce(&Self) -> Option<HwResult<()>>) -> Report {
        let mut report = Report::default();
        if let Some(result) = apply(self) {
            report.add(name, result);
        }
        report
    }

    /// Offset o limite scelti dall'utente: il driver li dimentica quando si
    /// chiude l'ultima sessione, quindi la nostra resta aperta.
    fn has_gpu_settings(&self) -> bool {
        self.config.gpu_offsets.is_some() || self.config.gpu_power_limit.is_some()
    }

    fn restore_gpu_clocks(&mut self) -> Report {
        let mut report = Report::default();
        if attrs::DGPU_DISABLE.read_bool(&self.sys) == Some(true) {
            return report;
        }
        if let Some(offsets) = self.config.gpu_offsets {
            report.add("offset GPU", self.nvidia.set_offsets(&self.sys, offsets));
        }
        if let Some(watts) = self.config.gpu_power_limit {
            report.add("potenza GPU", self.nvidia.set_limit(&self.sys, Some(watts)));
        }
        report
    }

    fn restore_toggles(&self) -> Report {
        let mut report = Report::default();
        let (sys, cfg) = (&self.sys, &self.config);
        if let Some(on) = cfg.cpu_boost {
            report.add("CPU Boost", sensors::set_cpu_boost(sys, on));
        }
        if let Some(on) = cfg.panel_overdrive {
            report.add(
                "Panel Overdrive",
                attrs::PANEL_OVERDRIVE.write(sys, u8::from(on)),
            );
        }
        if let Some(on) = cfg.boot_sound {
            report.add("suono di avvio", attrs::BOOT_SOUND.write(sys, u8::from(on)));
        }
        if cfg.gpu_mode.as_deref() == Some("optimized") {
            report.add("risparmio dGPU", nvidia::allow_sleep(sys));
        }
        report
    }

    /// Controllo periodico: cambio di alimentazione, risveglio e profilo
    /// modificato da altri programmi. Restituisce i gruppi da ripristinare.
    pub fn tick(&mut self, clock: Clock) -> Vec<Domain> {
        let resumed = clock.suspended.saturating_sub(self.suspended) > SUSPEND_THRESHOLD;
        self.suspended = clock.suspended;
        let ac = power::ac_online(&self.sys);
        let source_changed = ac != self.ac;
        self.ac = ac;

        if resumed || source_changed {
            self.grace_until = self.grace_until.max(Some(clock.now + GRACE));
        }
        if resumed {
            eprintln!("risveglio dalla sospensione: riapplico le impostazioni");
            return Domain::ALL.to_vec();
        }
        if source_changed {
            eprintln!(
                "alimentazione: {}",
                if ac { "rete elettrica" } else { "batteria" }
            );
            return vec![Domain::Power];
        }

        let current = power::current_profile(&self.sys);
        if current == self.expected_profile {
            return self.tick_nvidia(clock.now);
        }
        let in_grace = self.grace_until.is_some_and(|t| clock.now < t);
        if !in_grace {
            self.adopt_external_profile(current.as_deref());
        }
        vec![Domain::Power]
    }

    fn tick_nvidia(&mut self, now: Instant) -> Vec<Domain> {
        let keep_open = self.has_gpu_settings();
        self.nvidia.idle(now, keep_open);
        if !keep_open || now < self.nvidia_check {
            return Vec::new();
        }
        self.nvidia_check = now + NVIDIA_CHECK;
        self.nvidia.sample(&self.sys, now, true);
        if self.nvidia.needs_restore() {
            eprintln!("driver NVIDIA riavviato: riapplico le impostazioni della GPU");
            return vec![Domain::GpuClocks];
        }
        Vec::new()
    }

    /// L'utente ha cambiato profilo fuori da ROG Control (Fn+F5, desktop):
    /// la sua scelta diventa la modalità attiva.
    fn adopt_external_profile(&mut self, current: Option<&str>) {
        let Some(level) = current.and_then(Level::from_name) else {
            return;
        };
        let pinned = self
            .config
            .operating_mode
            .as_deref()
            .and_then(level_for_mode);
        if pinned.is_none() && !self.config.manual_enabled {
            return;
        }
        let mode = mode_for_level(level);
        eprintln!("profilo cambiato esternamente: modalità {mode}");
        self.config.operating_mode = Some(mode.to_string());
        self.config.manual_enabled = false;
        if let Err(e) = self.save() {
            eprintln!("salvataggio configurazione: {e}");
        }
    }

    // --- Potenza e ventole --------------------------------------------------

    fn desired(&self) -> Desired {
        let cfg = &self.config;
        let (fans, ppt, nv) = cfg.active(self.ac);
        let level = if cfg.manual_enabled {
            Some(Level::Performance)
        } else {
            cfg.operating_mode.as_deref().and_then(level_for_mode)
        };
        Desired {
            level,
            fans: fans.to_vec(),
            ppt,
            nv,
        }
    }

    /// Unico punto che scrive profilo, PPT, limiti NVIDIA e ventole.
    ///
    /// L'ordine conta: il profilo fa ricaricare i limiti al firmware e
    /// disattiva le curve, quindi va per primo e le ventole per ultime.
    fn apply_power(&mut self) -> Report {
        let want = self.desired();
        let sys = &self.sys;
        let mut report = Report::default();

        if let Some(level) = want.level {
            report.add("profilo", power::write_level(sys, level));
        }
        let reset_ppt = self.ppt_applied && want.ppt.is_none();
        let reset_nv = self.nv_applied && want.nv.is_none();
        if reset_ppt || reset_nv {
            report.add("ripristino limiti", reset_limits(sys, want.level.is_none()));
        }
        if let Some(ppt) = want.ppt {
            report.add("PPT", write_ppt(sys, &self.limits, ppt));
        }
        if let Some(nv) = want.nv {
            report.add("limiti NVIDIA", write_nv(sys, &self.limits, nv));
        }
        report.merge(fans::apply(sys, &want.fans, self.fans_applied));

        self.ppt_applied = want.ppt.is_some();
        self.nv_applied = want.nv.is_some();
        self.fans_applied = !want.fans.is_empty();
        self.expected_profile = power::current_profile(&self.sys);
        report
    }

    /// Modifica la config e la applica; se l'hardware rifiuta, torna allo
    /// stato precedente sia in memoria sia nei registri.
    fn change_power(&mut self, edit: impl FnOnce(&mut DaemonConfig)) -> HwResult<()> {
        let previous = self.config.clone();
        edit(&mut self.config);
        if let Err(e) = self.apply_power().into_result() {
            self.config = previous;
            for message in self.apply_power().messages() {
                eprintln!("ripristino dopo un errore: {message}");
            }
            return Err(e);
        }
        self.save()
    }

    pub fn set_operating_mode(&mut self, mode: &str) -> HwResult<()> {
        if !MODES.contains(&mode) {
            return Err(HwError::invalid(format!(
                "modalità operativa non valida: {mode}"
            )));
        }
        if power::profile(&self.sys).choices.is_empty() {
            return Err(HwError::unsupported("profilo energetico"));
        }
        if mode == "windows" && self.desired().level.is_some() {
            // Si riparte dal profilo bilanciato, poi il sistema è libero.
            power::write_level(&self.sys, Level::Balanced)?;
        }
        self.change_power(|cfg| {
            cfg.manual_enabled = mode == "manual";
            cfg.operating_mode = Some(mode.to_string());
        })
    }

    pub fn set_manual_enabled(&mut self, enabled: bool) -> HwResult<()> {
        match (enabled, self.config.manual_enabled) {
            (true, _) => self.set_operating_mode("manual"),
            (false, true) => self.set_operating_mode("windows"),
            (false, false) => Ok(()),
        }
    }

    pub fn save_manual_profile(&mut self, source: &str, profile: ManualProfile) -> HwResult<()> {
        profile
            .fans
            .iter()
            .try_for_each(|f| fans::check(&self.sys, f))?;
        let profile = ManualProfile {
            ppt: profile.ppt.map(|p| self.checked_ppt(p)).transpose()?,
            nv: profile.nv.map(|n| self.clamped_nv(n)),
            ..profile
        };
        let ac = match source {
            "ac" => true,
            "battery" => false,
            other => return Err(HwError::invalid(format!("sorgente non valida: {other}"))),
        };
        let edit = move |cfg: &mut DaemonConfig| {
            if ac {
                cfg.manual_ac = profile;
            } else {
                cfg.manual_battery = profile;
            }
        };
        if self.config.manual_enabled && ac == self.ac {
            self.change_power(edit)
        } else {
            edit(&mut self.config);
            self.save()
        }
    }

    pub fn set_fan_curve(
        &mut self,
        fan: u8,
        points: Vec<CurvePoint>,
        enabled: bool,
    ) -> HwResult<()> {
        if !self.fans().iter().any(|f| f.fan == fan && f.controllable) {
            return Err(HwError::unsupported(format!("controllo ventola {fan}")));
        }
        if enabled {
            fans::check(
                &self.sys,
                &FanCurve {
                    fan,
                    points: points.clone(),
                },
            )?;
        } else {
            self.fans_applied = true;
        }
        let ac = self.ac;
        self.change_power(|cfg| cfg.active_mut(ac).set_fan(fan, enabled.then_some(points)))
    }

    pub fn set_ppt(&mut self, limits: Option<PptLimits>) -> HwResult<()> {
        let limits = limits.map(|l| self.checked_ppt(l)).transpose()?;
        let ac = self.ac;
        self.change_power(|cfg| *cfg.active_mut(ac).ppt = limits)
    }

    pub fn set_nv_limits(&mut self, limits: Option<NvLimits>) -> HwResult<()> {
        if limits.is_some() && !attrs::NV_TEMP.supported(&self.sys) {
            return Err(HwError::unsupported("limiti NVIDIA"));
        }
        let limits = limits.map(|l| self.clamped_nv(l));
        let ac = self.ac;
        self.change_power(|cfg| *cfg.active_mut(ac).nv = limits)
    }

    fn checked_ppt(&self, p: PptLimits) -> HwResult<PptLimits> {
        if !self.limits.ppt_supported {
            return Err(HwError::unsupported("limiti CPU"));
        }
        let mut p = PptLimits {
            spl: clamp(p.spl, self.limits.ppt_spl),
            sppt: clamp(p.sppt, self.limits.ppt_sppt),
            fppt: clamp(p.fppt, self.limits.ppt_fppt),
        };
        if !self.limits.fppt_supported {
            p.fppt = p.fppt.max(p.sppt);
        }
        check_ppt(&p)?;
        Ok(p)
    }

    fn clamped_nv(&self, n: NvLimits) -> NvLimits {
        NvLimits {
            temp_target: clamp(n.temp_target, self.limits.gpu_temp),
            dynamic_boost: clamp(n.dynamic_boost, self.limits.gpu_boost),
        }
    }

    // --- Altre impostazioni ---------------------------------------------------

    pub fn set_gpu_offsets(&mut self, offsets: GpuOffsets) -> HwResult<()> {
        let (base, mem) = (self.limits.gpu_base, self.limits.gpu_mem);
        let offsets = GpuOffsets {
            base: offsets.base.clamp(base.min, base.max),
            memory: offsets.memory.clamp(mem.min, mem.max),
        };
        self.nvidia.set_offsets(&self.sys, offsets)?;
        self.config.gpu_offsets = (offsets != GpuOffsets::default()).then_some(offsets);
        self.save()
    }

    pub fn set_gpu_power_limit(&mut self, watts: Option<u32>) -> HwResult<()> {
        self.nvidia.set_limit(&self.sys, watts)?;
        self.config.gpu_power_limit = watts;
        self.save()
    }

    pub fn set_gpu_mode(&mut self, mode: &str) -> HwResult<()> {
        // Una sessione aperta terrebbe in uso la dGPU da spegnere.
        self.nvidia.release();
        gpu::set_mode(&self.sys, mode)?;
        if mode == "optimized" {
            nvidia::allow_sleep(&self.sys)?;
        }
        self.config.gpu_mode = Some(mode.to_string());
        self.save()
    }

    pub fn set_charge_limit(&mut self, value: u8) -> HwResult<()> {
        check_charge(value)?;
        power::set_charge_limit(&self.sys, value)?;
        self.config.charge_limit = Some(value);
        self.save()
    }

    pub fn set_panel_overdrive(&mut self, on: bool) -> HwResult<()> {
        attrs::PANEL_OVERDRIVE.write(&self.sys, u8::from(on))?;
        self.config.panel_overdrive = Some(on);
        self.save()
    }

    pub fn set_boot_sound(&mut self, on: bool) -> HwResult<()> {
        attrs::BOOT_SOUND.write(&self.sys, u8::from(on))?;
        self.config.boot_sound = Some(on);
        self.save()
    }

    pub fn set_cpu_boost(&mut self, on: bool) -> HwResult<()> {
        sensors::set_cpu_boost(&self.sys, on)?;
        self.config.cpu_boost = Some(on);
        self.save()
    }

    // Le luminosità non vengono salvate: tra un avvio e l'altro le conserva
    // systemd-backlight, che conosce anche i cambi fatti con i tasti Fn.

    pub fn set_kbd_brightness(&mut self, value: u8) -> HwResult<()> {
        display::set_keyboard(&self.sys, value)
    }

    pub fn set_display_brightness(&mut self, percent: u8) -> HwResult<()> {
        display::set_backlight(&self.sys, percent)
    }

    pub fn set_aura(&mut self, aura: AuraState) -> HwResult<()> {
        aura::apply(&self.sys, &aura)?;
        let path = self.sys.path(AURA_STATE_PATH);
        store::save(&path, &aura).map_err(|e| HwError::io(&path, e))?;
        self.aura = Some(aura);
        Ok(())
    }

    // --- Lettura ----------------------------------------------------------------

    fn fans(&self) -> Vec<FanState> {
        let mut fans = fans::states(&self.sys, self.config.active(self.ac).0);
        for fan in &mut fans {
            if let Some(label) = self.limits.fan_labels.get(&fan.fan) {
                fan.label = label.clone();
            }
        }
        fans
    }

    fn operating_mode(&self, profile: &ProfileState) -> String {
        if self.config.manual_enabled {
            return "manual".to_string();
        }
        let level = Level::from_name(&profile.current);
        match self.config.operating_mode.as_deref() {
            // La scelta dell'utente vale finché l'hardware la rispecchia.
            Some(mode) if level_for_mode(mode).is_none_or(|l| level.is_none_or(|c| c == l)) => {
                mode.to_string()
            }
            _ => level.map_or("windows", mode_for_level).to_string(),
        }
    }

    pub fn state(&mut self) -> State {
        let keep_open = self.has_gpu_settings();
        let nvidia = self
            .nvidia
            .sample(&self.sys, Instant::now(), keep_open)
            .clone();
        let sys = &self.sys;
        let aura_device = aura::find(sys).map(|(kind, _)| aura::describe(kind));
        let (_, ppt, nv) = self.config.active(self.ac);
        let profile = power::profile(sys);
        let cpu_now = sensors::cpu_times(sys);
        let usage_pct = match (self.cpu_prev, cpu_now) {
            (Some(prev), Some(now)) => sensors::cpu_usage_pct(prev, now),
            _ => 0.0,
        };
        self.cpu_prev = cpu_now;

        State {
            system: sensors::system_info(sys),
            cpu: CpuState {
                freq_mhz: sensors::cpu_freq_mhz(sys),
                usage_pct,
            },
            memory: sensors::memory_state(sys),
            storage: sensors::storage_state(),
            ac_online: self.ac,
            keyboard: display::keyboard(sys),
            aura: aura_device
                .as_ref()
                .map(|_| self.aura.clone().unwrap_or_default()),
            aura_device,
            fans: self.fans(),
            operating_mode: self.operating_mode(&profile),
            profile,
            battery: power::battery(sys),
            gpu: gpu::state(sys, &self.config, nv, nvidia::power(sys), &nvidia),
            ppt: PptState { custom: ppt },
            manual: ManualState {
                enabled: self.config.manual_enabled,
                source: power::source_name(self.ac).to_string(),
                ac: self.config.manual_ac.clone(),
                battery: self.config.manual_battery.clone(),
            },
            limits: self.limits.clone(),
            backlight: display::backlight(sys),
            temps: sensors::temps(sys),
            nvidia: nvidia.info,
        }
    }
}

fn check_ppt(p: &PptLimits) -> HwResult<()> {
    if p.spl > p.sppt || p.sppt > p.fppt {
        return Err(HwError::invalid(format!(
            "i limiti devono rispettare SPL ≤ SPPT ≤ FPPT (ricevuti {}, {}, {} W)",
            p.spl, p.sppt, p.fppt
        )));
    }
    Ok(())
}

fn check_charge(value: u8) -> HwResult<()> {
    if (20..=100).contains(&value) {
        Ok(())
    } else {
        Err(HwError::invalid(format!(
            "limite di ricarica non valido: {value}%"
        )))
    }
}

fn write_ppt(sys: &Sys, limits: &DeviceLimits, p: PptLimits) -> HwResult<()> {
    if !limits.ppt_supported {
        return Err(HwError::unsupported("limiti CPU"));
    }
    attrs::PPT_SPL.write(sys, clamp(p.spl, limits.ppt_spl))?;
    attrs::PPT_SPPT.write(sys, clamp(p.sppt, limits.ppt_sppt))?;
    if limits.fppt_supported {
        attrs::PPT_FPPT.write(sys, clamp(p.fppt, limits.ppt_fppt))?;
    }
    Ok(())
}

fn write_nv(sys: &Sys, limits: &DeviceLimits, n: NvLimits) -> HwResult<()> {
    attrs::NV_TEMP.write(sys, clamp(n.temp_target, limits.gpu_temp))?;
    attrs::NV_BOOST.write(sys, clamp(n.dynamic_boost, limits.gpu_boost))
}

/// Torna ai limiti del firmware. Con `asus-armoury` si riscrivono i valori
/// predefiniti dichiarati; negli attributi storici non esiste un valore
/// "auto" (5 W sarebbe un limite reale), quindi si riscrive il profilo
/// termico, che fa ricaricare al firmware i propri limiti.
fn reset_limits(sys: &Sys, rewrite: bool) -> HwResult<()> {
    if rewrite {
        power::rewrite_profile(sys)?;
    }
    for attr in [
        attrs::PPT_SPL,
        attrs::PPT_SPPT,
        attrs::PPT_FPPT,
        attrs::NV_TEMP,
        attrs::NV_BOOST,
    ] {
        attr.write_default(sys)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
