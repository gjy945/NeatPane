//! Keyboard layout switching for the IME badge.

use windows::Win32::Foundation::{LPARAM, WPARAM};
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
