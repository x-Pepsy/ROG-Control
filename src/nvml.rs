//! Accesso a NVML (`libnvidia-ml`) caricata a runtime, così il demone
//! funziona anche senza driver NVIDIA.
//!
//! La libreria resta caricata: ripetere dlopen/dlclose perde descrittori. La
//! *sessione* invece si apre e si chiude, perché finché è aperta tiene un
//! riferimento alla GPU e può impedirle di sospendersi.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::fmt;

type Device = *mut c_void;

#[repr(C)]
#[derive(Default)]
struct Utilization {
    gpu: c_uint,
    memory: c_uint,
}

#[repr(C)]
#[derive(Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}

#[repr(C)]
struct ClockOffset {
    version: c_uint,
    clock_type: c_uint,
    pstate: c_uint,
    offset: c_int,
    min: c_int,
    max: c_int,
}

const CLOCK_GRAPHICS: c_uint = 0;
const CLOCK_SM: c_uint = 1;
const CLOCK_MEM: c_uint = 2;
const TEMPERATURE_GPU: c_uint = 0;

impl ClockOffset {
    fn new(clock_type: c_uint, offset: i32) -> Self {
        Self {
            version: std::mem::size_of::<Self>() as c_uint | (1 << 24),
            clock_type,
            // P0: lo stato usato sotto carico.
            pstate: 0,
            offset,
            min: 0,
            max: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NvError {
    /// Libreria assente: driver NVIDIA non installato.
    NoLibrary,
    /// La funzione manca in questa versione della libreria.
    NoFunction,
    Code(c_int),
}

impl NvError {
    /// La sessione non è più utilizzabile e va riaperta, per esempio perché
    /// il driver è stato ricaricato.
    fn is_session_lost(self) -> bool {
        matches!(self, Self::Code(1 | 9 | 15 | 18 | 999))
    }

    pub fn is_unsupported(self) -> bool {
        matches!(
            self,
            Self::NoLibrary | Self::NoFunction | Self::Code(3 | 13)
        )
    }
}

impl fmt::Display for NvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::NoLibrary => "driver NVIDIA non installato",
            Self::NoFunction => "funzione assente in questa versione del driver NVIDIA",
            Self::Code(code) => match code {
                1 => "NVML non inizializzata",
                2 => "valore rifiutato dal driver",
                3 => "non supportato dalla GPU",
                4 => "permesso negato",
                6 => "GPU non trovata",
                9 => "driver NVIDIA non caricato",
                10 => "il driver NVIDIA non risponde",
                13 => "funzione non disponibile",
                15 => "la GPU non è più raggiungibile",
                18 => "driver aggiornato: riavvia il computer",
                _ => return write!(f, "errore NVML {code}"),
            },
        };
        f.write_str(text)
    }
}

pub type NvResult<T> = Result<T, NvError>;

type Fn0 = unsafe extern "C" fn() -> c_int;
type FnByIndex = unsafe extern "C" fn(c_uint, *mut Device) -> c_int;
type FnByBus = unsafe extern "C" fn(*const c_char, *mut Device) -> c_int;
type FnName = unsafe extern "C" fn(Device, *mut c_char, c_uint) -> c_int;
type FnGetInt = unsafe extern "C" fn(Device, *mut c_int) -> c_int;
type FnSetInt = unsafe extern "C" fn(Device, c_int) -> c_int;
type FnGetUint = unsafe extern "C" fn(Device, *mut c_uint) -> c_int;
type FnGetTyped = unsafe extern "C" fn(Device, c_uint, *mut c_uint) -> c_int;
type FnRange = unsafe extern "C" fn(Device, *mut c_uint, *mut c_uint) -> c_int;
type FnSetUint = unsafe extern "C" fn(Device, c_uint) -> c_int;
type FnUtilization = unsafe extern "C" fn(Device, *mut Utilization) -> c_int;
type FnMemory = unsafe extern "C" fn(Device, *mut Memory) -> c_int;
type FnOffset = unsafe extern "C" fn(Device, *mut ClockOffset) -> c_int;

