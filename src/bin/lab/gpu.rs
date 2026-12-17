//! Read-only NVIDIA telemetry for the optional recorder only.
//! Function signatures match NVIDIA nvml.h. Load from System32 only.
use std::ffi::c_void;
use windows_sys::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::LibraryLoader::*,
    },
    w,
};
type Device = *mut c_void;
type Init = unsafe extern "C" fn() -> i32;
type Get = unsafe extern "C" fn(u32, *mut Device) -> i32;
type Query<T> = unsafe extern "C" fn(Device, *mut T) -> i32;
type Temp = unsafe extern "C" fn(Device, u32, *mut u32) -> i32;
#[repr(C)]
#[derive(Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}
#[repr(C)]
#[derive(Default)]
struct Util {
    gpu: u32,
    memory: u32,
}

struct Library(HMODULE);
impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}
pub struct Gpu {
    _library: Library,
    device: Device,
    shutdown: Init,
    util: Option<Query<Util>>,
    memory: Option<Query<Memory>>,
    power: Option<Query<u32>>,
    temp: Option<Temp>,
    reasons: Option<Query<u64>>,
}
impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
        }
    }
}
impl Gpu {
    pub fn open() -> Option<Self> {
        // Keep the module alive until after shutdown, including on partial failure.
        unsafe {
            let raw = LoadLibraryExW(
                w!("nvml.dll"),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            if raw.is_null() {
                return None;
            }
            let lib = Library(raw);
            macro_rules! symbol {
                ($name:literal,$ty:ty) => {
                    GetProcAddress(lib.0, $name.as_ptr().cast()).map(|f| {
                        std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(f)
                    })
                };
            }
            let init = symbol!(c"nvmlInit_v2", Init)?;
            let shutdown = symbol!(c"nvmlShutdown", Init)?;
            let get = symbol!(c"nvmlDeviceGetHandleByIndex_v2", Get)?;
            if init() != 0 {
                return None;
            }
            let mut device = std::ptr::null_mut();
            if get(0, &mut device) != 0 || device.is_null() {
                shutdown();
                return None;
            }
            Some(Self {
                device,
                shutdown,
                util: symbol!(c"nvmlDeviceGetUtilizationRates", Query<Util>),
                memory: symbol!(c"nvmlDeviceGetMemoryInfo", Query<Memory>),
                power: symbol!(c"nvmlDeviceGetPowerUsage", Query<u32>),
                temp: symbol!(c"nvmlDeviceGetTemperature", Temp),
                reasons: symbol!(c"nvmlDeviceGetCurrentClocksEventReasons", Query<u64>),
                _library: lib,
            })
        }
    }
    fn query<T: Default>(&self, f: Option<Query<T>>) -> Option<T> {
        let mut value = T::default();
        (unsafe { f?(self.device, &mut value) } == 0).then_some(value)
    }
    pub fn sample(&self) -> Option<String> {
        let mut temp = 0;
        let t = self
            .temp
            .and_then(|f| (unsafe { f(self.device, 0, &mut temp) } == 0).then(|| temp.to_string()));
        let flags = self.query(self.reasons);
        let fields = [
            self.query(self.util).map(|u| u.gpu.to_string()),
            t,
            self.query(self.memory).map(|m| (m.used >> 20).to_string()),
            self.query(self.power)
                .map(|p| format!("{:.2}", p as f64 / 1000.)),
            flags.map(|v| (v & 0x20 != 0).to_string()),
            flags.map(|v| (v & 0x40 != 0).to_string()),
        ];
        fields
            .iter()
            .any(Option::is_some)
            .then(|| fields.map(Option::unwrap_or_default).join(","))
    }
}

/// Aggregate the same optional fields that Lab writes to sensors.csv.
#[derive(Default)]
pub struct Thermal {
    total: u32,
    known: u32,
    limited: u32,
    peak: Option<u32>,
    watts: f64,
    powered: u32,
}
impl Thermal {
    pub fn observe(&mut self, sample: Option<&str>) {
        self.total += 1;
        let Some(line) = sample else { return };
        let mut v = line.split(',');
        if let Some(t) = v
            .nth(1)
            .and_then(|x| x.parse::<u32>().ok())
            .filter(|t| (1..=150).contains(t))
        {
            self.peak = Some(t.max(self.peak.unwrap_or_default()));
        }
        if let Some(w) = v
            .nth(1)
            .and_then(|x| x.parse::<f64>().ok())
            .filter(|n| n.is_finite() && *n >= 0.)
        {
            self.watts += w;
            self.powered += 1;
        }
        match (v.next(), v.next()) {
            (Some("true"), _) | (_, Some("true")) => {
                self.known += 1;
                self.limited += 1;
            }
            (Some("false"), Some("false")) => self.known += 1,
            _ => {}
        }
    }
    pub fn summary(&self) -> String {
        let temp = self
            .peak
            .map_or("GPU temperature unavailable.".into(), |t| {
                format!("The GPU reached {t}°C.")
            });
        let power = if self.powered > 0 {
            format!(
                "Average GPU power was {:.1} W.",
                self.watts / f64::from(self.powered)
            )
        } else {
            "GPU power unavailable.".into()
        };
        let reason = if self.limited > 0 {
            format!(
                "The GPU reported slowing down due to heat in {} of {} readings.",
                self.limited, self.known
            )
        } else if self.known == 0 {
            "I couldn’t check for heat-related slowdowns.".into()
        } else if self.known != self.total {
            format!(
                "No heat-related slowdown in {} of {} readings with data.",
                self.known, self.total
            )
        } else {
            format!(
                "No heat-related slowdown reported in {} readings.",
                self.known
            )
        };
        format!("{temp} {power} {reason}")
    }
}
#[test]
fn missing_sensors_are_not_a_clean_bill_of_health() {
    let mut t = Thermal::default();
    t.observe(None);
    t.observe(Some(",0,,NaN,,false"));
    assert!(t.summary().contains("couldn’t check"));
    assert!(t.summary().contains("temperature unavailable"));
    t.observe(Some("5,54,101,5.00,false,false"));
    assert!(t.summary().contains("1 of 3"));
}
#[test]
fn dual_flags_count_once() {
    let mut t = Thermal::default();
    for line in [
        "0,45,120,10.00,false,false",
        "95,84,4096,60.00,true,true",
        "82,75,2048,,true,false",
    ] {
        t.observe(Some(line))
    }
    let s = t.summary();
    for v in ["2 of 3", "84°C", "35.0 W"] {
        assert!(s.contains(v))
    }
}
