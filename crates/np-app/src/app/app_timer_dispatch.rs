//! Port of the legacy `src/app/app_timer_dispatch.cpp` (ported branches).
//!
//! Animation, dwell and subsystem timers are translated together with the
//! subsystem that owns them; the branches below are the ones whose state is
//! already part of the Rust app.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::KillTimer;

use crate::app::desktop_app::DesktopApp;
use crate::constants::{
    DESKTOP_HOST_WATCH_TIMER_ID, DISPLAY_TOPOLOGY_REFRESH_TIMER_ID, HIDDEN_HINT_TIMER_ID,
    HIDDEN_HINT_VISIBLE_MS, SHELL_CHANGE_TIMER_ID, WIDGET_ADDED_HINT_TIMER_ID,
    WIDGET_ADDED_HINT_VISIBLE_MS,
};

impl DesktopApp {
    /// Legacy `OnTimer`.
    pub(crate) unsafe fn on_timer(&mut self, timer_id: usize, hwnd: HWND) {
        if timer_id == DISPLAY_TOPOLOGY_REFRESH_TIMER_ID {
            if !self.control_hwnd.0.is_null() {
                // SAFETY: kills the debounce timer owned by the app.
                unsafe {
                    let _ = KillTimer(Some(self.control_hwnd), DISPLAY_TOPOLOGY_REFRESH_TIMER_ID);
                }
            }
            if !self.hwnd.0.is_null() {
                // SAFETY: kills the debounce timer owned by the app.
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), DISPLAY_TOPOLOGY_REFRESH_TIMER_ID);
                }
            }
            self.refresh_display_topology_if_changed();
        } else if timer_id == SHELL_CHANGE_TIMER_ID {
            // SAFETY: kills the debounce timer owned by the overlay.
            unsafe {
                let _ = KillTimer(Some(hwnd), SHELL_CHANGE_TIMER_ID);
            }
            if !self.mouse_down && !self.reloading {
                self.reload_items_with_layout(false);
            }
        } else if timer_id == crate::constants::DESKTOP_HOST_WATCH_TIMER_ID {
            unsafe { self.watch_desktop_host() };
        } else if timer_id == HIDDEN_HINT_TIMER_ID {
            // SAFETY: reads the system tick counter.
            let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
            if now.wrapping_sub(self.hidden_hint_start_tick) >= HIDDEN_HINT_VISIBLE_MS {
                self.show_hidden_hint = false;
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the overlay window.
                    unsafe {
                        let _ =
                            windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
                    }
                }
            }
        } else if timer_id == WIDGET_ADDED_HINT_TIMER_ID {
            // SAFETY: reads the system tick counter.
            let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
            if now.wrapping_sub(self.widget_added_hint_start_tick) >= WIDGET_ADDED_HINT_VISIBLE_MS
            {
                self.show_widget_added_hint = false;
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the overlay window.
                    unsafe {
                        let _ =
                            windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
                    }
                }
            }
        } else {
            let _ = DESKTOP_HOST_WATCH_TIMER_ID;
            // Remaining timers (popup dwell, dock handoff, OLE pump, quick
            // navigation animation) land with their owning subsystems.
        }
    }
}
