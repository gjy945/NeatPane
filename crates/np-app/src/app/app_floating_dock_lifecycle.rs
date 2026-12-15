//! Port of the legacy `src/app/app_floating_dock_lifecycle.cpp`.
//!
//! Floating-Dock hotkey, edge-swipe and outside-click lifecycle.

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MapWindowPoints, MonitorFromPoint, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT, VK_LBUTTON,
    VK_MBUTTON, VK_RBUTTON,
};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowRect, IsWindow, IsWindowVisible, KillTimer, SetTimer,
};

use crate::app::desktop_app::{
    DesktopApp, FloatingDockCloseFocusPolicy, FloatingDockPostCloseAction,
};
use crate::constants::{
    FLOATING_DOCK_EDGE_SWIPE_INTERVAL_MS, FLOATING_DOCK_EDGE_SWIPE_TIMER_ID, FLOATING_DOCK_HOTKEY_ID,
};
use crate::floating_dock_rules::{
    can_run_post_close_action_immediately, has_any_summon_trigger, has_new_pointer_button_press,
    scale_edge_swipe_dip, should_dismiss_for_pointer_down, EdgeSwipeDetector, EDGE_SWIPE_BAND_DIP,
    EDGE_SWIPE_MAXIMUM_DURATION_MS, EDGE_SWIPE_TRAVEL_DIP,
};

