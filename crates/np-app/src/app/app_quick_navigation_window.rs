//! Port of the legacy `src/app/app_quick_navigation_window.cpp`
//! (hotkey registration subset).

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT,
};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

use crate::app::desktop_app::DesktopApp;
use crate::constants::QUICK_NAVIGATION_HOTKEY_ID;

impl DesktopApp {
    /// Legacy `UnregisterNavigationHotkey`.
    pub(crate) unsafe fn unregister_navigation_hotkey(&mut self) {
        if self.navigation_hotkey_registered && !self.navigation_hotkey_hwnd.0.is_null() {
            let _ = unsafe {
                UnregisterHotKey(
                    Some(self.navigation_hotkey_hwnd),
                    QUICK_NAVIGATION_HOTKEY_ID,
                )
            };
        }
        self.navigation_hotkey_registered = false;
        self.navigation_hotkey_hwnd = HWND::default();
    }

    /// Legacy `ApplyNavigationHotkey`.
    pub(crate) unsafe fn apply_navigation_hotkey(&mut self) {
        unsafe { self.unregister_navigation_hotkey() };
        if !self.navigation_settings.enabled || self.navigation_settings.virtual_key == 0 {
            return;
        }

        let hotkey_window = if !self.input_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.input_hwnd)).as_bool() }
        {
            self.input_hwnd
        } else if !self.control_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.control_hwnd)).as_bool() }
        {
            self.control_hwnd
        } else {
            self.hwnd
        };
        if hotkey_window.0.is_null() {
            return;
        }

        let modifiers = HOT_KEY_MODIFIERS(self.navigation_settings.modifiers | MOD_NOREPEAT.0);
        let registered = unsafe {
            RegisterHotKey(
                Some(hotkey_window),
                QUICK_NAVIGATION_HOTKEY_ID,
                modifiers,
                self.navigation_settings.virtual_key,
            )
        }
        .is_ok();
        self.navigation_hotkey_registered = registered;
        if registered {
            self.navigation_hotkey_hwnd = hotkey_window;
        }
    }
}
