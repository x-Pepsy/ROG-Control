use serde::{Deserialize, Serialize};

/// Versione del protocollo: GUI e demone devono coincidere.
pub const PROTOCOL_VERSION: u32 = 2;
/// Gruppo i cui membri possono usare il socket.
pub const SOCKET_GROUP: &str = "rog-control";
/// Percorso del socket unix usato dalla GUI per parlare col demone.
pub const SOCKET_PATH: &str = "/run/rog-control/control.sock";
/// Percorso del file in cui il demone salva l'ultimo effetto Aura applicato.
/// L'effetto RGB non è leggibile dal controller, quindi va ricordato lato software.
pub const AURA_STATE_PATH: &str = "/var/lib/rog-control/aura.json";
/// Configurazione del demone: solo i valori scelti dall'utente.
pub const CONFIG_PATH: &str = "/var/lib/rog-control/config.json";
pub const DAEMON_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    /// Assente nelle versioni precedenti alla 2.
    #[serde(default)]
    pub version: u32,
    pub id: u64,
    pub command: Command,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    /// Legge tutto lo stato hardware.
    State,
    SetKbdBrightness {
        value: u8,
    },
    /// Applica un effetto Aura a tutto il dispositivo.
    SetAura {
        effect: AuraState,
    },
    SetDisplayBrightness {
        percent: u8,
    },
    SetFanCurve {
        fan: u8,
        points: Vec<CurvePoint>,
        enabled: bool,
    },
    /// Modalità operativa stile Armoury Crate: windows, silent, performance, turbo, manual.
    SetOperatingMode {
        mode: String,
    },
    /// Modalità GPU: ultimate, standard, eco, optimized.
    SetGpuMode {
        mode: String,
    },
    /// Limiti CPU in watt; `None` = valori automatici del firmware.
    SetPpt {
        limits: Option<PptLimits>,
    },
    /// Limiti GPU NVIDIA; `None` = valori automatici del firmware.
    SetNvLimits {
        limits: Option<NvLimits>,
    },
    /// Offset clock NVIDIA in MHz.
    SetGpuOffsets {
        offsets: GpuOffsets,
    },
    /// Limite di potenza della GPU NVIDIA in watt; `None` = predefinito.
    SetGpuPowerLimit {
        watts: Option<u32>,
    },
    /// Salva il profilo manuale per la sorgente indicata ("ac" o "battery").
    SaveManualProfile {
        source: String,
        profile: ManualProfile,
    },
    SetManualEnabled {
        enabled: bool,
    },
    SetChargeLimit {
        value: u8,
    },
    SetPanelOverdrive {
        value: bool,
    },
    SetBootSound {
        value: bool,
    },
    SetCpuBoost {
        value: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response {
    pub id: u64,
    pub ok: bool,
    pub error: Option<String>,
    pub state: Option<State>,
}

impl Response {
    pub fn ok(id: u64, state: State) -> Self {
        Self {
            id,
            ok: true,
            error: None,
            state: Some(state),
        }
    }

    pub fn err(id: u64, error: impl Into<String>) -> Self {
        Self {
            id,
            ok: false,
            error: Some(error.into()),
            state: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct State {
    pub system: SystemInfo,
    pub cpu: CpuState,
    pub memory: MemoryState,
    pub storage: StorageState,
    pub ac_online: bool,
    /// `None` = funzione assente su questa macchina.
    pub keyboard: Option<KeyboardState>,
    /// Ultimo effetto applicato da ROG Control.
    pub aura: Option<AuraState>,
    pub aura_device: Option<AuraDevice>,
    pub fans: Vec<FanState>,
    pub profile: ProfileState,
    pub battery: Option<BatteryState>,
    pub gpu: GpuState,
    pub ppt: PptState,
    pub manual: ManualState,
    pub operating_mode: String,
    pub limits: DeviceLimits,
    pub backlight: Option<BacklightState>,
    pub temps: Vec<TempReading>,
    pub nvidia: Option<NvidiaInfo>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct ValueRange {
    pub min: i32,
    pub max: i32,
}

/// Limiti e capability specifici del modello. Non sono uguali per tutti i ROG.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeviceLimits {
    pub profile: String,
    /// Limiti CPU noti e scrivibili su questo modello.
    pub ppt_supported: bool,
    /// "builtin", "config" oppure "generic".
    pub source: String,
    pub ppt_spl: ValueRange,
    pub ppt_sppt: ValueRange,
    pub ppt_fppt: ValueRange,
    pub fppt_supported: bool,
    pub gpu_temp: ValueRange,
    pub gpu_boost: ValueRange,
    pub gpu_base: ValueRange,
    pub gpu_mem: ValueRange,
    /// Nomi delle ventole scelti in `device.json`.
    #[serde(default)]
    pub fan_labels: std::collections::BTreeMap<u8, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SystemInfo {
    pub model: String,
    pub board: String,
    pub kernel: String,
    pub os: String,
    pub hostname: String,
    pub uptime_secs: u64,
    pub load1: f32,
    pub cpu_governor: String,
    pub cpu_boost: Option<bool>,
    pub daemon_version: String,
    pub socket: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CpuState {
    pub freq_mhz: f32,
    pub usage_pct: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MemoryState {
    pub total_mb: u64,
    pub used_mb: u64,
    pub available_mb: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StorageState {
    pub total_gb: f32,
    pub used_gb: f32,
    pub free_gb: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KeyboardState {
    pub brightness: u8,
    pub max_brightness: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuraState {
    pub mode: u8,
    pub colour1: [u8; 3],
    pub colour2: [u8; 3],
    pub speed: u8,
    pub direction: u8,
}

impl Default for AuraState {
    fn default() -> Self {
        Self {
            mode: 0,
            colour1: [255, 40, 60],
            colour2: [0, 0, 255],
            speed: 1,
            direction: 0,
        }
    }
}

/// Controller Aura rilevato e modalità che accetta.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AuraDevice {
    /// "keyboard" o "motherboard".
    pub kind: String,
    pub modes: Vec<u8>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FanState {
    pub fan: u8,
    pub label: String,
    pub rpm: u32,
    /// Accetta una curva personalizzata.
    pub controllable: bool,
    pub custom: bool,
    pub points: Vec<CurvePoint>,
    /// Sensore che comanda la curva, quando il chip lo dichiara.
    pub temp_source: Option<String>,
    pub temp_c: Option<f32>,
}

/// Limiti di potenza CPU in watt: sostenuto, breve durata e picco.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PptLimits {
    pub spl: u8,
    pub sppt: u8,
    pub fppt: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NvLimits {
    pub temp_target: u8,
    pub dynamic_boost: u8,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuOffsets {
    pub base: i32,
    pub memory: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanCurve {
    pub fan: u8,
    pub points: Vec<CurvePoint>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurvePoint {
    pub temp: u8,
    pub pwm: u8,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProfileState {
    pub current: String,
    pub choices: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BatteryState {
    /// `None` = la batteria non ha una soglia regolabile.
    pub charge_limit: Option<u8>,
    pub capacity: u8,
    pub status: String,
    pub power_now_w: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GpuState {
    pub mode: String,
    pub dgpu_disabled: bool,
    /// 0 = solo dGPU, 1 = Optimus/Hybrid, None = nessun MUX.
    pub mux_mode: Option<u8>,
    pub panel_overdrive: Option<bool>,
    pub boot_sound: Option<bool>,
    pub pending_reboot: bool,
    pub dgpu_available: bool,
    /// Stato della GPU NVIDIA: "absent", "suspended" o "active".
    pub nvidia_power: String,
    pub mux_available: bool,
    /// Thermal target e Dynamic Boost regolabili.
    pub nv_limits_supported: bool,
    /// Limiti impostati dall'utente; `None` = automatici.
    pub nv_custom: Option<NvLimits>,
    pub base_clock_offset: i32,
    pub memory_clock_offset: i32,
    pub offsets_supported: bool,
    /// `None` = limite di potenza non regolabile.
    pub power_limit: Option<GpuPowerLimit>,
}

/// Limite di potenza della GPU in watt.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuPowerLimit {
    pub current: u32,
    pub min: u32,
    pub max: u32,
    pub default: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PptState {
    /// Limiti impostati dall'utente; `None` = automatici.
    pub custom: Option<PptLimits>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ManualState {
    pub enabled: bool,
    pub source: String,
    pub ac: ManualProfile,
    pub battery: ManualProfile,
}

/// Profilo della modalità manuale. Ciò che non è impostato resta al firmware.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ManualProfile {
    pub fans: Vec<FanCurve>,
    pub ppt: Option<PptLimits>,
    pub nv: Option<NvLimits>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BacklightState {
    pub percent: u8,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TempReading {
    pub label: String,
    pub celsius: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NvidiaInfo {
    pub name: String,
    pub temp_c: f32,
    pub util_pct: f32,
    pub power_w: f32,
    pub clock_mhz: f32,
    pub mem_clock_mhz: f32,
    pub mem_used_mb: f32,
    pub mem_total_mb: f32,
    pub power_limit_w: f32,
    pub max_power_limit_w: f32,
}
