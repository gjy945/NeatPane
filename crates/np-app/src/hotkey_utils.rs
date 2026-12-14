//! Port of the legacy `src/hotkey_utils.h` / `src/hotkey_utils.cpp`.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT,
};

/// Checks whether a global hotkey combination can be registered.
///
/// Registers with a temporary id and immediately unregisters it.
pub fn is_hotkey_available(hwnd: HWND, modifiers: u32, virtual_key: u32) -> bool {
    if hwnd.0.is_null() || virtual_key == 0 {
        return true; // Clearing the hotkey has no conflict concept.
    }
    const PROBE_ID: i32 = 9000;
    // SAFETY: `hwnd` is the caller's window and the temporary id is removed below.
    let ok = unsafe { RegisterHotKey(Some(hwnd), PROBE_ID, HOT_KEY_MODIFIERS(modifiers | MOD_NOREPEAT.0), virtual_key) };
    if ok.is_ok() {
        // SAFETY: balances the registration above.
        let _ = unsafe { UnregisterHotKey(Some(hwnd), PROBE_ID) };
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_window_and_zero_key_are_available() {
        assert!(is_hotkey_available(HWND::default(), 0, 0x41));
        assert!(is_hotkey_available(HWND::default(), 0, 0));
    }
}
