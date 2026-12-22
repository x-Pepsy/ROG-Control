use std::fs;
use std::io::{Error, ErrorKind};
use std::sync::Arc;

use super::attrs::{FW_ATTRS, WMI};
use super::*;
use crate::sysfs::{FakeKernel, TempRoot};

const PROFILE: &str = "/sys/firmware/acpi/platform_profile";
const CURVE: &str = "/sys/class/hwmon/hwmon5";
const BAT: &str = "/sys/class/power_supply/BAT0";
const AC: &str = "/sys/class/power_supply/ADP0";

/// Riproduce i comportamenti di asus-wmi/asus-armoury verificati nei sorgenti
/// del kernel, compreso il firmware che ricarica i limiti col profilo.
struct AsusKernel;

impl FakeKernel for AsusKernel {
    fn before_write(&self, sys: &Sys, path: &str, value: &str) -> std::io::Result<()> {
        let n: i64 = value.parse().unwrap_or(-1);
        let error = |kind: ErrorKind| Err(Error::from(kind));
        if path.ends_with("gpu_mux_mode/current_value")
            && value == "0"
            && attrs::DGPU_DISABLE.read_bool(sys) == Some(true)
        {
            return error(ErrorKind::ResourceBusy);
        }
        if path.ends_with("dgpu_disable/current_value")
            && value == "1"
            && attrs::GPU_MUX.read(sys).as_deref() == Some("0")
        {
            return error(ErrorKind::ResourceBusy);
        }
        if path.ends_with("nv_dynamic_boost") && !(5..=25).contains(&n)
            || path.ends_with("nv_temp_target") && !(75..=87).contains(&n)
        {
            return error(ErrorKind::InvalidInput);
        }
        Ok(())
    }