/// Tabella delle funzioni. Le facoltative mancano nei driver più vecchi, o
/// sono state rimosse in quelli più nuovi.
struct Api {
    init: Fn0,
    shutdown: Fn0,
    by_index: FnByIndex,
    by_bus: Option<FnByBus>,
    name: Option<FnName>,
    temperature: Option<FnGetTyped>,
    utilization: Option<FnUtilization>,
    power: Option<FnGetUint>,
    clock: Option<FnGetTyped>,
    memory: Option<FnMemory>,
    get_offset: Option<FnOffset>,
    set_offset: Option<FnOffset>,
    legacy_get_core: Option<FnGetInt>,
    legacy_set_core: Option<FnSetInt>,
    legacy_get_mem: Option<FnGetInt>,
    legacy_set_mem: Option<FnSetInt>,
    limit: Option<FnGetUint>,
    limit_default: Option<FnGetUint>,
    limit_range: Option<FnRange>,
    set_limit: Option<FnSetUint>,
}

/// # Safety
/// `T` deve essere il tipo della funzione C chiamata `name`.
unsafe fn symbol<T: Copy>(lib: *mut c_void, name: &CStr) -> Option<T> {
    let ptr = libc::dlsym(lib, name.as_ptr());
    (!ptr.is_null()).then(|| std::mem::transmute_copy::<*mut c_void, T>(&ptr))
}

impl Api {
    fn load() -> NvResult<Self> {
        // SAFETY: i tipi corrispondono alle dichiarazioni di nvml.h. La
        // libreria non viene mai scaricata, quindi i puntatori restano validi.
        unsafe {
            let lib = libc::dlopen(c"libnvidia-ml.so.1".as_ptr(), libc::RTLD_NOW);
            if lib.is_null() {
                return Err(NvError::NoLibrary);
            }
            let required = |name: &CStr| symbol::<Fn0>(lib, name).ok_or(NvError::NoFunction);
            Ok(Self {
                init: required(c"nvmlInit_v2")?,
                shutdown: required(c"nvmlShutdown")?,
                by_index: symbol(lib, c"nvmlDeviceGetHandleByIndex_v2")
                    .ok_or(NvError::NoFunction)?,
                by_bus: symbol(lib, c"nvmlDeviceGetHandleByPciBusId_v2"),
                name: symbol(lib, c"nvmlDeviceGetName"),
                temperature: symbol(lib, c"nvmlDeviceGetTemperature"),
                utilization: symbol(lib, c"nvmlDeviceGetUtilizationRates"),
                power: symbol(lib, c"nvmlDeviceGetPowerUsage"),
                clock: symbol(lib, c"nvmlDeviceGetClockInfo"),
                memory: symbol(lib, c"nvmlDeviceGetMemoryInfo"),
                get_offset: symbol(lib, c"nvmlDeviceGetClockOffsets"),
                set_offset: symbol(lib, c"nvmlDeviceSetClockOffsets"),
                legacy_get_core: symbol(lib, c"nvmlDeviceGetGpcClkVfOffset"),
                legacy_set_core: symbol(lib, c"nvmlDeviceSetGpcClkVfOffset"),
                legacy_get_mem: symbol(lib, c"nvmlDeviceGetMemClkVfOffset"),
                legacy_set_mem: symbol(lib, c"nvmlDeviceSetMemClkVfOffset"),
                limit: symbol(lib, c"nvmlDeviceGetPowerManagementLimit"),
                limit_default: symbol(lib, c"nvmlDeviceGetPowerManagementDefaultLimit"),
                limit_range: symbol(lib, c"nvmlDeviceGetPowerManagementLimitConstraints"),
                set_limit: symbol(lib, c"nvmlDeviceSetPowerManagementLimit"),
            })
        }
    }
}

