//! Default audio render endpoint volume provider (volume scalar + mute flag)
//! backed by Core Audio `IAudioEndpointVolume`.

use windows::core::Interface;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VolumeSample {
    pub volume: f32,
    pub muted: bool,
}

fn default_endpoint_volume() -> Result<IAudioEndpointVolume, String> {
    // SAFETY: standard Core Audio activation; COM failures are returned.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|error| format!("MMDeviceEnumerator: {error}"))?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|error| format!("GetDefaultAudioEndpoint: {error}"))?;
        device
            .Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
            .map_err(|error| format!("IAudioEndpointVolume: {error}"))
    }
}

pub struct VolumeSampler {
    com_initialized: bool,
}

impl VolumeSampler {
    pub fn new() -> Self {
        // SAFETY: initializes the provider thread's COM apartment once.
        let com_initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        Self { com_initialized }
    }

    pub fn sample(&mut self) -> Result<VolumeSample, String> {
        let endpoint = default_endpoint_volume()?;
        // SAFETY: interface calls on a live endpoint volume object.
        unsafe {
            let volume = endpoint
                .GetMasterVolumeLevelScalar()
                .map_err(|error| format!("GetMasterVolumeLevelScalar: {error}"))?;
            let muted = endpoint
                .GetMute()
                .map_err(|error| format!("GetMute: {error}"))?
                .as_bool();
            Ok(VolumeSample {
                volume: volume.clamp(0.0, 1.0),
                muted,
            })
        }
    }
}

impl Drop for VolumeSampler {
    fn drop(&mut self) {
        if self.com_initialized {
            // SAFETY: balances the successful CoInitializeEx in `new`.
            unsafe { CoUninitialize() };
        }
    }
}

impl Default for VolumeSampler {
    fn default() -> Self {
        Self::new()
    }
}

/// Reads the default render endpoint volume/mute on the UI thread.
pub fn read_default_volume() -> Result<VolumeSample, String> {
    let endpoint = default_endpoint_volume()?;
    // SAFETY: interface calls on a live endpoint volume object.
    unsafe {
        let volume = endpoint
            .GetMasterVolumeLevelScalar()
            .map_err(|error| format!("GetMasterVolumeLevelScalar: {error}"))?;
        let muted = endpoint
            .GetMute()
            .map_err(|error| format!("GetMute: {error}"))?
            .as_bool();
        Ok(VolumeSample {
            volume: volume.clamp(0.0, 1.0),
            muted,
        })
    }
}

/// Sets the default render endpoint volume scalar (0..1). Raising volume from
/// zero also unmutes, matching the Windows volume flyout behavior.
pub fn set_default_volume(volume: f32) -> Result<(), String> {
    let endpoint = default_endpoint_volume()?;
    let clamped = volume.clamp(0.0, 1.0);
    // SAFETY: interface calls on a live endpoint volume object.
    unsafe {
        endpoint
            .SetMasterVolumeLevelScalar(clamped, std::ptr::null())
            .map_err(|error| format!("SetMasterVolumeLevelScalar: {error}"))?;
        if clamped > 0.0 {
            let muted = endpoint
                .GetMute()
                .map_err(|error| format!("GetMute: {error}"))?
                .as_bool();
            if muted {
                endpoint
                    .SetMute(false, std::ptr::null())
                    .map_err(|error| format!("SetMute: {error}"))?;
            }
        }
    }
    Ok(())
}

/// Sets the default render endpoint mute state.
pub fn set_default_mute(muted: bool) -> Result<(), String> {
    let endpoint = default_endpoint_volume()?;
    // SAFETY: interface calls on a live endpoint volume object.
    unsafe {
        endpoint
            .SetMute(muted, std::ptr::null())
            .map_err(|error| format!("SetMute: {error}"))
    }
}

/// Toggles mute on the default render endpoint (UI-thread click action).
pub fn toggle_default_mute() -> Result<bool, String> {
    let endpoint = default_endpoint_volume()?;
    // SAFETY: interface calls on a live endpoint volume object.
    unsafe {
        let muted = endpoint
            .GetMute()
            .map_err(|error| format!("GetMute: {error}"))?
            .as_bool();
        let next = !muted;
        endpoint
            .SetMute(next, std::ptr::null())
            .map_err(|error| format!("SetMute: {error}"))?;
        Ok(next)
    }
}

// Interface trait import kept for older windows-rs versions where Activate
// needs an explicit import.
#[allow(dead_code)]
fn _interface_anchor<T: Interface>() {}
