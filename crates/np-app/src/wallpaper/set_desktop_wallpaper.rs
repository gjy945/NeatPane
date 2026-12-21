//! Port of the legacy `src/wallpaper/set_desktop_wallpaper.h/.cpp`.
//!
//! System desktop wallpaper via the `IDesktopWallpaper` COM interface.

use std::ffi::c_void;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_LOCAL_SERVER};
use windows::Win32::UI::Shell::{DesktopWallpaper, IDesktopWallpaper};

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

unsafe fn pwstr_to_string(ptr: PWSTR) -> String {
    if ptr.0.is_null() {
        return String::new();
    }
    let mut length = 0usize;
    // SAFETY: `ptr` points to a NUL-terminated wide string allocated by COM.
    while unsafe { *ptr.0.add(length) } != 0 {
        length += 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr.0, length) };
    String::from_utf16_lossy(slice)
}

fn create_wallpaper() -> Option<IDesktopWallpaper> {
    // SAFETY: standard COM activation of the out-of-proc DesktopWallpaper
    // class; callers must have COM initialized as in the legacy app.
    unsafe { CoCreateInstance(&DesktopWallpaper, None, CLSCTX_LOCAL_SERVER) }.ok()
}

/// Sets the system desktop wallpaper. An empty `monitor_id` targets all
/// monitors.
pub fn set_system_desktop_wallpaper(image_path: &str, monitor_id: &str) -> bool {
    if image_path.is_empty() {
        return false;
    }
    if !std::fs::metadata(image_path).is_ok() {
        return false;
    }
    let Some(wallpaper) = create_wallpaper() else {
        return false;
    };
    let monitor = if monitor_id.is_empty() {
        None
    } else {
        Some(wide(monitor_id))
    };
    let image = wide(image_path);
    let monitor_ptr = match &monitor {
        Some(buffer) => PCWSTR(buffer.as_ptr()),
        None => PCWSTR::null(),
    };
    // SAFETY: both strings are NUL-terminated for the duration of the call.
    unsafe {
        wallpaper
            .SetWallpaper(monitor_ptr, PCWSTR(image.as_ptr()))
            .is_ok()
    }
}

/// Enumerates system monitor ids.
pub fn enumerate_desktop_monitors() -> Vec<String> {
    let mut monitors = Vec::new();
    let Some(wallpaper) = create_wallpaper() else {
        return monitors;
    };
    // SAFETY: COM method returns the monitor count.
    let Ok(count) = (unsafe { wallpaper.GetMonitorDevicePathCount() }) else {
        return monitors;
    };
    for index in 0..count {
        // SAFETY: index is below the reported count; returned string owned by
        // COM and freed below.
        if let Ok(id) = unsafe { wallpaper.GetMonitorDevicePathAt(index) } {
            if !id.0.is_null() {
                let text = unsafe { pwstr_to_string(id) };
                monitors.push(text);
                // SAFETY: COM task-allocated string from GetMonitorDevicePathAt.
                unsafe { CoTaskMemFree(Some(id.0 as *const c_void)) };
            }
        }
    }
    monitors
}

/// Reads the current system desktop wallpaper path (first monitor).
pub fn get_system_desktop_wallpaper() -> String {
    let Some(wallpaper) = create_wallpaper() else {
        return String::new();
    };
    // SAFETY: COM method returns a task-allocated wide string.
    let Ok(path) = (unsafe { wallpaper.GetWallpaper(PCWSTR::null()) }) else {
        return String::new();
    };
    if path.0.is_null() {
        return String::new();
    }
    let result = unsafe { pwstr_to_string(path) };
    // SAFETY: COM task-allocated string from GetWallpaper.
    unsafe { CoTaskMemFree(Some(path.0 as *const c_void)) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_or_missing_image_fails_without_com() {
        assert!(!set_system_desktop_wallpaper("", ""));
        assert!(!set_system_desktop_wallpaper(
            "C:\\np_missing_wallpaper_12345.jpg",
            ""
        ));
    }
}
