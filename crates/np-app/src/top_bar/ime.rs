//! Keyboard layout switching for the IME badge.

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, GetKeyboardLayoutList, HKL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, PostMessageW, WM_INPUTLANGCHANGEREQUEST,
};

/// Pure helper: returns the next layout index after `current` in `count`.
pub fn next_layout_index(current: usize, count: usize) -> usize {
    if count == 0 {
        0
    } else {
        (current + 1) % count
    }
}

/// One installed keyboard layout shown in the IME context menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutInfo {
    pub hkl: isize,
    pub label: String,
    pub active: bool,
}

fn layout_registry_text(lang_id: u16) -> Option<String> {
    let path = format!("SYSTEM\\CurrentControlSet\\Control\\Keyboard Layouts\\0000{:04X}", lang_id);
    let path_wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let value_wide: Vec<u16> = "Layout Text".encode_utf16().chain(std::iter::once(0)).collect();
    let mut buffer = [0u16; 256];
    let mut bytes = (buffer.len() * std::mem::size_of::<u16>()) as u32;
    // SAFETY: registry query writes at most `bytes` into the buffer.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            windows::core::PCWSTR(path_wide.as_ptr()),
            windows::core::PCWSTR(value_wide.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status.is_err() {
        return None;
    }
    let units = (bytes as usize / 2).min(buffer.len());
    let end = buffer[..units].iter().position(|&c| c == 0).unwrap_or(units);
    if end == 0 {
        None
    } else {
        Some(String::from_utf16_lossy(&buffer[..end]))
    }
}

/// Enumerates the installed keyboard layouts with readable labels and marks
/// the layout active in the foreground thread.
pub fn installed_keyboard_layouts() -> Vec<LayoutInfo> {
    let mut layouts = [HKL::default(); 32];
    // SAFETY: writable fixed-size HKL array.
    let count = unsafe { GetKeyboardLayoutList(Some(&mut layouts)) }.max(0) as usize;
    let foreground = unsafe { GetForegroundWindow() };
    let current = if foreground.0.is_null() {
        HKL::default()
    } else {
        let thread_id = unsafe { GetWindowThreadProcessId(foreground, None) };
        unsafe { GetKeyboardLayout(thread_id) }
    };
    let mut result = Vec::with_capacity(count);
    for layout in layouts.iter().take(count) {
        let raw = layout.0 as usize;
        if raw == 0 {
            continue;
        }
        let lang_id = (raw & 0xFFFF) as u16;
        let label = layout_registry_text(lang_id).unwrap_or_else(|| format!("输入法 0x{raw:04X}"));
        result.push(LayoutInfo {
            hkl: layout.0 as isize,
            label,
            active: layout.0 == current.0,
        });
    }
    result
}

/// Posts `WM_INPUTLANGCHANGEREQUEST` for `hkl` to the foreground window.
pub fn switch_foreground_layout(hkl: isize) -> Result<(), String> {
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0.is_null() {
        return Err("no foreground window".to_owned());
    }
    // SAFETY: posts an input-language change request to the foreground window.
    unsafe {
        PostMessageW(
            Some(foreground),
            WM_INPUTLANGCHANGEREQUEST,
            WPARAM(0),
            LPARAM(hkl),
        )
        .map_err(|error| format!("PostMessageW: {error}"))
    }
}

/// Cycles the foreground window's thread to the next installed keyboard
/// layout by posting `WM_INPUTLANGCHANGEREQUEST`.
pub fn cycle_foreground_keyboard_layout() -> Result<String, String> {
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0.is_null() {
        return Err("no foreground window".to_owned());
    }
    let thread_id = unsafe { GetWindowThreadProcessId(foreground, None) };
    let current = unsafe { GetKeyboardLayout(thread_id) };
    let mut layouts = [HKL::default(); 32];
    // SAFETY: writable fixed-size HKL array.
    let count = unsafe { GetKeyboardLayoutList(Some(&mut layouts)) }.max(0) as usize;
    if count <= 1 {
        return Err("single keyboard layout".to_owned());
    }
    let current_index = layouts[..count]
        .iter()
        .position(|layout| layout.0 == current.0)
        .unwrap_or(0);
    let next = layouts[next_layout_index(current_index, count)];
    // SAFETY: posts an input-language change request to the foreground window.
    unsafe {
        let _ = PostMessageW(
            Some(foreground),
            WM_INPUTLANGCHANGEREQUEST,
            WPARAM(0),
            LPARAM(next.0 as isize),
        );
    }
    Ok(format!("{:?}", next.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_cycle_wraps() {
        assert_eq!(next_layout_index(0, 3), 1);
        assert_eq!(next_layout_index(2, 3), 0);
        assert_eq!(next_layout_index(0, 0), 0);
        assert_eq!(next_layout_index(5, 1), 0);
    }
}