fn check(code: c_int) -> NvResult<()> {
    match code {
        0 => Ok(()),
        code => Err(NvError::Code(code)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clock {
    Core,
    Memory,
}

/// Limite di potenza in watt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub current: u32,
    pub min: u32,
    pub max: u32,
    pub default: u32,
}

/// GPU aperta, valida solo durante una chiamata a [`Nvml::with`].
pub struct Gpu<'a> {
    api: &'a Api,
    dev: Device,
}

impl Gpu<'_> {
    pub fn name(&self) -> Option<String> {
        let mut buffer: [c_char; 96] = [0; 96];
        // SAFETY: il buffer ha la lunghezza dichiarata; l'ultimo byte resta 0.
        unsafe {
            check(self.api.name?(self.dev, buffer.as_mut_ptr(), 95)).ok()?;
            Some(
                CStr::from_ptr(buffer.as_ptr())
                    .to_string_lossy()
                    .into_owned(),
            )
        }
    }

    fn uint(&self, f: Option<FnGetUint>) -> NvResult<u32> {
        let mut value = 0;
        // SAFETY: handle valido e puntatore a una variabile locale.
        check(unsafe { f.ok_or(NvError::NoFunction)?(self.dev, &mut value) })?;
        Ok(value)
    }

    fn typed(&self, f: Option<FnGetTyped>, kind: c_uint) -> Option<f32> {
        let mut value = 0;
        // SAFETY: come sopra.
        check(unsafe { f?(self.dev, kind, &mut value) }).ok()?;
        Some(value as f32)
    }

    /// Unica lettura obbligatoria: dice se la sessione funziona ancora.
    pub fn temperature(&self) -> NvResult<f32> {
        let f = self.api.temperature.ok_or(NvError::NoFunction)?;
        let mut value = 0;
        // SAFETY: come sopra.
        check(unsafe { f(self.dev, TEMPERATURE_GPU, &mut value) })?;
        Ok(value as f32)
    }

    pub fn utilization(&self) -> Option<f32> {
        let mut u = Utilization::default();
        // SAFETY: struct con lo stesso layout di nvmlUtilization_t.
        check(unsafe { self.api.utilization?(self.dev, &mut u) }).ok()?;
        Some(u.gpu as f32)
    }

    pub fn power_w(&self) -> Option<f32> {
        self.uint(self.api.power).ok().map(|mw| mw as f32 / 1000.0)
    }

    pub fn core_clock(&self) -> Option<f32> {
        self.typed(self.api.clock, CLOCK_SM)
    }

    pub fn memory_clock(&self) -> Option<f32> {
        self.typed(self.api.clock, CLOCK_MEM)
    }

    /// Memoria usata e totale in MiB.
    pub fn memory_mb(&self) -> Option<(f32, f32)> {
        let mut m = Memory::default();
        // SAFETY: struct con lo stesso layout di nvmlMemory_t.
        check(unsafe { self.api.memory?(self.dev, &mut m) }).ok()?;
        let mb = |bytes: u64| (bytes / (1024 * 1024)) as f32;
        Some((mb(m.used), mb(m.total)))
    }

    pub fn limit(&self) -> NvResult<Limit> {
        let watts = |mw: u32| mw / 1000;
        let (mut min, mut max) = (0, 0);
        let range = self.api.limit_range.ok_or(NvError::NoFunction)?;
        // SAFETY: puntatori a variabili locali.
        check(unsafe { range(self.dev, &mut min, &mut max) })?;
        Ok(Limit {
            current: watts(self.uint(self.api.limit)?),
            min: min.div_ceil(1000),
            max: watts(max),
            default: watts(self.uint(self.api.limit_default)?),
        })
    }

    pub fn set_limit(&self, watts: u32) -> NvResult<()> {
        let f = self.api.set_limit.ok_or(NvError::NoFunction)?;
        // SAFETY: handle valido.
        check(unsafe { f(self.dev, watts * 1000) })
    }

    /// Offset del clock in MHz.
    pub fn offset(&self, clock: Clock) -> NvResult<i32> {
        let (kind, legacy) = match clock {
            Clock::Core => (CLOCK_GRAPHICS, self.api.legacy_get_core),
            Clock::Memory => (CLOCK_MEM, self.api.legacy_get_mem),
        };
        if let Some(f) = self.api.get_offset {
            let mut info = ClockOffset::new(kind, 0);
            // SAFETY: struct con lo stesso layout di nvmlClockOffset_v1_t.
            match check(unsafe { f(self.dev, &mut info) }) {
                Ok(()) => return Ok(info.offset),
                Err(e) if e.is_unsupported() => {}
                Err(e) => return Err(e),
            }
        }
        let mut mhz = 0;
        // SAFETY: puntatore a una variabile locale.
        check(unsafe { legacy.ok_or(NvError::NoFunction)?(self.dev, &mut mhz) })?;
        Ok(mhz)
    }

    pub fn set_offset(&self, clock: Clock, mhz: i32) -> NvResult<()> {
        let (kind, legacy) = match clock {
            Clock::Core => (CLOCK_GRAPHICS, self.api.legacy_set_core),
            Clock::Memory => (CLOCK_MEM, self.api.legacy_set_mem),
        };
        if let Some(f) = self.api.set_offset {
            let mut info = ClockOffset::new(kind, mhz);
            // SAFETY: come per la lettura.
            match check(unsafe { f(self.dev, &mut info) }) {
                Err(e) if e.is_unsupported() => {}
                other => return other,
            }
        }
        // SAFETY: handle valido.
        check(unsafe { legacy.ok_or(NvError::NoFunction)?(self.dev, mhz) })
    }
}

