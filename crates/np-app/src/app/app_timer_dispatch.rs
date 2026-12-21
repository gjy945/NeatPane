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
        // The overlay, control and input windows share this dispatcher, but
        // timer ids are per-window. Shell progress dialogs owned by the
        // control window also use low timer ids (notably id 2), so overlay
        // timers must never be handled for messages delivered to another
        // window. Otherwise a WM_TIMER(2) from a copy dialog is mistaken for
        // SHELL_CHANGE_TIMER_ID and reloads the whole desktop in a tight loop.
        let overlay_window = hwnd == self.hwnd;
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
        } else if timer_id == SHELL_CHANGE_TIMER_ID && overlay_window {
            // SAFETY: kills the debounce timer owned by the overlay.
            unsafe {
                let _ = KillTimer(Some(hwnd), SHELL_CHANGE_TIMER_ID);
            }
            if self.shell_file_operation_in_flight > 0 || self.reloading {
                self.shell_change_deferred = true;
            } else if !self.mouse_down {
                self.reload_items_with_layout(false);
            }
        } else if timer_id == crate::constants::RECYCLE_BIN_POLL_TIMER_ID && overlay_window {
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
            // Restore the Explorer-owned desktop host first. Hook injection can
            // take time while the new taskbar XAML tree is still starting up.
            unsafe { self.watch_desktop_host() };
            // SAFETY: reads the system tick counter.
            let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
            if self.is_system_taskbar_hook_required(&self.dock_settings)
                && (self.system_taskbar_backdrop_refresh_tick == 0
                    || now.wrapping_sub(self.system_taskbar_backdrop_refresh_tick) >= 1500)
            {
                self.refresh_system_taskbar_appearance(true, false);
            }
        } else if timer_id == crate::constants::WIDGET_REFRESH_TIMER_ID && overlay_window {
            if let Some(engine) = self.widget_engine.as_mut() {
                engine.tick_runtime();
            }
            self.poll_display_topology();
            // SAFETY: reads the system tick counter.
            let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
            let foreground_tick = crate::app::app_taskbar_integration::DOCK_FOREGROUND_CHANGED_TICK
                .load(std::sync::atomic::Ordering::Relaxed);
            let window_state_tick =
                crate::app::app_taskbar_integration::DOCK_WINDOW_LIST_CHANGED_TICK
                    .load(std::sync::atomic::Ordering::Relaxed);
            let dock_state_changed = foreground_tick != self.dock_running_windows_foreground_tick
                || window_state_tick != self.dock_running_windows_state_tick;
            let fallback_refresh_due = self.dock_running_windows_refresh_tick == 0
                || now.wrapping_sub(self.dock_running_windows_refresh_tick) >= 10000;
            if self.general_settings.dock_enabled && (dock_state_changed || fallback_refresh_due) {
                self.refresh_dock_running_windows(true, HWND::default());
            }
        } else if timer_id == crate::constants::ISLAND_TIMER_ID {
            self.island_tick();
        } else if timer_id == crate::constants::FLOATING_DOCK_EDGE_SWIPE_TIMER_ID {
            unsafe { self.update_floating_dock_edge_swipe() };
        } else if timer_id == crate::constants::TASKBAR_REVEAL_GUARD_TIMER_ID && overlay_window {
            self.update_system_taskbar_reveal_guard();
            // SAFETY: reads the system tick counter.
            let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
            let foreground_tick = crate::app::app_taskbar_integration::DOCK_FOREGROUND_CHANGED_TICK
                .load(std::sync::atomic::Ordering::Relaxed);
            let window_state_tick =
                crate::app::app_taskbar_integration::SYSTEM_TASKBAR_WINDOW_STATE_CHANGED_TICK
                    .load(std::sync::atomic::Ordering::Relaxed);
            let foreground_changed = foreground_tick != 0
                && foreground_tick != self.system_taskbar_backdrop_foreground_tick;
            let window_state_changed =
                window_state_tick != self.system_taskbar_window_state_observed_tick;
            let window_state_refresh_due = window_state_changed
                && (self.system_taskbar_window_scan_tick == 0
                    || now.wrapping_sub(self.system_taskbar_window_scan_tick) >= 250);
            let foreground_settling = foreground_tick != 0
                && now.wrapping_sub(foreground_tick) <= 400
                && now.wrapping_sub(self.system_taskbar_backdrop_refresh_tick) >= 100;
            if self.is_system_taskbar_hook_required(&self.dock_settings)
                && (foreground_changed || window_state_refresh_due || foreground_settling)
            {
                let taskbar_appearance_applied = self.refresh_system_taskbar_appearance(true, true);
                self.system_taskbar_backdrop_foreground_tick = foreground_tick;
                if taskbar_appearance_applied
                    && !self.hwnd.0.is_null()
                    && unsafe {
                        windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool()
                    }
                {
                    // SAFETY: plain invalidation of the overlay window.
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(self.hwnd),
                            None,
                            false,
                        );
                    }
                }
            }
        } else if timer_id == HIDDEN_HINT_TIMER_ID && overlay_window {
            // SAFETY: reads the system tick counter.
            let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
            if now.wrapping_sub(self.hidden_hint_start_tick) >= HIDDEN_HINT_VISIBLE_MS {
                self.show_hidden_hint = false;
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the overlay window.
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(self.hwnd),
                            None,
                            false,
                        );
                    }
                }
            }
        } else if timer_id == WIDGET_ADDED_HINT_TIMER_ID && overlay_window {
            // SAFETY: reads the system tick counter.
            let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
            if now.wrapping_sub(self.widget_added_hint_start_tick) >= WIDGET_ADDED_HINT_VISIBLE_MS {
                self.show_widget_added_hint = false;
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the overlay window.
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(self.hwnd),
                            None,
                            false,
                        );
                    }
                }
            }
        } else if timer_id == crate::constants::COLLECTION_POPUP_DWELL_TIMER_ID && overlay_window {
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
                self.present_pointer_interaction_frame();
                self.invalidate_floating_dock_window(true);
            }
        } else if timer_id == crate::constants::COLLECTION_GROUP_TAB_DWELL_TIMER_ID
            && overlay_window
        {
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
                self.present_pointer_interaction_frame();
                self.invalidate_floating_dock_window(true);
            }
        } else if timer_id == crate::constants::OLE_DRAG_UI_PUMP_TIMER_ID && overlay_window {
            if !self.drag_drop_controller.is_self_drag_active() {
                if !self.hwnd.0.is_null()
                    && unsafe {
                        windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool()
                    }
                {
                    // SAFETY: kills the pump timer owned by the overlay window.
                    unsafe {
                        let _ =
                            KillTimer(Some(self.hwnd), crate::constants::OLE_DRAG_UI_PUMP_TIMER_ID);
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
            let _ = self.flush_pending_composition_commit();
        } else if timer_id == crate::constants::DOCK_WINDOW_PREVIEW_HOVER_TIMER_ID && overlay_window
        {
            self.on_dock_window_preview_hover_timer();
        } else if timer_id == crate::constants::DOCK_HANDOFF_DWELL_TIMER_ID && overlay_window {
            if !self.drag_session.is_active() || self.dock_handoff_dwell_index == usize::MAX {
                // SAFETY: kills the dwell timer owned by the overlay window.
                unsafe {
                    let _ = KillTimer(Some(hwnd), crate::constants::DOCK_HANDOFF_DWELL_TIMER_ID);
                }
                self.dock_handoff_dwell_ready = false;
                return;
            }
            if self.dock_handoff_dwell_elapsed_ms() >= crate::constants::DOCK_HANDOFF_DWELL_DELAY_MS
            {
                let dwell_point = self.drag_session.current_point();
                let folder_entry = self
                    .get_dock_container_at_point(dwell_point)
                    .and_then(|dock| {
                        // SAFETY: dock containers live in the app-owned runtime tree.
                        let dock = unsafe { &mut *dock };
                        dock.entry_at_point(dwell_point)
                    })
                    .and_then(|entry| {
                        // SAFETY: the entry item is cached by the dock container.
                        let entry_index = unsafe { (*entry).entry_index() };
                        self.dock_entries
                            .get(entry_index)
                            .cloned()
                            .map(|entry| (entry_index, entry))
                    })
                    .filter(|(_, entry)| self.is_folder_dock_entry(entry));
                if let Some((entry_index, _)) = folder_entry {
                    self.reset_dock_handoff_dwell();
                    self.open_dock_folder_popup_at(entry_index, dwell_point);
                    if !self.drag_drop_controller.is_external_drag_active() {
                        let packed = i64::from(dwell_point.x & 0xFFFF)
                            | (i64::from(dwell_point.y & 0xFFFF) << 16);
                        // SAFETY: refreshes hover/drag state against the open popup.
                        unsafe {
                            self.on_mouse_move(
                                windows::Win32::Foundation::WPARAM(0),
                                windows::Win32::Foundation::LPARAM(packed as isize),
                            );
                        }
                    }
                    if !self.hwnd.0.is_null() {
                        // SAFETY: plain invalidation of the overlay window.
                        let _ = unsafe {
                            windows::Win32::Graphics::Gdi::InvalidateRect(
                                Some(self.hwnd),
                                None,
                                false,
                            )
                        };
                    }
                    self.present_pointer_interaction_frame();
                    self.present_desktop_pointer_update();
                    self.invalidate_floating_dock_window(true);
                    return;
                }
                self.dock_handoff_dwell_ready = true;
                // SAFETY: kills the dwell timer owned by the overlay window.
                unsafe {
                    let _ = KillTimer(Some(hwnd), crate::constants::DOCK_HANDOFF_DWELL_TIMER_ID);
                }
                if !self.drag_drop_controller.is_external_drag_active() {
                    let packed = i64::from(dwell_point.x & 0xFFFF)
                        | (i64::from(dwell_point.y & 0xFFFF) << 16);
                    // SAFETY: refreshes hover/drag state after the dwell fired.
                    unsafe {
                        self.on_mouse_move(
                            windows::Win32::Foundation::WPARAM(0),
                            windows::Win32::Foundation::LPARAM(packed as isize),
                        );
                    }
                }
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the overlay window.
                    let _ = unsafe {
                        windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false)
                    };
                }
                self.present_pointer_interaction_frame();
                self.present_desktop_pointer_update();
                self.invalidate_floating_dock_window(true);
            }
        } else {
            let _ = DESKTOP_HOST_WATCH_TIMER_ID;
        }
    }
}
