//! Battery / AC power provider backed by `GetSystemPowerStatus`.

use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BatterySample {
    pub available: bool,
    pub percent: f32,
    pub plugged_in: bool,
    pub charging: bool,
}

pub struct BatterySampler;

impl BatterySampler {
    pub fn new() -> Self {
        Self
    }

    pub fn sample(&mut self) -> Result<BatterySample, String> {
        let mut status = SYSTEM_POWER_STATUS::default();
        // SAFETY: `status` is writable and sized by its type.
        unsafe { GetSystemPowerStatus(&mut status) }
            .map_err(|error| format!("GetSystemPowerStatus: {error}"))?;
        let available = status.BatteryFlag != 128 && status.BatteryLifePercent != 255;
        Ok(BatterySample {
            available,
            percent: if available {
                f32::from(status.BatteryLifePercent).clamp(0.0, 100.0)
            } else {
                0.0
            },
            plugged_in: status.ACLineStatus == 1,
            charging: (status.BatteryFlag & 8) != 0,
        })
    }
}

impl Default for BatterySampler {
    fn default() -> Self {
        Self::new()
    }
}
