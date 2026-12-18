//! CPU utilization provider backed by `GetSystemTimes`.

use std::time::Duration;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::GetSystemTimes;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CpuSample {
    pub usage_percent: f32,
}

fn filetime_to_u64(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

fn read_times() -> Result<(u64, u64, u64), String> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: all three outputs are writable stack values.
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }
        .map_err(|error| format!("GetSystemTimes: {error}"))?;
    Ok((
        filetime_to_u64(idle),
        filetime_to_u64(kernel),
        filetime_to_u64(user),
    ))
}

pub struct CpuSampler {
    previous: Option<(u64, u64, u64)>,
}

impl CpuSampler {
    pub fn new() -> Self {
        Self { previous: None }
    }

    pub fn sample(&mut self) -> Result<CpuSample, String> {
        if self.previous.is_none() {
            // Take an immediate baseline, then a short follow-up window so the
            // very first published value is already meaningful.
            self.previous = Some(read_times()?);
            std::thread::sleep(Duration::from_millis(120));
        }
        let current = read_times()?;
        let previous = self.previous.replace(current).unwrap_or(current);
        let kernel_delta = current.1.wrapping_sub(previous.1);
        let user_delta = current.2.wrapping_sub(previous.2);
        let total = kernel_delta.saturating_add(user_delta);
        if total == 0 {
            return Ok(CpuSample { usage_percent: 0.0 });
        }
        let idle_delta = current.0.wrapping_sub(previous.0);
        let busy = total.saturating_sub(idle_delta);
        let percent = ((busy as f64 / total as f64) * 100.0).clamp(0.0, 100.0);
        Ok(CpuSample {
            usage_percent: percent as f32,
        })
    }
}

impl Default for CpuSampler {
    fn default() -> Self {
        Self::new()
    }
}
