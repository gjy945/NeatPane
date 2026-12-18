//! Core Audio render endpoint enumeration and default-device switching.
//!
//! Enumeration is documented (`IMMDeviceEnumerator`); switching the default
//! output uses the well-known `IPolicyConfig::SetDefaultEndpoint` entry at
//! vtable slot 10 (the API Windows Settings itself uses).

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Com::{CLSCTX_ALL, CLSCTX_INPROC_SERVER};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioOutputDevice {
    pub id: String,
    pub name: String,
}

fn pcwstr_to_string(ptr: PWSTR) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut length = 0usize;
    // SAFETY: the caller guarantees a NUL-terminated wide string.
    unsafe {
        while *ptr.0.add(length) != 0 {
            length += 1;
        }
        let slice = std::slice::from_raw_parts(ptr.0, length);
        let text = String::from_utf16_lossy(slice);
        CoTaskMemFree(Some(ptr.0 as *const core::ffi::c_void));
        text
    }
}

/// Logical id of the current default render endpoint (empty when unknown).
pub fn default_output_device_id() -> String {
    // SAFETY: standard Core Audio activation; failures map to empty string.
    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return String::new();
        };
        let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else {
            return String::new();
        };
        let Ok(id) = device.GetId() else {
            return String::new();
        };
        pcwstr_to_string(id)
    }
}

/// Lists active render endpoints with their friendly names.
pub fn list_output_devices() -> Vec<AudioOutputDevice> {
    // SAFETY: standard Core Audio enumeration; COM pointers are released
    // before returning and property strings are freed with CoTaskMemFree.
    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return Vec::new();
        };
        let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
            return Vec::new();
        };
        let count = collection.GetCount().unwrap_or(0);
        let mut devices = Vec::with_capacity(count as usize);
        for index in 0..count {
            let Ok(device) = collection.Item(index) else {
                continue;
            };
            let id = match device.GetId() {
                Ok(id) => pcwstr_to_string(id),
                Err(_) => continue,
            };
            let mut name = String::new();
            if let Ok(store) = device.OpenPropertyStore(STGM_READ) {
                if let Ok(value) = store.GetValue(&PKEY_Device_FriendlyName) {
                    if let Ok(text) = PropVariantToStringAlloc(&value) {
                        name = pcwstr_to_string(text);
                    }
                }
            }
            if name.is_empty() {
                name = format!("输出设备 {}", index + 1);
            }
            devices.push(AudioOutputDevice { id, name });
        }
        devices
    }
}

/// Sets `device_id` as the default output for all roles using
/// `IPolicyConfig::SetDefaultEndpoint`.
pub fn set_default_output_device(device_id: &str) -> Result<(), String> {
    // SAFETY: the COM object is created through CoCreateInstance and the
    // vtable slot matches IPolicyConfig (Win7+) as used by Windows Settings.
    unsafe {
        let clsid = windows::core::GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
        let unknown: windows::core::IUnknown =
            CoCreateInstance(&clsid, None::<&windows::core::IUnknown>, CLSCTX_INPROC_SERVER)
                .map_err(|error| format!("IPolicyConfig CoCreateInstance: {error}"))?;
        let raw = windows::core::Interface::as_raw(&unknown);
        let vtable = *(raw as *const *const *const core::ffi::c_void);
        // IPolicyConfig: 0..9 getters/setters, 10 SetDefaultEndpoint, 11 SetEndpointVisibility.
        let set_default: unsafe extern "system" fn(
            *mut core::ffi::c_void,
            PCWSTR,
            i32,
        ) -> windows::core::HRESULT =
            std::mem::transmute(vtable.add(10).read());
        let wide: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();
        // eConsole (0), eMultimedia (1), eCommunications (2) all follow the new default.
        for role in 0..=2 {
            let hr = set_default(raw as *mut core::ffi::c_void, PCWSTR(wide.as_ptr()), role);
            hr.ok()
                .map_err(|error| format!("SetDefaultEndpoint(role {role}): {error}"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumeration_is_safe_when_com_is_available_or_not() {
        // Never panics even when no audio endpoint exists.
        let devices = list_output_devices();
        for device in &devices {
            assert!(!device.name.is_empty());
        }
        let _default = default_output_device_id();
    }
}
