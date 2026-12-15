//! Port of the legacy `src/app/app_floating_dock_lifecycle.cpp`
//! (hotkey lifecycle subset; the floating window itself lands with its
//! window/interaction files).

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT,
};
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, IsWindowVisible, KillTimer};

use crate::app::desktop_app::{
    DesktopApp, FloatingDockCloseFocusPolicy, FloatingDockPostCloseAction,
};
use crate::constants::{FLOATING_DOCK_EDGE_SWIPE_TIMER_ID, FLOATING_DOCK_HOTKEY_ID};
use crate::floating_dock_rules::{can_run_post_close_action_immediately, has_any_summon_trigger};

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
        self.floating_dock_hotkey_registered = false;
        self.floating_dock_hotkey_hwnd = HWND::default();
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
            return;
        }

        let target = if !self.control_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.control_hwnd)).as_bool() }
        {
            self.control_hwnd
        } else if !self.input_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.input_hwnd)).as_bool() }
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
            if registered {
                self.floating_dock_hotkey_hwnd = target;
            }
        }
    }

    /// Legacy `CloseFloatingDockThen`.
    pub(crate) fn close_floating_dock_then(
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

        // The floating-window close handoff (`floatingDockPostCloseAction_`
        // plus `CloseFloatingDock`) lands with the floating dock window suite.
        // Until then the floating layer is never visible, so the immediate
        // path above always runs.
        let _ = (action, close_dock_popup, focus_policy);
    }
}

/// Keeps the edge-swipe timer constant referenced until the floating window
/// port consumes it.
#[allow(dead_code)]
const _EDGE_SWIPE_TIMER: usize = FLOATING_DOCK_EDGE_SWIPE_TIMER_ID;

/// Keeps `KillTimer` imported for the window lifecycle translation unit.
#[allow(dead_code)]
unsafe fn _kill_edge_swipe_timer(hwnd: HWND) {
    let _ = unsafe { KillTimer(Some(hwnd), FLOATING_DOCK_EDGE_SWIPE_TIMER_ID) };
}
