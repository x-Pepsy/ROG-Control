//! Interfaccia vera, disegnata senza schermo, collegata a un demone finto.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::driver::Session;
use gpui_kit::*;
use rog_control::protocol::*;
use rog_control_gui::{Assets, Transport};

#[derive(Default)]
struct Shared {
    state: State,
    commands: Vec<Command>,
    /// Risposta di errore a ogni richiesta.
    offline: Option<String>,
    reads: u32,
}

#[derive(Clone)]
pub struct Daemon(Arc<Mutex<Shared>>);

impl Daemon {
    pub fn new(state: State) -> Self {
        Self(Arc::new(Mutex::new(Shared {
            state,
            ..Shared::default()
        })))
    }

    pub fn offline(self, error: Option<&str>) -> Self {
        self.0.lock().unwrap().offline = error.map(str::to_string);
        self
    }

    /// Comandi ricevuti dall'ultima chiamata, in JSON.
    pub fn commands(&self) -> Vec<String> {
        let commands = std::mem::take(&mut self.0.lock().unwrap().commands);
        (commands.iter())
            .map(|c| serde_json::to_string(c).unwrap())
            .collect()
    }
}

impl Transport for Daemon {
    fn call(&mut self, command: Command) -> Result<State, String> {
        let mut shared = self.0.lock().unwrap();
        if let Some(error) = &shared.offline {
            return Err(error.clone());
        }
        match &command {
            Command::State => {
                shared.reads += 1;
                let t = shared.reads as f32;
                return Ok(alive(shared.state.clone(), t));
            }
            Command::SetOperatingMode { mode } if mode == "manual" => {
                shared.commands.push(command);
                return Err("Salva prima un profilo manuale.".into());
            }
            Command::SetOperatingMode { mode } => shared.state.operating_mode = mode.clone(),
            Command::SetCpuBoost { value } => shared.state.system.cpu_boost = Some(*value),
            Command::SetKbdBrightness { value } => {
                shared.state.keyboard.as_mut().unwrap().brightness = *value
            }
            Command::SetDisplayBrightness { percent } => {
                shared.state.backlight = Some(BacklightState { percent: *percent })
            }
            _ => {}
        }
        shared.commands.push(command);
        Ok(shared.state.clone())
    }
}

/// Fa oscillare i sensori, come su una macchina in uso.
fn alive(mut state: State, t: f32) -> State {
    let load = (t / 9.).sin() * 0.6 + (t / 3.1).cos() * 0.25;
    state.cpu.usage_pct = (state.cpu.usage_pct + load * 18.).clamp(1., 100.);
    for temp in &mut state.temps {
        temp.celsius += load * 5.;
    }
    for fan in &mut state.fans {
        if fan.rpm > 0 {
            fan.rpm = (fan.rpm as f32 + load * 260.) as u32;
        }
    }
    if let Some(n) = &mut state.nvidia {
        n.temp_c += (t / 12.).sin() * 4.;
        n.util_pct = (n.util_pct + (t / 5.).sin() * 20.).clamp(0., 100.);
        n.power_w += (t / 5.).sin() * 14.;
    }
    state
}

pub struct Gui {
    cx: HeadlessAppContext,
    session: Session,
}

impl Gui {
    pub fn open(daemon: &Daemon, width: f32, height: f32) -> Self {
        let mut cx = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(Assets),
            gpui_kit::platform::current_headless_renderer,
        );
        cx.update(rog_control_gui::init);
        let transport = daemon.clone();
        cx.update(|cx| rog_control_gui::open(transport, size(px(width), px(height)), cx));
        cx.run_until_parked();
        let window = cx
            .update(|cx| cx.windows().last().copied())
            .expect("finestra non aperta");
        let mut session = Session::new();
        session.add_window(window);
        Self { cx, session }
    }

    /// Lascia passare il tempo, al ritmo delle letture periodiche.
    pub fn wait(&mut self, secs: u32) {
        for _ in 0..secs * 2 {
            self.cx.advance_clock(Duration::from_millis(500));
            self.cx.run_until_parked();
        }
    }

    /// Esegue un comando del driver e restituisce la risposta.
    pub fn run(&mut self, line: &str) -> serde_json::Value {
        let reply = self.cx.update(|cx| self.session.execute(line, cx));
        self.cx.run_until_parked();
        let reply: serde_json::Value =
            serde_json::from_str(&reply.expect("comando vuoto")).unwrap();
        assert_eq!(
            serde_json::Value::Bool(true),
            reply["ok"],
            "{line}: {reply}"
        );
        reply
    }

    pub fn count(&mut self, selector: &str) -> u64 {
        self.run(&format!("find {selector}"))["count"]
            .as_u64()
            .unwrap()
    }

    /// Lascia finire le animazioni in corso.
    pub fn settle(&mut self) {
        for _ in 0..8 {
            self.run("frame");
            self.cx.advance_clock(Duration::from_millis(60));
            self.cx.run_until_parked();
        }
    }

    /// Salva la schermata in `ROG_SCREENSHOTS`, se impostata.
    pub fn shot(&mut self, name: &str) {
        self.run("frame");
        let dir =
            std::env::var("ROG_SCREENSHOTS").map_or_else(|_| std::env::temp_dir(), Into::into);
        let path = dir.join(format!("rog-{name}-{}.png", std::process::id()));
        self.run(&format!("screenshot '{}'", path.display()));
        if std::env::var_os("ROG_SCREENSHOTS").is_some() {
            std::fs::rename(&path, dir.join(format!("{name}.png"))).unwrap();
        } else {
            std::fs::remove_file(&path).unwrap();
        }
    }
}

