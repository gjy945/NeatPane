//! Control-window half of legacy `src/app/app_window_dispatch.cpp`.
//!
//! The main and input window procedures live in `desktop_app.rs`; this file
//! adds the dedicated control window that owns the tray icon, hotkeys and the
//! desktop-host watchdog.

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, FindWindowW, GetWindowLongPtrW, GetWindowThreadProcessId, KillTimer,
    PostQuitMessage, SetWindowLongPtrW, GWLP_USERDATA, WM_CLOSE, WM_COMMAND, WM_NCCREATE,
    WM_TIMER,
};

use crate::app::desktop_app::DesktopApp;
use crate::constants::{
    ACTIVATE_EXISTING_INSTANCE_MESSAGE, DESKTOP_PASSTHROUGH_HOLD_TIMER_ID,
    DESKTOP_PASSTHROUGH_HOTKEY_ID, DISPLAY_TOPOLOGY_REFRESH_TIMER_ID,
    FLOATING_DOCK_HOTKEY_ID, QUICK_NAVIGATION_HOTKEY_ID, SHELL_FILE_OPERATION_COMPLETED_MESSAGE,
};

impl DesktopApp {
    /// Legacy static `ControlWndProc` adapter.
    pub(crate) unsafe extern "system" fn control_wnd_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let app = if message == WM_NCCREATE {
            let create =
                lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW;
            let app = if let Some(create) = create.as_ref() {
                create.lpCreateParams as *mut Self
            } else {
                std::ptr::null_mut()
            };
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, app as isize) };
            app
        } else {
            unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Self }
        };
        if let Some(app) = unsafe { app.as_mut() } {
            let result = unsafe { app.handle_control_message(hwnd, message, wparam, lparam) };
            app.flush_native_menu_presentation();
            return result;
        }
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    /// Legacy `HandleControlMessage`.
    pub(crate) unsafe fn handle_control_message(
        &mut self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if let Some(result) = self.handle_shell_context_menu_message(message, wparam, lparam) {
            return result;
        }

        if self.system_taskbar_task_view_state_message != 0
            && message == self.system_taskbar_task_view_state_message
        {
            let visible = wparam.0 != 0;
            if self.system_taskbar_task_view_active != visible {
                self.system_taskbar_task_view_active = visible;
                crate::app::app_taskbar_integration::SYSTEM_TASKBAR_WINDOW_STATE_CHANGED_TICK
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            return LRESULT(0);
        }
        if self.taskbar_restart_message != 0 && message == self.taskbar_restart_message {
            crate::dock_settings::notify_system_taskbar_created();
            self.system_taskbar_backdrop_refresh_tick = 0;
            self.system_taskbar_task_view_active = false;
            self.system_taskbar_windows.clear();
            self.restart_system_taskbar_shell_visibility_detectors();
            crate::app::app_taskbar_integration::SYSTEM_TASKBAR_WINDOW_STATE_CHANGED_TICK
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut explorer_process_id = 0u32;
            if let Ok(taskbar) = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) } {
                unsafe { GetWindowThreadProcessId(taskbar, Some(&mut explorer_process_id)) };
            }
            // Explorer can broadcast TaskbarCreated more than once while its
            // shell windows settle. Rebuild the desktop pipeline once per
            // Explorer PID.
            if explorer_process_id == 0
                || explorer_process_id != self.desktop_host_explorer_process_id
            {
                self.explorer_desktop_recreate_pending = true;
            }
            unsafe { self.recover_desktop_host_after_explorer_restart() };
            return LRESULT(0);
        }

        match message {
            crate::constants::FLOATING_DOCK_BACKDROP_COMMIT_MESSAGE => {
                unsafe { self.finalize_floating_dock_backdrop_cleanup(wparam.0) };
                LRESULT(0)
            }
            crate::constants::FOREGROUND_INTERACTION_CHANGED_MESSAGE => {
                self.reconcile_desktop_hover_state();
                LRESULT(0)
            }
            SHELL_FILE_OPERATION_COMPLETED_MESSAGE => {
                self.on_shell_file_operation_completed(lparam.0);
                LRESULT(0)
            }
            ACTIVATE_EXISTING_INSTANCE_MESSAGE => {
                self.show_settings_window();
                LRESULT(0)
            }
            0x007E => {
                // WM_DISPLAYCHANGE
                self.schedule_display_topology_refresh();
                LRESULT(0)
            }
            0x0219 => {
                // WM_DEVICECHANGE
                let event = wparam.0 as u32;
                if matches!(event, 0x0007 | 0x0018 | 0x8000 | 0x8004) {
                    self.schedule_display_topology_refresh();
                }
                LRESULT(1)
            }
            0x0312 => {
                // WM_HOTKEY
                if let Some(window) = self.settings_window.as_mut() {
                    if window.is_hotkey_capture_active() {
                        window.capture_registered_hotkey(
                            (lparam.0 as u32) & 0xFFFF,
                            ((lparam.0 as u32) >> 16) & 0xFFFF,
                        );
                        return LRESULT(0);
                    }
                }
                let hotkey_id = wparam.0 as i32;
                if hotkey_id == QUICK_NAVIGATION_HOTKEY_ID {
                    self.toggle_quick_navigation();
                } else if hotkey_id == FLOATING_DOCK_HOTKEY_ID {
                    unsafe { self.toggle_floating_dock() };
                } else if hotkey_id == DESKTOP_PASSTHROUGH_HOTKEY_ID {
                    unsafe { self.begin_desktop_passthrough_hold() };
                }
                LRESULT(0)
            }
            WM_TIMER => {
                unsafe { self.on_timer(wparam.0, hwnd) };
                LRESULT(0)
            }
            WM_COMMAND => LRESULT(0),
            crate::constants::TRAY_CALLBACK_MESSAGE => {
                // SAFETY: tray payload follows NOTIFYICON_VERSION_4.
                unsafe { self.on_tray_callback(lparam) };
                LRESULT(0)
            }
            WM_CLOSE => {
                self.request_exit();
                LRESULT(0)
            }
            0x0002 => {
                // WM_DESTROY
                unsafe {
                    let _ = KillTimer(Some(hwnd), DISPLAY_TOPOLOGY_REFRESH_TIMER_ID);
                }
                if self.floating_dock_hotkey_hwnd == hwnd {
                    self.floating_dock_hotkey_hwnd = HWND::default();
                    self.floating_dock_hotkey_registered = false;
                }
                if self.desktop_passthrough_hotkey_hwnd == hwnd {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), DESKTOP_PASSTHROUGH_HOLD_TIMER_ID);
                    }
                    self.desktop_passthrough_hotkey_hwnd = HWND::default();
                    self.desktop_passthrough_hotkey_registered = false;
                    self.desktop_passthrough_hold_active = false;
                }
                self.control_hwnd = HWND::default();
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }
}
