use crate::metrics::gpu::GpuSnapshot;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_uint, c_void};

const NVML_SUCCESS: c_int = 0;
const NVML_TEMPERATURE_GPU: c_int = 0;
const NVML_CLOCK_GRAPHICS: c_int = 0;

#[repr(C)]
struct NvmlUtilization {
    gpu: c_uint,
    memory: c_uint,
}

#[repr(C)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

type FnInit = unsafe extern "C" fn() -> c_int;
type FnShutdown = unsafe extern "C" fn() -> c_int;
type FnGetCount = unsafe extern "C" fn(*mut c_uint) -> c_int;
type FnGetHandle = unsafe extern "C" fn(c_uint, *mut *mut c_void) -> c_int;
type FnGetName = unsafe extern "C" fn(*mut c_void, *mut c_char, c_uint) -> c_int;
type FnGetUtil = unsafe extern "C" fn(*mut c_void, *mut NvmlUtilization) -> c_int;
type FnGetMem = unsafe extern "C" fn(*mut c_void, *mut NvmlMemory) -> c_int;
type FnGetClock = unsafe extern "C" fn(*mut c_void, c_int, *mut c_uint) -> c_int;
type FnGetTemp = unsafe extern "C" fn(*mut c_void, c_int, *mut c_uint) -> c_int;
type FnGetPower = unsafe extern "C" fn(*mut c_void, *mut c_uint) -> c_int;

pub struct NvmlLibrary {
    handle: *mut c_void,
    shutdown: FnShutdown,
    get_name: Option<FnGetName>,
    get_util: Option<FnGetUtil>,
    get_mem: Option<FnGetMem>,
    get_clock: Option<FnGetClock>,
    get_temp: Option<FnGetTemp>,
    get_power: Option<FnGetPower>,
    pub devices: Vec<NvmlDevice>,
}

pub struct NvmlDevice {
    pub id: String,
    pub name: String,
    handle: *mut c_void,
}

// SAFETY: NVML library handles and device handles are documented by NVIDIA as
// thread-safe for read-only telemetry queries after nvmlInit_v2 completes.
unsafe impl Send for NvmlLibrary {}

impl Drop for NvmlLibrary {
    fn drop(&mut self) {
        // SAFETY: `shutdown` is a valid non-null function pointer loaded from
        // `self.handle`, which was initialized with `nvmlInit_v2` in `try_new`.
        unsafe {
            let _ = (self.shutdown)();
            libc::dlclose(self.handle);
        }
    }
}

impl NvmlLibrary {
    pub fn try_new() -> Option<Self> {
        let handle = open_nvml_library()?;

        let init: FnInit = load_sym(handle, c"nvmlInit_v2").or_else(|| {
            // SAFETY: Close library handle before returning on missing required symbol.
            unsafe { libc::dlclose(handle) };
            None
        })?;
        let shutdown: FnShutdown = load_sym(handle, c"nvmlShutdown").or_else(|| {
            // SAFETY: Close library handle before returning on missing required symbol.
            unsafe { libc::dlclose(handle) };
            None
        })?;
        let get_count: FnGetCount = load_sym(handle, c"nvmlDeviceGetCount_v2").or_else(|| {
            // SAFETY: Close library handle before returning on missing required symbol.
            unsafe { libc::dlclose(handle) };
            None
        })?;
        let get_handle: FnGetHandle =
            load_sym(handle, c"nvmlDeviceGetHandleByIndex_v2").or_else(|| {
                // SAFETY: Close library handle before returning on missing required symbol.
                unsafe { libc::dlclose(handle) };
                None
            })?;

        // SAFETY: `init` is a valid non-null `nvmlInit_v2` symbol resolved from `handle`.
        if unsafe { init() } != NVML_SUCCESS {
            // SAFETY: `handle` is a valid dlopen handle; init failed so shutdown is not called.
            unsafe { libc::dlclose(handle) };
            return None;
        }

        let get_name: Option<FnGetName> = load_sym(handle, c"nvmlDeviceGetName");
        let get_util: Option<FnGetUtil> = load_sym(handle, c"nvmlDeviceGetUtilizationRates");
        let get_mem: Option<FnGetMem> = load_sym(handle, c"nvmlDeviceGetMemoryInfo");
        let get_clock: Option<FnGetClock> = load_sym(handle, c"nvmlDeviceGetClockInfo");
        let get_temp: Option<FnGetTemp> = load_sym(handle, c"nvmlDeviceGetTemperature");
        let get_power: Option<FnGetPower> = load_sym(handle, c"nvmlDeviceGetPowerUsage");

        let mut count: c_uint = 0;
        // SAFETY: `count` is a valid writable `c_uint` pointer and NVML is initialized.
        if unsafe { get_count(&mut count) } != NVML_SUCCESS || count == 0 {
            // SAFETY: NVML was initialized above; shut it down and close `handle`.
            unsafe {
                let _ = shutdown();
                libc::dlclose(handle);
            }
            return None;
        }

        let mut devices = Vec::with_capacity(count.min(16) as usize);
        for idx in 0..count.min(16) {
            let mut dev_handle: *mut c_void = std::ptr::null_mut();
            // SAFETY: `dev_handle` is a valid out-pointer; index is in `0..count`.
            if unsafe { get_handle(idx, &mut dev_handle) } != NVML_SUCCESS || dev_handle.is_null() {
                continue;
            }
            let name = read_device_name(get_name, dev_handle)
                .unwrap_or_else(|| format!("NVIDIA GPU {idx}"));
            devices.push(NvmlDevice {
                id: format!("nvidia:{idx}"),
                name,
                handle: dev_handle,
            });
        }

        if devices.is_empty() {
            // SAFETY: NVML was initialized above; shut it down and close `handle`.
            unsafe {
                let _ = shutdown();
                libc::dlclose(handle);
            }
            return None;
        }

        Some(Self {
            handle,
            shutdown,
            get_name,
            get_util,
            get_mem,
            get_clock,
            get_temp,
            get_power,
            devices,
        })
    }