fn temps(list: &[(&str, f32)]) -> Vec<TempReading> {
    (list.iter())
        .map(|(label, celsius)| TempReading {
            label: label.to_string(),
            celsius: *celsius,
        })
        .collect()
}

fn fan(id: u8, label: &str, rpm: u32, points: usize, custom: bool) -> FanState {
    FanState {
        fan: id,
        label: label.into(),
        rpm,
        controllable: true,
        custom,
        points: (0..points)
            .map(|i| CurvePoint {
                temp: (40 + i * 50 / (points - 1)) as u8,
                pwm: (60 + i * 195 / (points - 1)) as u8,
            })
            .collect(),
        temp_source: None,
        temp_c: None,
    }
}

fn computer(model: &str) -> State {
    State {
        system: SystemInfo {
            model: model.into(),
            kernel: "6.18.4".into(),
            os: "Ubuntu 26.04 LTS".into(),
            uptime_secs: 19_320,
            cpu_governor: "powersave".into(),
            cpu_boost: Some(true),
            daemon_version: "0.1.0".into(),
            ..SystemInfo::default()
        },
        ac_online: true,
        profile: ProfileState {
            current: "performance".into(),
            choices: ["quiet", "balanced", "performance"]
                .map(String::from)
                .into(),
        },
        operating_mode: "turbo".into(),
        ..State::default()
    }
}

pub fn laptop() -> State {
    State {
        cpu: CpuState {
            freq_mhz: 4120.,
            usage_pct: 42.,
        },
        memory: MemoryState {
            total_mb: 31_300,
            used_mb: 12_400,
            available_mb: 18_900,
        },
        storage: StorageState {
            total_gb: 936.,
            used_gb: 412.,
            free_gb: 524.,
        },
        keyboard: Some(KeyboardState {
            brightness: 2,
            max_brightness: 3,
        }),
        aura: Some(AuraState {
            mode: 1,
            colour1: [255, 40, 60],
            colour2: [90, 60, 255],
            ..AuraState::default()
        }),
        aura_device: Some(AuraDevice {
            kind: "keyboard".into(),
            modes: vec![0, 1, 2, 3],
        }),
        fans: vec![fan(1, "CPU", 3300, 8, true), fan(2, "GPU", 3700, 8, false)],
        battery: Some(BatteryState {
            charge_limit: Some(80),
            capacity: 74,
            status: "Charging".into(),
            power_now_w: 38.4,
        }),
        gpu: GpuState {
            mode: "standard".into(),
            mux_mode: Some(1),
            panel_overdrive: Some(true),
            boot_sound: Some(false),
            dgpu_available: true,
            mux_available: true,
            nvidia_power: "active".into(),
            ..GpuState::default()
        },
        backlight: Some(BacklightState { percent: 65 }),
        temps: temps(&[
            ("CPU Tctl", 71.),
            ("GPU AMD edge", 52.),
            ("NVMe Composite", 44.),
            ("Wi-Fi", 47.),
        ]),
        nvidia: Some(NvidiaInfo {
            name: "NVIDIA GeForce RTX 3060 Laptop GPU".into(),
            temp_c: 58.,
            util_pct: 63.,
            power_w: 82.,
            clock_mhz: 1702.,
            mem_clock_mhz: 7001.,
            mem_used_mb: 2150.,
            mem_total_mb: 6144.,
            power_limit_w: 115.,
            max_power_limit_w: 140.,
        }),
        ..computer("ROG Strix G713RM_G713RM")
    }
}

pub fn desktop() -> State {
    State {
        cpu: CpuState {
            freq_mhz: 5210.,
            usage_pct: 23.,
        },
        memory: MemoryState {
            total_mb: 31_800,
            used_mb: 9_100,
            available_mb: 22_700,
        },
        storage: StorageState {
            total_gb: 1863.,
            used_gb: 1720.,
            free_gb: 143.,
        },
        aura_device: Some(AuraDevice {
            kind: "motherboard".into(),
            modes: vec![0, 1, 2, 3],
        }),
        fans: vec![
            fan(1, "Ventola 1", 880, 4, false),
            fan(2, "CPU", 1240, 4, true),
            fan(3, "Ventola 3", 0, 4, false),
        ],
        gpu: GpuState {
            nvidia_power: "active".into(),
            ..GpuState::default()
        },
        temps: temps(&[("CPU Tctl", 81.), ("SYSTIN", 38.), ("NVMe Composite", 46.)]),
        nvidia: Some(NvidiaInfo {
            name: "NVIDIA GeForce RTX 2060".into(),
            temp_c: 54.,
            util_pct: 31.,
            power_w: 88.,
            clock_mhz: 1965.,
            mem_clock_mhz: 7200.,
            mem_used_mb: 3100.,
            mem_total_mb: 6144.,
            power_limit_w: 170.,
            max_power_limit_w: 170.,
        }),
        operating_mode: "windows".into(),
        ..computer("TUF GAMING X670E-PLUS WIFI")
    }
}
