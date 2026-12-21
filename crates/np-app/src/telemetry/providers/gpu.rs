//! GPU engine utilization provider backed by PDH English counters.

use windows::core::PCWSTR;
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PdhRemoveCounter, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER,
    PDH_HQUERY, PDH_MORE_DATA,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuSample {
    pub usage_percent: f32,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

// SAFETY: PDH handles are created and used exclusively on the provider thread
// after the sampler is moved; the raw pointers are never shared concurrently.
unsafe impl Send for GpuSampler {}

pub struct GpuSampler {
    query: Option<PDH_HQUERY>,
    counter: Option<PDH_HCOUNTER>,
    failed: bool,
}

impl GpuSampler {
    pub fn new() -> Self {
        Self {
            query: None,
            counter: None,
            failed: false,
        }
    }

    fn init(&mut self) -> bool {
        if self.failed {
            return false;
        }
        if self.query.is_some() {
            return true;
        }
        let mut query = PDH_HQUERY::default();
        // SAFETY: valid out pointer for the query handle.
        if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) } != 0 {
            self.failed = true;
            return false;
        }
        let paths = [
            "\\GPU Engine(*engtype_3D)\\Utilization Percentage",
            "\\GPU Engine(*engtype_Graphics)\\Utilization Percentage",
            "\\GPU Engine(*)\\Utilization Percentage",
        ];
        let mut counter = PDH_HCOUNTER::default();
        let mut added = false;
        for path in paths {
            let path_w = wide(path);
            // SAFETY: NUL-terminated path and writable counter handle.
            if unsafe { PdhAddEnglishCounterW(query, PCWSTR(path_w.as_ptr()), 0, &mut counter) }
                == 0
            {
                added = true;
                break;
            }
        }
        if !added {
            // SAFETY: closes the query opened above.
            let _ = unsafe { PdhCloseQuery(query) };
            self.failed = true;
            return false;
        }
        // SAFETY: primes the counter so the next collect yields a delta.
        let _ = unsafe { PdhCollectQueryData(query) };
        self.query = Some(query);
        self.counter = Some(counter);
        true
    }

    fn read_usage(&self) -> f32 {
        let Some(counter) = self.counter else {
            return 0.0;
        };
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
        if status != PDH_MORE_DATA || item_count == 0 {
            return 0.0;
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
            return 0.0;
        }
        let mut max_value = 0.0f64;
        for index in 0..item_count as usize {
            // SAFETY: item_count entries were written into `items`.
            let value = unsafe { (*items.add(index)).FmtValue.Anonymous.doubleValue };
            if value > max_value {
                max_value = value;
            }
        }
        max_value.clamp(0.0, 100.0) as f32
    }

    pub fn sample(&mut self) -> Result<GpuSample, String> {
        if !self.init() {
            return Err("GPU engine counters unavailable".to_owned());
        }
        let Some(query) = self.query else {
            return Err("GPU engine counters unavailable".to_owned());
        };
        // SAFETY: live PDH query handle.
        let _ = unsafe { PdhCollectQueryData(query) };
        Ok(GpuSample {
            usage_percent: self.read_usage(),
        })
    }
}

impl Drop for GpuSampler {
    fn drop(&mut self) {
        if let Some(counter) = self.counter.take() {
            // SAFETY: counter was created for this query.
            let _ = unsafe { PdhRemoveCounter(counter) };
        }
        if let Some(query) = self.query.take() {
            // SAFETY: query handle is owned by this sampler.
            let _ = unsafe { PdhCloseQuery(query) };
        }
    }
}

impl Default for GpuSampler {
    fn default() -> Self {
        Self::new()
    }
}