#[derive(Default)]
pub struct Nvml {
    api: Option<Api>,
    open: bool,
    /// Sessioni aperte finora: se cambia, le impostazioni possono essersi perse.
    sessions: u32,
}

impl Nvml {
    /// Esegue `f` sulla GPU all'indirizzo PCI indicato, aprendo la sessione
    /// se serve. Se la sessione è andata persa la chiude: verrà riaperta alla
    /// chiamata successiva.
    pub fn with<T>(&mut self, bus: &str, f: impl FnOnce(&Gpu) -> NvResult<T>) -> NvResult<T> {
        if self.api.is_none() {
            self.api = Some(Api::load()?);
        }
        let api = self.api.as_ref().ok_or(NvError::NoLibrary)?;
        if !self.open {
            // SAFETY: nessun argomento; ogni init riuscita è seguita da una
            // sola shutdown in `release`.
            check(unsafe { (api.init)() })?;
            self.open = true;
            self.sessions = self.sessions.wrapping_add(1);
        }
        let result = find(api, bus).and_then(|dev| f(&Gpu { api, dev }));
        if result.as_ref().is_err_and(|e| e.is_session_lost()) {
            self.release();
        }
        result
    }

    pub fn sessions(&self) -> u32 {
        self.sessions
    }

    pub fn release(&mut self) {
        if let (true, Some(api)) = (self.open, &self.api) {
            // SAFETY: la sessione è aperta e nessun handle è ancora in uso.
            unsafe { (api.shutdown)() };
        }
        self.open = false;
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        self.release();
    }
}

fn find(api: &Api, bus: &str) -> NvResult<Device> {
    let mut dev: Device = std::ptr::null_mut();
    if let (Some(f), Ok(id)) = (api.by_bus, CString::new(bus)) {
        // SAFETY: stringa C valida e puntatore a una variabile locale.
        match check(unsafe { f(id.as_ptr(), &mut dev) }) {
            Ok(()) => return Ok(dev),
            // Indirizzo non riconosciuto: vale la prima GPU.
            Err(NvError::Code(2 | 6)) => {}
            Err(e) => return Err(e),
        }
    }
    // SAFETY: come sopra.
    check(unsafe { (api.by_index)(0, &mut dev) })?;
    Ok(dev)
}

#[cfg(test)]
pub(crate) mod fake {
    //! Driver finto, uno per thread: i test girano in parallelo.
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    pub struct Driver {
        pub open: i32,
        pub inits: u32,
        /// Codice restituito da ogni chiamata, se diverso da 0.
        pub error: c_int,
        pub core: c_int,
        pub mem: c_int,
        pub limit_mw: c_uint,
    }

    thread_local! {
        pub static DRIVER: RefCell<Driver> = RefCell::new(Driver {
            limit_mw: 160_000,
            ..Default::default()
        });
    }

    pub fn driver<T>(f: impl FnOnce(&mut Driver) -> T) -> T {
        DRIVER.with(|d| f(&mut d.borrow_mut()))
    }

    fn call(f: impl FnOnce(&mut Driver)) -> c_int {
        driver(|d| {
            if d.open < 1 {
                return 1;
            }
            if d.error == 0 {
                f(d);
            }
            d.error
        })
    }

    extern "C" fn init() -> c_int {
        driver(|d| {
            d.open += 1;
            d.inits += 1;
            0
        })
    }
    extern "C" fn shutdown() -> c_int {
        driver(|d| d.open -= 1);
        0
    }
    extern "C" fn by_index(_: c_uint, _: *mut Device) -> c_int {
        call(|_| {})
    }
    unsafe extern "C" fn temperature(_: Device, _: c_uint, out: *mut c_uint) -> c_int {
        *out = 55;
        call(|_| {})
    }
    unsafe extern "C" fn get_core(_: Device, out: *mut c_int) -> c_int {
        call(|d| *out = d.core)
    }
    extern "C" fn set_core(_: Device, v: c_int) -> c_int {
        call(|d| d.core = v)
    }
    unsafe extern "C" fn get_mem(_: Device, out: *mut c_int) -> c_int {
        call(|d| *out = d.mem)
    }
    extern "C" fn set_mem(_: Device, v: c_int) -> c_int {
        call(|d| d.mem = v)
    }
    /// Driver recente su una GPU che non supporta la nuova interfaccia.
    unsafe extern "C" fn offset_unsupported(_: Device, _: *mut ClockOffset) -> c_int {
        3
    }
    unsafe extern "C" fn limit(_: Device, out: *mut c_uint) -> c_int {
        call(|d| *out = d.limit_mw)
    }
    unsafe extern "C" fn limit_default(_: Device, out: *mut c_uint) -> c_int {
        *out = 160_000;
        0
    }
    unsafe extern "C" fn limit_range(_: Device, min: *mut c_uint, max: *mut c_uint) -> c_int {
        (*min, *max) = (125_000, 190_000);
        0
    }
    extern "C" fn set_limit(_: Device, mw: c_uint) -> c_int {
        call(|d| d.limit_mw = mw)
    }

