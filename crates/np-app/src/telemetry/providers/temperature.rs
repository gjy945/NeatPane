//! CPU / GPU temperature provider: ACPI thermal-zone PDH counters for the
//! CPU-side reading and NVIDIA NVML (`nvml.dll`) for the GPU reading.
//!
//! Both sources are optional: machines without the thermal counter or without
//! an NVIDIA driver simply publish `None` for that half and the HUD renders a
//! placeholder instead of failing the whole provider.

use std::ffi::c_void;

use windows::core::{w, PCSTR, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PdhRemoveCounter, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER,
    PDH_HQUERY, PDH_MORE_DATA,
};

fn wide_cstr(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TemperatureSample {
    pub cpu_c: Option<f32>,
    pub gpu_c: Option<f32>,
}

const KELVIN_OFFSET: f64 = 273.15;
/// Plausible ACPI thermal-zone readings in Kelvin (about -25 °C .. 177 °C).
const MIN_THERMAL_KELVIN: f64 = 248.0;
const MAX_THERMAL_KELVIN: f64 = 450.0;
const NVML_TEMPERATURE_GPU: u32 = 0;

fn cpu_temp_from_thermals(values: &[f64]) -> Option<f32> {
    let mut hottest: Option<f32> = None;
    for value in values {
        if !value.is_finite() || !(MIN_THERMAL_KELVIN..=MAX_THERMAL_KELVIN).contains(value) {
            continue;
        }
        let celsius = (*value - KELVIN_OFFSET) as f32;
        if hottest.is_none_or(|current| celsius > current) {
            hottest = Some(celsius);
        }
    }
    hottest.map(|celsius| celsius.clamp(-20.0, 150.0))
}

type NvmlInitFn = unsafe extern "system" fn() -> i32;
type NvmlShutdownFn = unsafe extern "system" fn() -> i32;
type NvmlGetCountFn = unsafe extern "system" fn(*mut u32) -> i32;
type NvmlGetHandleFn = unsafe extern "system" fn(u32, *mut *mut c_void) -> i32;
type NvmlGetTemperatureFn = unsafe extern "system" fn(*mut c_void, u32, *mut u32) -> i32;

struct NvmlHandle {
    module: HMODULE,
    shutdown: NvmlShutdownFn,
    device: *mut c_void,
    get_temperature: NvmlGetTemperatureFn,
}

fn nvml_proc<T: Copy>(module: HMODULE, name: &str) -> Option<T> {
    let mut bytes = name.as_bytes().to_vec();
    bytes.push(0);
    // SAFETY: the module handle stays loaded for the lifetime of `NvmlHandle`
    // and each named export's signature is asserted by the caller.
    unsafe {
        let address = GetProcAddress(module, PCSTR(bytes.as_ptr()))?;
        Some(std::mem::transmute_copy::<
            unsafe extern "system" fn() -> isize,
            T,
        >(&address))
    }
}

fn load_nvml() -> Option<NvmlHandle> {
    // SAFETY: plain loader call; a missing nvml.dll is an expected fallback.
    let module = unsafe { LoadLibraryW(w!("nvml.dll")) }.ok()?;
    let init: NvmlInitFn = nvml_proc(module, "nvmlInit_v2")?;
    let shutdown: NvmlShutdownFn = nvml_proc(module, "nvmlShutdown")?;
    let get_count: NvmlGetCountFn = nvml_proc(module, "nvmlDeviceGetCount_v2")?;
    let get_handle: NvmlGetHandleFn = nvml_proc(module, "nvmlDeviceGetHandleByIndex_v2")?;
    let get_temperature: NvmlGetTemperatureFn = nvml_proc(module, "nvmlDeviceGetTemperature")?;
    // SAFETY: function pointers were resolved from the loaded NVML module.
    if unsafe { init() } != 0 {
        // SAFETY: balances LoadLibraryW.
        let _ = unsafe { FreeLibrary(module) };
        return None;
    }
    let mut count = 0u32;
    let mut device: *mut c_void = std::ptr::null_mut();
    // SAFETY: out pointers are writable and NVML is initialized.
    let ready = unsafe { get_count(&mut count) } == 0
        && count > 0
        && unsafe { get_handle(0, &mut device) } == 0
        && !device.is_null();
    if !ready {
        // SAFETY: balances the successful `init()` above.
        let _ = unsafe { shutdown() };
        // SAFETY: balances LoadLibraryW.
        let _ = unsafe { FreeLibrary(module) };
        return None;
    }
    Some(NvmlHandle {
        module,
        shutdown,
        device,
        get_temperature,
    })
}

fn read_formatted_array(counter: PDH_HCOUNTER) -> Vec<f64> {
    let mut buf_size = 0u32;
    let mut item_count = 0u32;
    // SAFETY: first call queries the required buffer size only.
    let status = unsafe {
        PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut buf_size,
            &mut item_count,
            None,
        )
    };
    if status != PDH_MORE_DATA || item_count == 0 || buf_size == 0 {
        return Vec::new();
    }
    let mut buf: Vec<u64> = vec![0; (buf_size as usize).div_ceil(8)];
    let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
    // SAFETY: buffer sized from the PDH_MORE_DATA response.
    let status = unsafe {
        PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut buf_size,
            &mut item_count,
            Some(items),
        )
    };
    if status != 0 || item_count == 0 {
        return Vec::new();
    }
    let mut values = Vec::with_capacity(item_count as usize);
    for index in 0..item_count as usize {
        // SAFETY: item_count entries were written into `items`.
        values.push(unsafe { (*items.add(index)).FmtValue.Anonymous.doubleValue });
    }
    values
}