    fn after_write(&self, sys: &Sys, path: &str, value: &str) {
        if path == PROFILE || (path.ends_with("_enable") && value == "2") {
            // throttle_thermal_policy_write()
            for fan in 1..=2 {
                let _ = fs::write(sys.path(format!("{CURVE}/pwm{fan}_enable")), "2");
            }
            let _ = fs::write(sys.path("/firmware_limits"), "auto");
        }
        if path.contains("/ppt_") {
            let _ = fs::write(sys.path("/firmware_limits"), "custom");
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
    .put("/firmware_limits", "auto")
    .put(&format!("{BAT}/type"), "Battery")
    .put(&format!("{BAT}/capacity"), "70")
    .put(&format!("{BAT}/charge_control_end_threshold"), "100")
    .put(&format!("{AC}/type"), "Mains")
    .put(&format!("{AC}/online"), "1")
    .put("/sys/class/hwmon/hwmon4/name", "asus")
    .put(&format!("{CURVE}/name"), "asus_custom_fan_curve");
    for fan in 1..=2 {
        r.put(&format!("/sys/class/hwmon/hwmon4/fan{fan}_input"), "2400");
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

fn clock(seconds: u64, suspended: u64) -> Clock {
    use std::sync::OnceLock;
    static START: OnceLock<Instant> = OnceLock::new();
    Clock {
        now: *START.get_or_init(Instant::now) + Duration::from_secs(seconds),
        suspended: Duration::from_secs(suspended),
    }
}

fn boot(r: &TempRoot) -> Hardware {
    let mut hw = Hardware::new(
        Sys::new(r.path()).with_kernel(Arc::new(AsusKernel)),
        clock(0, 0),
    );
    assert_eq!(hw.restore(&Domain::ALL), []);
    hw
}

fn enabled(r: &TempRoot, fan: u8) -> bool {
    r.get(&format!("{CURVE}/pwm{fan}_enable")) == "1"
}

fn curve(fan: u8) -> Vec<CurvePoint> {
    fans::default_curve(fan)
}

fn wmi(r: &TempRoot, name: &str) -> String {
    r.get(&format!("{WMI}/{name}"))
}

fn manual() -> ManualProfile {
    ManualProfile {
        fans: vec![
            FanCurve {
                fan: 1,
                points: curve(1),
            },
            FanCurve {
                fan: 2,
                points: curve(2),
            },
        ],
        ppt: Some(PptLimits {
            spl: 60,
            sppt: 70,
            fppt: 80,
        }),
        nv: Some(NvLimits {
            temp_target: 87,
            dynamic_boost: 25,
        }),
    }
}

fn remove(r: &TempRoot, path: &str) {
    fs::remove_file(r.path().join(path.trim_start_matches('/'))).unwrap();
}

#[test]
fn first_start_changes_nothing() {
    let r = laptop();
    r.put(&format!("{CURVE}/pwm1_enable"), "1"); // impostata da un altro programma
    let hw = boot(&r);
    assert_eq!(hw.config, DaemonConfig::default());
    assert!(enabled(&r, 1));
    assert_eq!(wmi(&r, "ppt_pl1_spl"), "5");
    assert!(!r.path().join("var/lib/rog-control/config.json").exists());
}

#[test]
fn auto_on_one_fan_keeps_the_other_curve() {
    let r = laptop();
    let mut hw = boot(&r);
    hw.set_fan_curve(1, curve(1), true).unwrap();
    hw.set_fan_curve(2, curve(2), true).unwrap();
    hw.set_fan_curve(2, Vec::new(), false).unwrap();
    assert!(enabled(&r, 1), "la curva CPU deve restare attiva");
    assert!(!enabled(&r, 2));
}

#[test]
fn mode_change_keeps_custom_curves() {
    let r = laptop();
    let mut hw = boot(&r);
    hw.set_fan_curve(1, curve(1), true).unwrap();
    hw.set_operating_mode("silent").unwrap();
    assert_eq!(r.get(PROFILE), "quiet");
    assert!(enabled(&r, 1));
}

#[test]
fn manual_profile_survives_reboot_and_retries() {
    let r = laptop();
    let mut hw = boot(&r);
    hw.save_manual_profile("ac", manual()).unwrap();
    assert_eq!(wmi(&r, "ppt_pl1_spl"), "5", "salvare non applica");
    hw.set_operating_mode("manual").unwrap();

    let mut hw = boot(&r);
    hw.restore(&[Domain::Power, Domain::GpuClocks]);
    assert_eq!(wmi(&r, "nv_temp_target"), "87");
    assert_eq!(wmi(&r, "nv_dynamic_boost"), "25");
    assert_eq!(wmi(&r, "ppt_pl1_spl"), "60");
    assert!(enabled(&r, 1) && enabled(&r, 2));
}

#[test]
fn power_source_change_switches_the_manual_profile() {
    let r = laptop();
    let mut hw = boot(&r);
    hw.save_manual_profile("ac", manual()).unwrap();
    let battery = ManualProfile {
        ppt: Some(PptLimits {
            spl: 30,
            sppt: 35,
            fppt: 40,
        }),
        ..Default::default()
    };
    hw.save_manual_profile("battery", battery).unwrap();
    hw.set_operating_mode("manual").unwrap();

    r.put(&format!("{AC}/online"), "0");
    let domains = hw.tick(clock(2, 0));
    assert_eq!(domains, [Domain::Power]);
    assert_eq!(hw.restore(&domains), []);
    assert_eq!(wmi(&r, "ppt_pl1_spl"), "30");
    assert!(!enabled(&r, 1) && !enabled(&r, 2));
    assert_eq!(hw.tick(clock(4, 0)), []);
}

#[test]
fn resume_restores_everything() {
    let r = laptop();
    let mut hw = boot(&r);
    hw.set_fan_curve(1, curve(1), true).unwrap();
    r.put(&format!("{CURVE}/pwm1_enable"), "2"); // persa in sospensione
    assert_eq!(hw.tick(clock(2, 0)), []);
    let domains = hw.tick(clock(4, 3600));
    assert_eq!(domains, Domain::ALL);
    hw.restore(&domains);
    assert!(enabled(&r, 1));
}

#[test]
fn external_profile_change_is_adopted() {
    let r = laptop();
    let mut hw = boot(&r);
    hw.save_manual_profile("ac", manual()).unwrap();
    hw.set_operating_mode("manual").unwrap();
    r.put(PROFILE, "quiet"); // Fn+F5
    let domains = hw.tick(clock(40, 0));
    hw.restore(&domains);
    assert!(!hw.config.manual_enabled);
    assert_eq!(hw.config.operating_mode.as_deref(), Some("silent"));
    assert_eq!(
        r.get("/firmware_limits"),
        "auto",
        "i limiti manuali vanno rimossi"
    );
    assert!(!enabled(&r, 1));
}

#[test]
fn automatic_profile_change_after_unplugging_is_reverted() {
    let r = laptop();
    let mut hw = boot(&r);
    hw.set_operating_mode("turbo").unwrap();
    r.put(&format!("{AC}/online"), "0");
    let d = hw.tick(clock(100, 0));
    hw.restore(&d);
    r.put(PROFILE, "balanced"); // power-profiles-daemon
    let d = hw.tick(clock(104, 0));
    hw.restore(&d);
    assert_eq!(r.get(PROFILE), "performance");
    assert_eq!(hw.config.operating_mode.as_deref(), Some("turbo"));

    r.put(PROFILE, "balanced"); // più tardi è una scelta dell'utente
    let d = hw.tick(clock(160, 0));
    hw.restore(&d);
    assert_eq!(hw.config.operating_mode.as_deref(), Some("windows"));
}

#[test]
fn ppt_auto_never_writes_a_real_limit() {
    let r = laptop();
    let mut hw = boot(&r);
    hw.set_ppt(Some(PptLimits {
        spl: 40,
        sppt: 50,
        fppt: 60,
    }))
    .unwrap();
    assert_eq!(r.get("/firmware_limits"), "custom");
    hw.set_fan_curve(1, curve(1), true).unwrap();
    hw.set_ppt(None).unwrap();
    assert_eq!(r.get("/firmware_limits"), "auto");
    assert_ne!(
        wmi(&r, "ppt_pl1_spl"),
        "5",
        "5 W è un limite reale, non \"auto\""
    );
    assert!(
        enabled(&r, 1),
        "riscrivere il profilo non deve perdere le curve"
    );
}

#[test]
fn ppt_order_is_checked() {
    let r = laptop();
    let mut hw = boot(&r);
    assert!(hw
        .set_ppt(Some(PptLimits {
            spl: 80,
            sppt: 40,
            fppt: 60
        }))
        .is_err());
    assert_eq!(wmi(&r, "ppt_pl1_spl"), "5");
}

#[test]
fn manual_works_without_nvidia_attributes() {
    let r = laptop();
    let mut hw = boot(&r);
    hw.save_manual_profile("ac", manual()).unwrap();
    for a in ["nv_temp_target", "nv_dynamic_boost"] {
        remove(&r, &format!("{WMI}/{a}"));
    }
    hw.set_operating_mode("manual").unwrap();
    hw.set_operating_mode("turbo").unwrap();
    assert!(!hw.config.manual_enabled);
    assert!(!enabled(&r, 1) && !enabled(&r, 2));
}

#[test]
fn failed_mode_change_keeps_previous_mode() {
    let r = laptop();
    let mut hw = boot(&r);
    hw.set_operating_mode("silent").unwrap();
    remove(&r, PROFILE);
    r.put(&format!("{PROFILE}/x"), ""); // una directory: la scrittura fallisce
    assert!(hw.set_operating_mode("turbo").is_err());
    assert!(hw.set_operating_mode("manual").is_err());
    assert_eq!(hw.config.operating_mode.as_deref(), Some("silent"));
    assert!(!hw.config.manual_enabled);
}

#[test]
fn missing_driver_is_retried() {
    let r = laptop();
    let mut hw = boot(&r);
    hw.set_fan_curve(1, curve(1), true).unwrap();
    hw.set_charge_limit(80).unwrap();
    r.put(&format!("{CURVE}/name"), "altro");
    remove(&r, &format!("{BAT}/charge_control_end_threshold"));

    let mut hw = Hardware::new(
        Sys::new(r.path()).with_kernel(Arc::new(AsusKernel)),
        clock(0, 0),
    );
    let pending: Vec<Domain> = hw.restore(&Domain::ALL).into_iter().map(|p| p.0).collect();
    assert_eq!(pending, [Domain::Power, Domain::Charge]);

    r.put(&format!("{CURVE}/name"), "asus_custom_fan_curve");
    r.put(&format!("{BAT}/charge_control_end_threshold"), "100");
    r.put(&format!("{CURVE}/pwm1_enable"), "2");
    assert_eq!(hw.restore(&pending), []);
    assert!(enabled(&r, 1));
    assert_eq!(r.get(&format!("{BAT}/charge_control_end_threshold")), "80");
}

#[test]
fn unsafe_saved_curve_is_discarded() {
    let r = laptop();
    let stopped: Vec<String> = (0..8)
        .map(|i| format!(r#"{{"temp":{},"pwm":0}}"#, 40 + i))
        .collect();
    r.put(
        CONFIG_PATH,
        &format!(
            r#"{{ "version": 2, "fans": [{{ "fan": 1, "points": [{}] }}] }}"#,
            stopped.join(",")
        ),
    );
    let hw = boot(&r);
    assert!(hw.config.fans.is_empty());
    assert!(!enabled(&r, 1));
}

#[test]
fn gpu_mode_steps_respect_kernel_order() {
    let r = laptop();
    let mut hw = boot(&r);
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
        assert_eq!(hw.state().gpu.mode, mode);
    }
}

#[test]
fn dynamic_boost_never_goes_below_the_kernel_minimum() {
    let r = laptop();
    boot(&r)
        .set_nv_limits(Some(NvLimits {
            temp_target: 80,
            dynamic_boost: 0,
        }))
        .unwrap();
    assert_eq!(wmi(&r, "nv_dynamic_boost"), "5");
}

#[test]
fn changes_in_manual_mode_edit_the_active_profile() {
    let r = laptop();
    let mut hw = boot(&r);
    hw.set_operating_mode("manual").unwrap();
    let ppt = PptLimits {
        spl: 40,
        sppt: 50,
        fppt: 60,
    };
    hw.set_ppt(Some(ppt)).unwrap();
    assert_eq!(wmi(&r, "ppt_pl1_spl"), "40");
    assert_eq!(hw.config.manual_ac.ppt, Some(ppt));
    assert_eq!(hw.config.ppt, None);
    assert_eq!(hw.state().ppt.custom, Some(ppt));
}

const EPP: &str = "/sys/devices/system/cpu/cpufreq/policy0/energy_performance_preference";
const NCT: &str = "/sys/class/hwmon/hwmon3";
const NVIDIA: &str = "/sys/bus/pci/devices/0000:01:00.0";

/// PC con scheda madre ASUS TUF GAMING X670E-PLUS WIFI e GPU NVIDIA.
fn desktop() -> TempRoot {
    let r = TempRoot::new();
    r.put(
        "/sys/devices/virtual/dmi/id/product_name",
        "System Product Name",
    )
    .put(
        "/sys/devices/virtual/dmi/id/board_name",
        "TUF GAMING X670E-PLUS WIFI",
    )
    .put(
        "/sys/devices/virtual/dmi/id/board_vendor",
        "ASUSTeK COMPUTER INC.",
    )
    .put(
        "/etc/rog-control/device.json",
        r#"{ "fan_labels": { "2": "CPU" } }"#,
    )
    .put(EPP, "balance_performance")
    .put(
        "/sys/devices/system/cpu/cpufreq/policy0/scaling_governor",
        "powersave",
    )
    .put("/sys/class/hwmon/hwmon2/name", "asusec")
    .put("/sys/class/hwmon/hwmon2/fan1_input", "1200")
    .put("/sys/class/hwmon/hwmon2/fan1_label", "CPU_Opt")
    .put(&format!("{NCT}/name"), "nct6799")
    .put(&format!("{NVIDIA}/vendor"), "0x10de")
    .put(&format!("{NVIDIA}/class"), "0x030000")
    .put(&format!("{NVIDIA}/power/control"), "on")
    .put(&format!("{NVIDIA}/power/runtime_status"), "active");
    for fan in 1..=2 {
        r.put(&format!("{NCT}/fan{fan}_input"), "800");
        r.put(&format!("{NCT}/pwm{fan}_enable"), "5");
        for (i, pwm) in [70, 100, 160, 255, 255].iter().enumerate() {
            r.put(
                &format!("{NCT}/pwm{fan}_auto_point{}_pwm", i + 1),
                &pwm.to_string(),
            );
            r.put(
                &format!("{NCT}/pwm{fan}_auto_point{}_temp", i + 1),
                &format!("{}000", 40 + i * 12),
            );
        }
    }
    r
}

fn boot_desktop(r: &TempRoot) -> Hardware {
    let mut hw = Hardware::new(Sys::new(r.path()), clock(0, 0));
    hw.nvidia = Nvidia::with_nvml(crate::nvml::fake::nvml());
    assert_eq!(hw.restore(&Domain::ALL), []);
    hw
}

#[test]
fn desktop_state_shows_only_what_exists() {
    let r = desktop();
    let state = boot_desktop(&r).state();
    assert_eq!(state.system.model, "TUF GAMING X670E-PLUS WIFI");
    assert!(state.ac_online);
    assert!(state.battery.is_none() && state.keyboard.is_none() && state.backlight.is_none());
    assert!(!state.limits.ppt_supported && !state.gpu.nv_limits_supported);
    assert!(!state.gpu.mux_available && !state.gpu.dgpu_available);
    assert_eq!(state.operating_mode, "windows");
    let labels: Vec<_> = state
        .fans
        .iter()
        .map(|f| (f.label.as_str(), f.controllable))
        .collect();
    assert_eq!(
        labels,
        [("Ventola 1", true), ("CPU", true), ("CPU_Opt", false)]
    );
    assert_eq!(state.nvidia.unwrap().temp_c, 55.0);
    assert_eq!(state.gpu.power_limit.unwrap().default, 160);
}

#[test]
fn desktop_settings_survive_a_restart() {
    let r = desktop();
    let quiet: Vec<CurvePoint> = [(45, 60), (60, 90), (70, 140), (80, 255)]
        .iter()
        .map(|&(temp, pwm)| CurvePoint { temp, pwm })
        .collect();
    let mut hw = boot_desktop(&r);
    hw.set_operating_mode("silent").unwrap();
    hw.set_fan_curve(2, quiet, true).unwrap();
    hw.set_gpu_power_limit(Some(130)).unwrap();
    hw.set_gpu_offsets(GpuOffsets {
        base: 90,
        memory: 200,
    })
    .unwrap();
    assert_eq!(r.get(EPP), "balance_power");
    drop(hw);

    r.put(EPP, "performance");
    crate::nvml::fake::driver(|d| (d.core, d.mem, d.limit_mw) = (0, 0, 160_000));
    let mut hw = boot_desktop(&r);
    assert_eq!(r.get(EPP), "balance_power");
    assert_eq!(r.get(&format!("{NCT}/pwm2_auto_point1_pwm")), "60");
    let state = hw.state();
    assert_eq!(
        (state.gpu.base_clock_offset, state.gpu.memory_clock_offset),
        (90, 200)
    );
    assert_eq!(state.gpu.power_limit.unwrap().current, 130);

    hw.set_fan_curve(2, Vec::new(), false).unwrap();
    assert_eq!(
        r.get(&format!("{NCT}/pwm2_auto_point1_pwm")),
        "70",
        "curva del BIOS"
    );
    assert!(
        hw.set_fan_curve(1, curve(1), true).is_err(),
        "8 punti su un chip da 4"
    );
}

#[test]
fn nvidia_driver_reload_restores_the_offsets() {
    use crate::nvml::fake::driver;
    let r = desktop();
    let mut hw = boot_desktop(&r);
    hw.set_gpu_offsets(GpuOffsets {
        base: 90,
        memory: 0,
    })
    .unwrap();
    driver(|d| (d.error, d.core) = (9, 0)); // driver scaricato
    assert_eq!(hw.tick(clock(60, 0)), []);
    driver(|d| d.error = 0);
    assert_eq!(hw.tick(clock(120, 0)), [Domain::GpuClocks]);
    assert_eq!(hw.restore(&[Domain::GpuClocks]), []);
    assert_eq!(driver(|d| d.core), 90);
    assert_eq!(hw.tick(clock(180, 0)), []);
}

#[test]
fn eco_mode_closes_the_nvidia_session_first() {
    use crate::nvml::fake::driver;
    let r = laptop();
    r.put(&format!("{NVIDIA}/vendor"), "0x10de")
        .put(&format!("{NVIDIA}/class"), "0x030000")
        .put(&format!("{NVIDIA}/power/control"), "on");
    let mut hw = boot(&r);
    hw.nvidia = Nvidia::with_nvml(crate::nvml::fake::nvml());
    hw.set_gpu_offsets(GpuOffsets {
        base: 50,
        memory: 0,
    })
    .unwrap();
    assert_eq!(driver(|d| d.open), 1);
    hw.set_gpu_mode("eco").unwrap();
    assert_eq!(driver(|d| d.open), 0);
    // Finché è spenta non si ritenta all'infinito.
    assert_eq!(hw.restore(&[Domain::GpuClocks]), []);
}

#[test]
fn windows_mode_leaves_the_profile_to_the_system() {
    let r = laptop();
    let mut hw = boot(&r);
    hw.set_fan_curve(1, curve(1), true).unwrap();
    hw.set_operating_mode("turbo").unwrap();
    hw.set_operating_mode("windows").unwrap();
    assert_eq!(r.get(PROFILE), "balanced");

    r.put(PROFILE, "quiet"); // power-profiles-daemon
    r.put(&format!("{CURVE}/pwm1_enable"), "2"); // il driver ha perso la curva
    let domains = hw.tick(clock(30, 0));
    assert_eq!(hw.restore(&domains), []);
    assert_eq!(r.get(PROFILE), "quiet");
    assert!(enabled(&r, 1), "le curve dell'utente restano");
    assert_eq!(hw.state().operating_mode, "windows");
    assert_eq!(hw.tick(clock(32, 0)), []);

    let mut hw = boot(&r);
    assert_eq!(
        (r.get(PROFILE), hw.state().operating_mode),
        ("quiet".into(), "windows".into())
    );
}

#[test]
fn performance_mode_holds_the_balanced_profile() {
    let r = laptop();
    let mut hw = boot(&r);
    hw.set_operating_mode("performance").unwrap();
    r.put(PROFILE, "quiet"); // il firmware parte con un altro profilo
    let mut hw = boot(&r);
    assert_eq!(r.get(PROFILE), "balanced");
    assert_eq!(hw.state().operating_mode, "performance");
}

#[test]
fn optimized_gpu_mode_lets_the_dgpu_sleep() {
    let r = laptop();
    r.put(&format!("{NVIDIA}/vendor"), "0x10de")
        .put(&format!("{NVIDIA}/class"), "0x030000")
        .put(&format!("{NVIDIA}/power/control"), "on");
    let control = || r.get(&format!("{NVIDIA}/power/control"));
    let mut hw = boot(&r);
    hw.set_gpu_mode("standard").unwrap();
    assert_eq!(control(), "on");
    hw.set_gpu_mode("optimized").unwrap();
    assert_eq!(control(), "auto");
    r.put(&format!("{NVIDIA}/power/control"), "on"); // riavvio
    let mut hw = boot(&r);
    assert_eq!(control(), "auto");
    assert_eq!(hw.state().gpu.mode, "optimized");
}

#[test]
fn services_starting_after_the_daemon_do_not_change_the_mode() {
    let r = laptop();
    boot(&r).set_operating_mode("turbo").unwrap();
    let mut hw = boot(&r);
    r.put(PROFILE, "balanced"); // power-profiles-daemon si avvia dopo
    let domains = hw.tick(clock(12, 0));
    hw.restore(&domains);
    assert_eq!(r.get(PROFILE), "performance");
    assert_eq!(hw.config.operating_mode.as_deref(), Some("turbo"));
}
