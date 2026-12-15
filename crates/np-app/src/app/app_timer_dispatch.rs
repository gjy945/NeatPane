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
        } else if timer_id == crate::constants::RECYCLE_BIN_POLL_TIMER_ID {
            let duration = self
                .recycle_bin_poll_state
                .last_query_duration_ms
                .load(std::sync::atomic::Ordering::SeqCst);
            let next_interval = if duration >= 30000 {
                crate::constants::RECYCLE_BIN_POLL_HUGE_INTERVAL_MS
            } else if duration >= 5000 {
                crate::constants::RECYCLE_BIN_POLL_VERY_LONG_INTERVAL_MS
            } else if duration >= 1000 {
                crate::constants::RECYCLE_BIN_POLL_LONG_INTERVAL_MS
            } else if duration >= 200 {
                crate::constants::RECYCLE_BIN_POLL_MEDIUM_INTERVAL_MS
            } else {
                crate::constants::RECYCLE_BIN_POLL_INTERVAL_MS
            };
            if next_interval != self.recycle_bin_poll_interval_ms
                && !self.hwnd.0.is_null()
                && unsafe {
                    windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool()
                }
            {
                // SAFETY: the overlay window owns the poll timer.
                unsafe {
                    windows::Win32::UI::WindowsAndMessaging::SetTimer(
                        Some(self.hwnd),
                        crate::constants::RECYCLE_BIN_POLL_TIMER_ID,
                        next_interval,
                        None,
                    );
                }
            }
            self.recycle_bin_poll_interval_ms = next_interval;
            self.check_recycle_bin_status();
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
        } else if timer_id == crate::constants::COLLECTION_POPUP_DWELL_TIMER_ID {
            let candidate = self.popup_dwell_controller.candidate();
            if !self.drag_session.is_active()
                || candidate >= self.widgets.len()
                || candidate == self.popup_widget_index
            {
                self.popup_dwell_controller.reset();
                // SAFETY: kills the dwell timer owned by the overlay window.
                unsafe {
                    let _ = KillTimer(
                        Some(hwnd),
                        crate::constants::COLLECTION_POPUP_DWELL_TIMER_ID,
                    );
                }
                return;
            }

            // SAFETY: reads the system tick counter.
            let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
            if self.try_open_dwell_collection_popup(now) {
                // SAFETY: kills the dwell timer owned by the overlay window.
                unsafe {
                    let _ = KillTimer(
                        Some(hwnd),
                        crate::constants::COLLECTION_POPUP_DWELL_TIMER_ID,
                    );
                }
                let point = self.last_mouse_point;
                let packed = i64::from(point.x & 0xFFFF) | (i64::from(point.y & 0xFFFF) << 16);
                // SAFETY: refreshes hover/drag state against the new popup.
                unsafe {
                    self.on_mouse_move(
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(packed as isize),
                    );
                }
            }
        } else if timer_id == crate::constants::COLLECTION_GROUP_TAB_DWELL_TIMER_ID {
            if !self.drag_session.is_active()
                || self.collection_group_tab_dwell_widget_index >= self.widgets.len()
                || self.collection_group_tab_dwell_id.is_empty()
            {
                self.collection_group_tab_dwell_widget_index = usize::MAX;
                self.collection_group_tab_dwell_id.clear();
                // SAFETY: kills the dwell timer owned by the overlay window.
                unsafe {
                    let _ = KillTimer(
                        Some(hwnd),
                        crate::constants::COLLECTION_GROUP_TAB_DWELL_TIMER_ID,
                    );
                }
                return;
            }

            // SAFETY: reads the system tick counter.
            let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
            if self.try_activate_collection_group_tab(now) {
                // SAFETY: kills the dwell timer owned by the overlay window.
                unsafe {
                    let _ = KillTimer(
                        Some(hwnd),
                        crate::constants::COLLECTION_GROUP_TAB_DWELL_TIMER_ID,
                    );
                }
                let point = self.last_mouse_point;
                let packed = i64::from(point.x & 0xFFFF) | (i64::from(point.y & 0xFFFF) << 16);
                // SAFETY: refreshes hover/drag state against the new tab.
                unsafe {
                    self.on_mouse_move(
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(packed as isize),
                    );
                }
            }
        } else if timer_id == crate::constants::OLE_DRAG_UI_PUMP_TIMER_ID {
            if !self.drag_drop_controller.is_self_drag_active() {
                if !self.hwnd.0.is_null()
                    && unsafe {
                        windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd))
                            .as_bool()
                    }
                {
                    // SAFETY: kills the pump timer owned by the overlay window.
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), crate::constants::OLE_DRAG_UI_PUMP_TIMER_ID);
                    }
                }
                return;
            }
            // `DoDragDrop` dispatches window messages but does not return
            // control to the app loop. Bridge its nested loop to the waitable
            // scheduler so popup/hit animations keep advancing.
            if self.scheduler.has_scheduled_work() {
                self.scheduler.dispatch_due();
            }
            // `FlushPendingCompositionCommit` lands with the composition suite.
        } else if timer_id == crate::constants::DOCK_WINDOW_PREVIEW_HOVER_TIMER_ID {
            self.on_dock_window_preview_hover_timer();
        } else {
            let _ = DESKTOP_HOST_WATCH_TIMER_ID;
            // Remaining timers (dock handoff, quick navigation animation)
            // land with their owning subsystems.
        }
    }
}