    pub fn sample_device(&self, dev: &NvmlDevice) -> GpuSnapshot {
        let busy_percent = self
            .get_util
            .and_then(|f| {
                let mut util = NvmlUtilization { gpu: 0, memory: 0 };
                // SAFETY: `dev.handle` is a valid NVML device handle and `util` is initialized.
                if unsafe { f(dev.handle, &mut util) } == NVML_SUCCESS {
                    Some((util.gpu as f32).clamp(0.0, 100.0))
                } else {
                    None
                }
            })
            .unwrap_or(0.0);

        let (vram_used_bytes, vram_total_bytes) = self
            .get_mem
            .and_then(|f| {
                let mut mem = NvmlMemory {
                    total: 0,
                    free: 0,
                    used: 0,
                };
                // SAFETY: `dev.handle` is a valid NVML device handle and `mem` is initialized.
                if unsafe { f(dev.handle, &mut mem) } == NVML_SUCCESS {
                    Some((mem.used, mem.total))
                } else {
                    None
                }
            })
            .unwrap_or((0, 0));

        let sclk_mhz = self.get_clock.and_then(|f| {
            let mut mhz: c_uint = 0;
            // SAFETY: `dev.handle` is a valid NVML device handle and `mhz` is writable.
            if unsafe { f(dev.handle, NVML_CLOCK_GRAPHICS, &mut mhz) } == NVML_SUCCESS {
                Some(mhz)
            } else {
                None
            }
        });

        let temp_c = self.get_temp.and_then(|f| {
            let mut temp: c_uint = 0;
            // SAFETY: `dev.handle` is a valid NVML device handle and `temp` is writable.
            if unsafe { f(dev.handle, NVML_TEMPERATURE_GPU, &mut temp) } == NVML_SUCCESS {
                Some(temp as f32)
            } else {
                None
            }
        });

        let power_watts = self.get_power.and_then(|f| {
            let mut mw: c_uint = 0;
            // SAFETY: `dev.handle` is a valid NVML device handle and `mw` is writable.
            if unsafe { f(dev.handle, &mut mw) } == NVML_SUCCESS {
                Some(mw as f32 / 1000.0)
            } else {
                None
            }
        });

        let _ = self.get_name; // retained for completeness; name is cached in NvmlDevice

        GpuSnapshot {
            id: dev.id.clone(),
            name: dev.name.clone(),
            busy_percent,
            vram_used_bytes,
            vram_total_bytes,
            sclk_mhz,
            temp_c,
            power_watts,
            fan_rpm: None,
        }
    }
}

fn open_nvml_library() -> Option<*mut c_void> {
    for lib in ["libnvidia-ml.so.1", "libnvidia-ml.so"] {
        let Ok(c_lib) = CString::new(lib) else {
            continue;
        };
        // SAFETY: `c_lib` is a valid NUL-terminated static library name.
        let handle = unsafe { libc::dlopen(c_lib.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
        if !handle.is_null() {
            return Some(handle);
        }
    }
    None
}

fn load_sym<T: Copy>(handle: *mut c_void, name: &CStr) -> Option<T> {
    // SAFETY: `handle` is a valid dlopen handle and `name` is NUL-terminated.
    let sym = unsafe { libc::dlsym(handle, name.as_ptr()) };
    if sym.is_null() {
        return None;
    }
    // SAFETY: Caller specifies the exact C ABI function pointer type matching `name`,
    // and we verified `sym` is non-null.
    let f: T = unsafe { std::mem::transmute_copy(&sym) };
    Some(f)
}

fn read_device_name(get_name: Option<FnGetName>, dev: *mut c_void) -> Option<String> {
    let f = get_name?;
    let mut buf = [0_u8; 96];
    // SAFETY: `dev` is a valid NVML device handle and `buf` provides `buf.len()` writable bytes.
    if unsafe { f(dev, buf.as_mut_ptr().cast::<c_char>(), buf.len() as c_uint) } != NVML_SUCCESS {
        return None;
    }
    let name = CStr::from_bytes_until_nul(&buf)
        .ok()
        .map(|s| s.to_string_lossy().trim().to_string())?;
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}