// SAFETY: PDH/Module handles are used exclusively on the provider thread after
// the sampler is moved; no raw pointer is shared concurrently.
unsafe impl Send for TemperatureSampler {}

pub struct TemperatureSampler {
    cpu_query: Option<PDH_HQUERY>,
    cpu_counter: Option<PDH_HCOUNTER>,
    cpu_failed: bool,
    gpu_checked: bool,
    gpu: Option<NvmlHandle>,
}

impl TemperatureSampler {
    pub fn new() -> Self {
        Self {
            cpu_query: None,
            cpu_counter: None,
            cpu_failed: false,
            gpu_checked: false,
            gpu: None,
        }
    }

    fn init_cpu(&mut self) -> bool {
        if self.cpu_failed {
            return false;
        }
        if self.cpu_query.is_some() {
            return true;
        }
        let mut query = PDH_HQUERY::default();
        // SAFETY: valid out pointer for the query handle.
        if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) } != 0 {
            self.cpu_failed = true;
            return false;
        }
        let path = wide_cstr("\\Thermal Zone Information(*)\\Temperature");
        let mut counter = PDH_HCOUNTER::default();
        // SAFETY: NUL-terminated path and writable counter handle.
        if unsafe { PdhAddEnglishCounterW(query, PCWSTR(path.as_ptr()), 0, &mut counter) } != 0 {
            // SAFETY: closes the query opened above.
            let _ = unsafe { PdhCloseQuery(query) };
            self.cpu_failed = true;
            return false;
        }
        // SAFETY: primes the wildcard counter so the next collect yields data.
        let _ = unsafe { PdhCollectQueryData(query) };
        self.cpu_query = Some(query);
        self.cpu_counter = Some(counter);
        true
    }

    fn read_cpu(&mut self) -> Option<f32> {
        if !self.init_cpu() {
            return None;
        }
        let (Some(query), Some(counter)) = (self.cpu_query, self.cpu_counter) else {
            return None;
        };
        // SAFETY: live PDH query handle owned by this sampler.
        if unsafe { PdhCollectQueryData(query) } != 0 {
            return None;
        }
        let values = read_formatted_array(counter);
        cpu_temp_from_thermals(&values)
    }

    fn read_gpu(&mut self) -> Option<f32> {
        if !self.gpu_checked {
            self.gpu_checked = true;
            self.gpu = load_nvml();
        }
        let gpu = self.gpu.as_ref()?;
        let mut temperature = 0u32;
        // SAFETY: device handle came from NVML and the out pointer is valid.
        let status =
            unsafe { (gpu.get_temperature)(gpu.device, NVML_TEMPERATURE_GPU, &mut temperature) };
        if status == 0 && (1..200).contains(&temperature) {
            Some(temperature as f32)
        } else {
            None
        }
    }

    pub fn sample(&mut self) -> Result<TemperatureSample, String> {
        Ok(TemperatureSample {
            cpu_c: self.read_cpu(),
            gpu_c: self.read_gpu(),
        })
    }
}

impl Default for TemperatureSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TemperatureSampler {
    fn drop(&mut self) {
        if let Some(counter) = self.cpu_counter.take() {
            // SAFETY: counter was created for this query.
            let _ = unsafe { PdhRemoveCounter(counter) };
        }
        if let Some(query) = self.cpu_query.take() {
            // SAFETY: query handle is owned by this sampler.
            let _ = unsafe { PdhCloseQuery(query) };
        }
        if let Some(gpu) = self.gpu.take() {
            // SAFETY: balances the successful NVML init and LoadLibraryW.
            let _ = unsafe { (gpu.shutdown)() };
            let _ = unsafe { FreeLibrary(gpu.module) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_temperature_picks_hottest_plausible_thermal_zone() {
        assert_eq!(cpu_temp_from_thermals(&[]), None);
        // 0 K / 0 / NaN placeholders and implausible values are ignored.
        assert_eq!(cpu_temp_from_thermals(&[0.0, f64::NAN, 9999.0, 10.0]), None);
        let temp = cpu_temp_from_thermals(&[0.0, 335.0, 310.0, f64::NAN, 9999.0])
            .expect("valid thermal reading");
        assert!((temp - 61.85).abs() < 0.05, "got {temp}");
    }
}
