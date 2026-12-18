//! Physical memory usage provider backed by `GlobalMemoryStatusEx`.

use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MemorySample {
    pub used_bytes: u64,
    pub total_bytes: u64,
    pub usage_percent: f32,
}

pub struct MemorySampler;

impl MemorySampler {
    pub fn new() -> Self {
        Self
    }

    pub fn sample(&mut self) -> Result<MemorySample, String> {
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..MEMORYSTATUSEX::default()
        };
        // SAFETY: `status.dwLength` is initialized and the struct is writable.
        unsafe { GlobalMemoryStatusEx(&mut status) }
            .map_err(|error| format!("GlobalMemoryStatusEx: {error}"))?;
        let total = status.ullTotalPhys;
        let used = total.saturating_sub(status.ullAvailPhys);
        let percent = if total > 0 {
            ((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32
        } else {
            0.0
        };
        Ok(MemorySample {
            used_bytes: used,
            total_bytes: total,
            usage_percent: percent,
        })
    }
}

impl Default for MemorySampler {
    fn default() -> Self {
        Self::new()
    }
}