    pub fn nvml() -> Nvml {
        let api = Api {
            init,
            shutdown,
            by_index,
            by_bus: None,
            name: None,
            temperature: Some(temperature),
            utilization: None,
            power: None,
            clock: None,
            memory: None,
            get_offset: Some(offset_unsupported),
            set_offset: Some(offset_unsupported),
            legacy_get_core: Some(get_core),
            legacy_set_core: Some(set_core),
            legacy_get_mem: Some(get_mem),
            legacy_set_mem: Some(set_mem),
            limit: Some(limit),
            limit_default: Some(limit_default),
            limit_range: Some(limit_range),
            set_limit: Some(set_limit),
        };
        Nvml {
            api: Some(api),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::driver;
    use super::*;

    #[test]
    fn sessions_are_balanced() {
        let mut nvml = fake::nvml();
        for _ in 0..3 {
            nvml.with("", |g| g.temperature()).unwrap();
        }
        assert_eq!(driver(|d| (d.open, d.inits)), (1, 1));
        nvml.release();
        nvml.release();
        assert_eq!(driver(|d| d.open), 0);
        nvml.with("", |g| g.temperature()).unwrap();
        assert_eq!(nvml.sessions(), 2);
        drop(nvml);
        assert_eq!(driver(|d| d.open), 0);
    }

    #[test]
    fn a_lost_session_is_reopened() {
        let mut nvml = fake::nvml();
        nvml.with("", |g| g.temperature()).unwrap();
        driver(|d| d.error = 15);
        assert_eq!(nvml.with("", |g| g.temperature()), Err(NvError::Code(15)));
        assert_eq!(driver(|d| d.open), 0);
        driver(|d| d.error = 0);
        assert!(nvml.with("", |g| g.temperature()).is_ok());
        assert_eq!(nvml.sessions(), 2);
    }

    #[test]
    fn offsets_fall_back_to_the_old_interface() {
        let mut nvml = fake::nvml();
        let read = nvml.with("", |g| {
            g.set_offset(Clock::Core, 120)?;
            g.set_offset(Clock::Memory, -50)?;
            Ok((g.offset(Clock::Core)?, g.offset(Clock::Memory)?))
        });
        assert_eq!(read, Ok((120, -50)));
    }

    #[test]
    fn unsupported_is_not_a_lost_session() {
        assert!(NvError::Code(3).is_unsupported());
        assert!(!NvError::Code(3).is_session_lost());
        assert_eq!(NvError::Code(6).to_string(), "GPU non trovata");
    }

    /// Solo lettura sulla GPU vera, se c'è: `cargo test -- --ignored`.
    #[test]
    #[ignore = "richiede una GPU NVIDIA"]
    fn real_gpu_read_only() {
        let fds = || std::fs::read_dir("/proc/self/fd").unwrap().count();
        let mut nvml = Nvml::default();
        let read = |nvml: &mut Nvml| {
            let r = nvml.with("", |g| {
                Ok((
                    g.name(),
                    g.temperature()?,
                    g.utilization(),
                    g.power_w(),
                    g.core_clock(),
                    g.memory_clock(),
                    g.memory_mb(),
                    g.limit(),
                    g.offset(Clock::Core),
                    g.offset(Clock::Memory),
                ))
            });
            nvml.release();
            r.unwrap()
        };
        println!("{:?}", read(&mut nvml));
        let before = fds();
        for _ in 0..30 {
            let _ = read(&mut nvml);
        }
        assert!(
            fds() <= before + 1,
            "descrittori persi: {before} -> {}",
            fds()
        );
    }
}