impl DesktopApp {
    /// Legacy `UnregisterFloatingDockHotkey`.
    pub(crate) unsafe fn unregister_floating_dock_hotkey(&mut self) {
        if self.floating_dock_hotkey_registered && !self.floating_dock_hotkey_hwnd.0.is_null() {
            let _ = unsafe {
                UnregisterHotKey(
                    Some(self.floating_dock_hotkey_hwnd),
                    FLOATING_DOCK_HOTKEY_ID,
                )
            };
        }
        if !self.floating_dock_edge_swipe_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.floating_dock_edge_swipe_hwnd)) }.as_bool()
        {
            // SAFETY: stops the sampler owned by this app.
            let _ = unsafe {
                KillTimer(
                    Some(self.floating_dock_edge_swipe_hwnd),
                    FLOATING_DOCK_EDGE_SWIPE_TIMER_ID,
                )
            };
        }
        self.floating_dock_hotkey_registered = false;
        self.floating_dock_hotkey_hwnd = HWND::default();
        self.floating_dock_edge_swipe_hwnd = HWND::default();
        self.floating_dock_edge_swipe_detector = EdgeSwipeDetector::default();
        self.floating_dock_pointer_buttons_down = 0;
    }

    /// Legacy `ApplyFloatingDockHotkey`.
    pub(crate) unsafe fn apply_floating_dock_hotkey(&mut self) {
        unsafe { self.unregister_floating_dock_hotkey() };
        if !self.general_settings.dock_enabled
            || !has_any_summon_trigger(
                self.dock_settings.floating_shortcut_mode,
                self.dock_settings.floating_edge_swipe_enabled,
            )
        {
            unsafe { self.close_floating_dock(true, FloatingDockCloseFocusPolicy::default()) };
            return;
        }

        // Register on the independent top-level control window. The desktop input
        // HWND is a 1x1 child of Explorer's current desktop host and can be
        // reparented or recreated while Explorer settles, which makes it a poor
        // long-lived WM_HOTKEY endpoint.
        let target = if !self.control_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.control_hwnd)) }.as_bool()
        {
            self.control_hwnd
        } else if !self.input_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.input_hwnd)) }.as_bool()
        {
            self.input_hwnd
        } else {
            self.hwnd
        };
        if target.0.is_null() {
            return;
        }

        if self.dock_settings.floating_shortcut_mode {
            let modifiers =
                HOT_KEY_MODIFIERS(self.dock_settings.floating_hotkey_modifiers | MOD_NOREPEAT.0);
            let registered = unsafe {
                RegisterHotKey(
                    Some(target),
                    FLOATING_DOCK_HOTKEY_ID,
                    modifiers,
                    self.dock_settings.floating_hotkey_virtual_key,
                )
            }
            .is_ok();
            self.floating_dock_hotkey_registered = registered;
            let hotkey_text = crate::navigation_settings::format_navigation_hotkey(
                &crate::navigation_settings::NavigationSettings {
                    modifiers: self.dock_settings.floating_hotkey_modifiers,
                    virtual_key: self.dock_settings.floating_hotkey_virtual_key,
                    ..Default::default()
                },
            );
            if registered {
                self.floating_dock_hotkey_hwnd = target;
                crate::utils::write_diagnostic_log_entry(
                    &format!("Floating Dock hotkey {} registered", hotkey_text),
                    crate::utils::DiagnosticLogLevel::Info,
                );
            } else {
                crate::utils::write_diagnostic_log_entry(
                    &format!("Floating Dock hotkey {} registration failed", hotkey_text),
                    crate::utils::DiagnosticLogLevel::Error,
                );
            }
        }

        // This lightweight control timer serves both optional edge-swipe
        // recognition and mandatory outside-click dismissal. Keeping both in one
        // sampler prevents competing GetAsyncKeyState calls from consuming the
        // same click transition.
        // SAFETY: starts the sampler on the hotkey endpoint.
        if unsafe {
            SetTimer(
                Some(target),
                FLOATING_DOCK_EDGE_SWIPE_TIMER_ID,
                FLOATING_DOCK_EDGE_SWIPE_INTERVAL_MS,
                None,
            )
        } != 0
        {
            self.floating_dock_edge_swipe_hwnd = target;
        }
    }

    /// Legacy `UpdateFloatingDockEdgeSwipe`.
    pub(crate) unsafe fn update_floating_dock_edge_swipe(&mut self) {
        const LEFT_BUTTON_BIT: u32 = 1 << 0;
        const RIGHT_BUTTON_BIT: u32 = 1 << 1;
        const MIDDLE_BUTTON_BIT: u32 = 1 << 2;
        // SAFETY: plain asynchronous key state queries.
        let left_state = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16;
        let right_state = unsafe { GetAsyncKeyState(VK_RBUTTON.0 as i32) } as u16;
        let middle_state = unsafe { GetAsyncKeyState(VK_MBUTTON.0 as i32) } as u16;
        let buttons_down = (if (left_state & 0x8000) != 0 {
            LEFT_BUTTON_BIT
        } else {
            0
        }) | (if (right_state & 0x8000) != 0 {
            RIGHT_BUTTON_BIT
        } else {
            0
        }) | (if (middle_state & 0x8000) != 0 {
            MIDDLE_BUTTON_BIT
        } else {
            0
        });
        let pressed_since_last_sample = (if (left_state & 1) != 0 {
            LEFT_BUTTON_BIT
        } else {
            0
        }) | (if (right_state & 1) != 0 {
            RIGHT_BUTTON_BIT
        } else {
            0
        }) | (if (middle_state & 1) != 0 {
            MIDDLE_BUTTON_BIT
        } else {
            0
        });
        let pointer_pressed = has_new_pointer_button_press(
            buttons_down,
            self.floating_dock_pointer_buttons_down,
            pressed_since_last_sample,
        );
        let left_button_pressed = ((buttons_down & LEFT_BUTTON_BIT) != 0
            && (self.floating_dock_pointer_buttons_down & LEFT_BUTTON_BIT) == 0)
            || (pressed_since_last_sample & LEFT_BUTTON_BIT) != 0;
        self.floating_dock_pointer_buttons_down = buttons_down;
        if (buttons_down & LEFT_BUTTON_BIT) == 0 && !self.mouse_down {
            // A menu can consume the original Dock button-down completely. In
            // that case no Dock button-up handler will clear the one-shot release
            // suppression, so retire it after the physical press has ended.
            self.dock_suppress_click_release_entry = usize::MAX;
        }

        let mut cursor = POINT::default();
        // SAFETY: plain cursor query.
        if unsafe { GetCursorPos(&mut cursor) }.is_err() {
            self.floating_dock_edge_swipe_detector.reset();
            return;
        }

        let mut desktop_point = cursor;
        if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            // SAFETY: maps the screen point into desktop coordinates.
            let _ = unsafe { ScreenToClient(self.hwnd, &mut desktop_point) };
        } else {
            desktop_point.x -= self.virtual_left;
            desktop_point.y -= self.virtual_top;
        }

        if self.floating_dock_visible && pointer_pressed {
            if left_button_pressed
                && unsafe {
                    self.try_activate_dock_popup_from_menu_pointer_press(
                        desktop_point,
                        cursor,
                        (buttons_down & LEFT_BUTTON_BIT) != 0,
                    )
                }
            {
                self.floating_dock_edge_swipe_detector.reset();
                return;
            }
            // The thumbnail preview panel belongs to the Dock's interactive
            // surface. A press there (card click or close button) must not be read
            // as an outside click that tears the host down mid-click; the
            // preview's own button-up handler owns that click.
            let mut preview_desktop_rect = RECT::default();
            if let Some(preview) = self.dock_window_preview.as_ref() {
                if preview.is_visible()
                    && !self.hwnd.0.is_null()
                    && unsafe { IsWindow(Some(self.hwnd)) }.as_bool()
                {
                    let mut preview_screen_rect = RECT::default();
                    // SAFETY: plain window-rect query.
                    if unsafe { GetWindowRect(preview.get_window(), &mut preview_screen_rect) }
                        .is_ok()
                    {
                        let mut points = [
                            POINT {
                                x: preview_screen_rect.left,
                                y: preview_screen_rect.top,
                            },
                            POINT {
                                x: preview_screen_rect.right,
                                y: preview_screen_rect.bottom,
                            },
                        ];
                        // SAFETY: maps the two corners into desktop coordinates.
                        unsafe {
                            MapWindowPoints(None, Some(self.hwnd), &mut points);
                        }
                        preview_desktop_rect = RECT {
                            left: points[0].x,
                            top: points[0].y,
                            right: points[1].x,
                            bottom: points[1].y,
                        };
                    }
                }
            }
            // The quick-navigation interaction rect lands with its suite.
            let quick_navigation_interaction_rect = RECT::default();
            // SAFETY: plain runtime queries.
            if should_dismiss_for_pointer_down(
                self.drag_session.is_active()
                    || self.drag_drop_controller.is_external_drag_active(),
                self.has_active_context_menu_session(),
                desktop_point,
                &self.floating_dock_rect,
                &self.floating_dock_popup_rect,
                &preview_desktop_rect,
                &quick_navigation_interaction_rect,
            ) {
                unsafe { self.close_floating_dock(true, FloatingDockCloseFocusPolicy::default()) };
                self.floating_dock_edge_swipe_detector.reset();
                return;
            }
        }

        if !self.general_settings.dock_enabled
            || !self.dock_settings.floating_edge_swipe_enabled
            || self.drag_session.is_active()
            || buttons_down != 0
        {
            self.floating_dock_edge_swipe_detector.reset();
            return;
        }

        // SAFETY: plain monitor query.
        let monitor = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONULL) };
        let mut monitor_info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..MONITORINFO::default()
        };
        if monitor.0.is_null()
            // SAFETY: the monitor info output is writable.
            || !unsafe { GetMonitorInfoW(monitor, &mut monitor_info) }.as_bool()
        {
            self.floating_dock_edge_swipe_detector.reset();
            return;
        }

        // A monitor outside the configured Dock scope must not redirect the
        // gesture to a Dock on another display.
        let dock = self.select_floating_dock_container_for_monitor(monitor.0 as isize);
        if dock.is_null() {
            self.floating_dock_edge_swipe_detector.reset();
            return;
        }
        // SAFETY: the selected container lives in the runtime tree.
        let dock_bounds = unsafe { (*dock).get_bounds() };
        let dock_center = POINT {
            x: (dock_bounds.left + dock_bounds.right) / 2 + self.virtual_left,
            y: (dock_bounds.top + dock_bounds.bottom) / 2 + self.virtual_top,
        };
        // SAFETY: plain monitor query.
        if unsafe { MonitorFromPoint(dock_center, MONITOR_DEFAULTTONEAREST) } != monitor {
            self.floating_dock_edge_swipe_detector.reset();
            return;
        }

        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        // SAFETY: the DPI outputs are writable.
        if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_err() {
            dpi_x = 96;
        }
        let edge_band = scale_edge_swipe_dip(EDGE_SWIPE_BAND_DIP, dpi_x);
        let required_travel = scale_edge_swipe_dip(EDGE_SWIPE_TRAVEL_DIP, dpi_x);
        // SAFETY: plain tick query.
        let tick = unsafe { GetTickCount() };
        let triggered = self.floating_dock_edge_swipe_detector.update(
            cursor,
            &monitor_info.rcMonitor,
            self.dock_settings.position,
            tick,
            edge_band,
            required_travel,
            EDGE_SWIPE_MAXIMUM_DURATION_MS,
        );
        if triggered && !self.floating_dock_visible {
            crate::utils::write_diagnostic_log_entry(
                "Floating Dock edge swipe received",
                crate::utils::DiagnosticLogLevel::Info,
            );
            unsafe { self.show_floating_dock() };
        }
    }

    /// Legacy `CloseFloatingDockThen`.
    pub(crate) unsafe fn close_floating_dock_then(
        &mut self,
        action: Option<FloatingDockPostCloseAction>,
        close_dock_popup: bool,
        focus_policy: FloatingDockCloseFocusPolicy,
    ) {
        let floating_window_visible = !self.floating_dock_hwnd.0.is_null()
            // SAFETY: plain window state query.
            && unsafe { IsWindowVisible(self.floating_dock_hwnd) }.as_bool();
        if can_run_post_close_action_immediately(
            self.floating_dock_visible,
            self.floating_dock_close_pending,
            floating_window_visible,
        ) {
            if let Some(mut action) = action {
                action(self);
            }
            return;
        }

        self.floating_dock_post_close_action = action;
        unsafe { self.close_floating_dock(close_dock_popup, focus_policy) };
    }
}
