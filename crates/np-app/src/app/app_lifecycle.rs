//! Port of the legacy `src/app/app_lifecycle.cpp`.
//!
//! Desktop-host lifecycle: Explorer icon layer, overlay/input window
//! attachment, Explorer restart recovery and process restart.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Gdi::{ClientToScreen, InvalidateRect, ScreenToClient};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Threading::{
    AttachThreadInput, CreateProcessW, GetCurrentProcessId, GetCurrentThreadId,
    PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::Input::Ime::{
    ImmGetContext, ImmReleaseContext, ImmSetCandidateWindow, ImmSetCompositionWindow,
    CANDIDATEFORM, CFS_CANDIDATEPOS, CFS_POINT, COMPOSITIONFORM,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetAncestor, GetForegroundWindow, GetParent, GetPropW,
    GetWindowLongPtrW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, MessageBoxW,
    RemovePropW, SetForegroundWindow, SetParent, SetPropW, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, GA_ROOT, GWL_STYLE, HWND_TOP, MB_ICONERROR, MB_OK, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, WM_SETICON,
    WS_CHILD, WS_POPUP, WS_VISIBLE,
};
use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, ICON_BIG, ICON_SMALL};
use windows_numerics::Matrix3x2;

use crate::app::desktop_app::DesktopApp;
use crate::app::dock_platform_helpers::is_dock_task_window;
use crate::constants::{
    COLLECTION_GROUP_TAB_DWELL_TIMER_ID, COLLECTION_POPUP_DWELL_TIMER_ID,
    DESKTOP_HOST_WATCH_TIMER_ID, DISPLAY_TOPOLOGY_REFRESH_TIMER_ID, HIDDEN_BY_NEATPANE_PROP,
    INPUT_WINDOW_CLASS_NAME, OLE_DRAG_UI_PUMP_TIMER_ID, RECYCLE_BIN_POLL_TIMER_ID,
    SHELL_CHANGE_TIMER_ID, TASKBAR_REVEAL_GUARD_TIMER_ID, WIDGET_REFRESH_TIMER_ID,
};
use crate::utils::{
    find_desktop_windows, load_app_icon, write_diagnostic_log_entry, DiagnosticLogLevel,
};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn pcwstr(text: &[u16]) -> PCWSTR {
    PCWSTR(text.as_ptr())
}

impl DesktopApp {
    /// Releases the resources owned by the desktop overlay window.
    pub(crate) unsafe fn reset_desktop_window_resources(&mut self) {
        self.island_shutdown();
        if !self.lua_inline_edit.is_invalid() {
            self.commit_lua_inline_text_edit(false);
        }
        if !self.lua_widget_panel_request.widget_id.is_empty() {
            self.finalize_close_lua_widget_panel();
        } else {
            self.lua_widget_panel_animation.reset_hidden();
        }
        self.desktop_backdrop_compositor.borrow_mut().reset();
        self.shell_change_deferred = false;
        if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
            unsafe {
                KillTimer(Some(self.hwnd), SHELL_CHANGE_TIMER_ID).ok();
                KillTimer(Some(self.hwnd), DISPLAY_TOPOLOGY_REFRESH_TIMER_ID).ok();
                KillTimer(Some(self.hwnd), RECYCLE_BIN_POLL_TIMER_ID).ok();
                KillTimer(Some(self.hwnd), WIDGET_REFRESH_TIMER_ID).ok();
                KillTimer(Some(self.hwnd), COLLECTION_POPUP_DWELL_TIMER_ID).ok();
                KillTimer(Some(self.hwnd), COLLECTION_GROUP_TAB_DWELL_TIMER_ID).ok();
                KillTimer(Some(self.hwnd), OLE_DRAG_UI_PUMP_TIMER_ID).ok();
                KillTimer(Some(self.hwnd), TASKBAR_REVEAL_GUARD_TIMER_ID).ok();
            }
            self.revoke_ole_drop_target();
            unsafe { self.stop_floating_dock_summon() };
        }
        self.stop_dock_foreground_monitor();
        self.scheduler.cancel_all();
        if let Some(transition) = self.dock_window_transition.as_mut() {
            transition.cancel();
        }
        self.cancel_all_dock_window_activation_observations();
        self.stop_icon_loader();
        self.stop_recycle_bin_watcher();

        if self.shell_change_registration_id != 0 {
            // SAFETY: the id was returned by `SHChangeNotifyRegister`.
            unsafe {
                let _ = windows::Win32::UI::Shell::SHChangeNotifyDeregister(
                    self.shell_change_registration_id,
                );
            }
            self.shell_change_registration_id = 0;
        }

        if !self.input_hwnd.0.is_null() && unsafe { IsWindow(Some(self.input_hwnd)).as_bool() } {
            unsafe {
                let _ = DestroyWindow(self.input_hwnd);
            }
        }
        self.input_hwnd = HWND::default();
        self.destroy_drag_hint_window();
        unsafe { self.destroy_floating_dock_window() };

        self.dcomp_surface = None;
        self.dcomp_visual = None;
        self.dcomp_target = None;
        self.composition_width = 0;
        self.composition_height = 0;
        self.hwnd = HWND::default();
    }

    /// Legacy `HideExplorerIcons`.
    pub(crate) unsafe fn hide_explorer_icons(&mut self) {
        let list_view = self.desktop_windows.list_view;
        if list_view.0.is_null() || !unsafe { IsWindow(Some(list_view)).as_bool() } {
            return;
        }

        let property = wide_z(HIDDEN_BY_NEATPANE_PROP);
        let hidden_by_neatpane = !unsafe { GetPropW(list_view, pcwstr(&property)) }
            .0
            .is_null();
        let should_hide = unsafe { IsWindowVisible(list_view).as_bool() } || hidden_by_neatpane;
        self.desktop_windows.list_view_was_visible = should_hide;
        if !should_hide {
            return;
        }

        // The legacy call passes `(HANDLE)1`; windows-rs represents that as a
        // non-null handle value.
        let marker = HANDLE(std::ptr::dangling_mut::<std::ffi::c_void>());
        let _ = unsafe { SetPropW(list_view, pcwstr(&property), Some(marker)) };
        unsafe {
            let _ = ShowWindow(list_view, SW_HIDE);
        }
    }

    /// Legacy `RestoreExplorerIcons`.
    pub(crate) unsafe fn restore_explorer_icons(&mut self) {
        let list_view = self.desktop_windows.list_view;
        if list_view.0.is_null() || !unsafe { IsWindow(Some(list_view)).as_bool() } {
            return;
        }

        let property = wide_z(HIDDEN_BY_NEATPANE_PROP);
        let hidden_by_neatpane = !unsafe { GetPropW(list_view, pcwstr(&property)) }
            .0
            .is_null();
        if self.desktop_windows.list_view_was_visible || hidden_by_neatpane {
            unsafe {
                let _ = ShowWindow(list_view, SW_SHOW);
            }
        }
        let _ = unsafe { RemovePropW(list_view, pcwstr(&property)) };
        self.desktop_windows.list_view_was_visible = false;
    }

    /// Legacy `AttachWindowToDesktopHost`.
    pub(crate) unsafe fn attach_window_to_desktop_host(&mut self, host: HWND) {
        if self.hwnd.0.is_null()
            || !unsafe { IsWindow(Some(self.hwnd)).as_bool() }
            || host.0.is_null()
            || !unsafe { IsWindow(Some(host)).as_bool() }
        {
            return;
        }

        if unsafe { GetParent(self.hwnd) }.ok() != Some(host) {
            let _ = unsafe { SetParent(self.hwnd, Some(host)) };
        }

        let mut style = unsafe { GetWindowLongPtrW(self.hwnd, GWL_STYLE) };
        style &= !(WS_POPUP.0 as isize);
        style |= (WS_CHILD | WS_VISIBLE).0 as isize;
        unsafe { SetWindowLongPtrW(self.hwnd, GWL_STYLE, style) };

        let mut origin = windows::Win32::Foundation::POINT {
            x: self.virtual_left,
            y: self.virtual_top,
        };
        unsafe {
            let _ = ScreenToClient(host, &mut origin);
        }
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOP),
                origin.x,
                origin.y,
                self.virtual_width,
                self.virtual_height,
                SWP_FRAMECHANGED | SWP_SHOWWINDOW | SWP_NOACTIVATE,
            );
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.desktop_backdrop_compositor
            .borrow_mut()
            .reattach(self.hwnd);
        if !self.input_hwnd.0.is_null() && unsafe { IsWindow(Some(self.input_hwnd)).as_bool() } {
            unsafe { self.attach_input_window_to_desktop_host(host) };
        } else {
            unsafe { self.create_desktop_input_window(host) };
        }
    }

    /// Legacy `CreateDesktopInputWindow`.
    pub(crate) unsafe fn create_desktop_input_window(&mut self, host: HWND) -> bool {
        if !self.input_hwnd.0.is_null() && unsafe { IsWindow(Some(self.input_hwnd)).as_bool() } {
            unsafe { self.attach_input_window_to_desktop_host(host) };
            return true;
        }

        let class = wide_z(INPUT_WINDOW_CLASS_NAME);
        let title = wide_z("NeatPaneInput");
        let created = unsafe {
            CreateWindowExW(
                windows::Win32::UI::WindowsAndMessaging::WS_EX_TOOLWINDOW,
                pcwstr(&class),
                pcwstr(&title),
                WS_CHILD | WS_VISIBLE,
                -32000,
                -32000,
                1,
                1,
                Some(host),
                None,
                Some(self.instance),
                Some(self as *mut Self as *const std::ffi::c_void),
            )
        };
        let Ok(input) = created else {
            return false;
        };
        self.input_hwnd = input;
        unsafe { self.attach_input_window_to_desktop_host(host) };
        write_diagnostic_log_entry(
            &format!(
                "Input window={:?} parent={:?} style=0x{:08X} exStyle=0x{:08X}",
                self.input_hwnd,
                unsafe { GetParent(self.input_hwnd) }.ok(),
                unsafe { GetWindowLongPtrW(self.input_hwnd, GWL_STYLE) } as u32,
                unsafe {
                    GetWindowLongPtrW(
                        self.input_hwnd,
                        windows::Win32::UI::WindowsAndMessaging::GWL_EXSTYLE,
                    )
                } as u32
            ),
            DiagnosticLogLevel::Info,
        );
        true
    }

    /// Legacy `AttachInputWindowToDesktopHost`.
    pub(crate) unsafe fn attach_input_window_to_desktop_host(&mut self, host: HWND) {
        if self.input_hwnd.0.is_null()
            || !unsafe { IsWindow(Some(self.input_hwnd)).as_bool() }
            || host.0.is_null()
            || !unsafe { IsWindow(Some(host)).as_bool() }
        {
            return;
        }

        if unsafe { GetParent(self.input_hwnd) }.ok() != Some(host) {
            let _ = unsafe { SetParent(self.input_hwnd, Some(host)) };
        }

        let mut style = unsafe { GetWindowLongPtrW(self.input_hwnd, GWL_STYLE) };
        style &= !(WS_POPUP.0 as isize);
        style |= (WS_CHILD | WS_VISIBLE).0 as isize;
        unsafe { SetWindowLongPtrW(self.input_hwnd, GWL_STYLE, style) };
        unsafe {
            let _ = SetWindowPos(
                self.input_hwnd,
                Some(HWND_TOP),
                -32000,
                -32000,
                1,
                1,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
            );
        }
    }

    /// Legacy `FocusDesktopInputWindow`.
    pub(crate) unsafe fn focus_desktop_input_window(&mut self) {
        if !self.input_hwnd.0.is_null() && unsafe { IsWindow(Some(self.input_hwnd)).as_bool() } {
            unsafe {
                let _ =
                    windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(self.input_hwnd));
            }
        } else if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(self.hwnd));
            }
        }
    }

    /// Legacy `UpdateHostInputImePosition`.
    pub(crate) unsafe fn update_host_input_ime_position(&mut self) {
        if self.input_hwnd.0.is_null() || !unsafe { IsWindow(Some(self.input_hwnd)) }.as_bool() {
            return;
        }
        let caret = self
            .widget_engine
            .as_mut()
            .and_then(|engine| engine.get_focused_host_input_caret_rect());
        let Some(caret) = caret else {
            unsafe {
                let _ = SetWindowPos(
                    self.input_hwnd,
                    None,
                    -32000,
                    -32000,
                    1,
                    1,
                    SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
                );
            }
            return;
        };
        let mut origin = windows::Win32::Foundation::POINT {
            x: caret.left,
            y: caret.top,
        };
        // SAFETY: the overlay window is owned by this thread.
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut origin);
        }
        let parent = unsafe { GetParent(self.input_hwnd) };
        if let Ok(parent) = parent {
            if !parent.0.is_null() && unsafe { IsWindow(Some(parent)) }.as_bool() {
                // SAFETY: plain coordinate conversion against the input parent.
                unsafe {
                    let _ = ScreenToClient(parent, &mut origin);
                }
            }
        }
        // SAFETY: positions the proxy window at the caret.
        unsafe {
            let _ = SetWindowPos(
                self.input_hwnd,
                Some(HWND_TOP),
                origin.x,
                origin.y,
                1,
                1,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        let caret_height = (caret.bottom - caret.top).max(1);
        // SAFETY: IME context of the proxy window.
        let context = unsafe { ImmGetContext(self.input_hwnd) };
        if context.is_invalid() {
            return;
        }
        let composition = COMPOSITIONFORM {
            dwStyle: CFS_POINT,
            ptCurrentPos: windows::Win32::Foundation::POINT { x: 0, y: 0 },
            rcArea: windows::Win32::Foundation::RECT::default(),
        };
        let candidate = CANDIDATEFORM {
            dwIndex: 0,
            dwStyle: CFS_CANDIDATEPOS,
            ptCurrentPos: windows::Win32::Foundation::POINT {
                x: 0,
                y: caret_height,
            },
            rcArea: windows::Win32::Foundation::RECT::default(),
        };
        // SAFETY: applies the IME windows for the caret position.
        unsafe {
            let _ = ImmSetCompositionWindow(context, &composition);
            let _ = ImmSetCandidateWindow(context, &candidate);
            let _ = ImmReleaseContext(self.input_hwnd, context);
        }
    }

    /// Legacy `EnsureFloatingDockInputWindow`.
    pub(crate) unsafe fn ensure_floating_dock_input_window(&mut self) -> bool {
        if !self.floating_dock_input_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.floating_dock_input_hwnd)) }.as_bool()
        {
            return true;
        }
        if self.instance.is_invalid() {
            return false;
        }
        let class = wide_z(INPUT_WINDOW_CLASS_NAME);
        let title = wide_z("NeatPaneFloatingDockInput");
        let created = unsafe {
            CreateWindowExW(
                windows::Win32::UI::WindowsAndMessaging::WS_EX_TOOLWINDOW,
                pcwstr(&class),
                pcwstr(&title),
                WS_POPUP,
                -32000,
                -32000,
                1,
                1,
                None,
                None,
                Some(self.instance),
                Some(self as *mut Self as *const std::ffi::c_void),
            )
        };
        let Ok(input) = created else {
            return false;
        };
        self.floating_dock_input_hwnd = input;
        true
    }

    /// Legacy `BeginFloatingDockKeyboardSession`.
    pub(crate) unsafe fn begin_floating_dock_keyboard_session(&mut self) {
        if self.floating_dock_keyboard_session_active {
            unsafe { self.refocus_floating_dock_keyboard_session() };
            return;
        }

        // SAFETY: plain foreground queries.
        let mut foreground = unsafe { GetForegroundWindow() };
        if !foreground.0.is_null() {
            let root = unsafe { GetAncestor(foreground, GA_ROOT) };
            if !root.0.is_null() {
                foreground = root;
            }
        }
        let mut foreground_process = 0u32;
        if !foreground.0.is_null() {
            // SAFETY: thread/process id query.
            unsafe { GetWindowThreadProcessId(foreground, Some(&mut foreground_process)) };
        }
        if !foreground.0.is_null()
            && foreground_process != unsafe { GetCurrentProcessId() }
            && is_dock_task_window(foreground)
        {
            self.floating_dock_logical_foreground_window = foreground;
        } else {
            let mut previous = HWND(
                crate::app::app_taskbar_integration::DOCK_PREVIOUS_FOREGROUND_WINDOW
                    .load(std::sync::atomic::Ordering::Relaxed)
                    as *mut core::ffi::c_void,
            );
            if !previous.0.is_null() {
                let root = unsafe { GetAncestor(previous, GA_ROOT) };
                if !root.0.is_null() {
                    previous = root;
                }
            }
            let mut previous_process = 0u32;
            if !previous.0.is_null() {
                // SAFETY: thread/process id query.
                unsafe { GetWindowThreadProcessId(previous, Some(&mut previous_process)) };
            }
            self.floating_dock_logical_foreground_window = if self.shell_file_operation_in_flight
                > 0
                && !previous.0.is_null()
                && previous_process != unsafe { GetCurrentProcessId() }
                && is_dock_task_window(previous)
            {
                previous
            } else {
                HWND::default()
            };
        }

        if !unsafe { self.ensure_floating_dock_input_window() } {
            write_diagnostic_log_entry(
                "Floating Dock input proxy creation FAILED",
                DiagnosticLogLevel::Error,
            );
            return;
        }
        self.floating_dock_keyboard_session_active = true;
        // SAFETY: shows the input proxy without activating it.
        unsafe {
            let _ = ShowWindow(self.floating_dock_input_hwnd, SW_SHOWNOACTIVATE);
        }
        unsafe { self.refocus_floating_dock_keyboard_session() };
    }

    /// Legacy `RefocusFloatingDockKeyboardSession`.
    pub(crate) unsafe fn refocus_floating_dock_keyboard_session(&mut self) {
        if !crate::floating_dock_rules::should_refocus_floating_dock_keyboard_session(
            self.floating_dock_visible,
            self.floating_dock_keyboard_session_active,
            self.shell_file_operation_in_flight as i32,
            self.shell_popup_menu_layer_depth,
        ) || !unsafe { self.ensure_floating_dock_input_window() }
        {
            return;
        }

        // Capture a genuine external switch before the input proxy becomes the
        // real foreground window again. Internal/menu foreground changes resolve
        // back to the existing logical snapshot.
        let _ = self.resolve_dock_semantic_foreground_window();

        if !unsafe { IsWindowVisible(self.floating_dock_input_hwnd) }.as_bool() {
            // SAFETY: shows the input proxy without activating it.
            unsafe {
                let _ = ShowWindow(self.floating_dock_input_hwnd, SW_SHOWNOACTIVATE);
            }
        }

        // SAFETY: plain foreground activation with a thread-input fallback.
        let mut activated = unsafe { SetForegroundWindow(self.floating_dock_input_hwnd) }.as_bool();
        if !activated {
            let foreground = unsafe { GetForegroundWindow() };
            let foreground_thread = if !foreground.0.is_null() {
                unsafe { GetWindowThreadProcessId(foreground, None) }
            } else {
                0
            };
            let current_thread = unsafe { GetCurrentThreadId() };
            if foreground_thread != 0
                && foreground_thread != current_thread
                && unsafe { AttachThreadInput(foreground_thread, current_thread, true) }.as_bool()
            {
                activated = unsafe { SetForegroundWindow(self.floating_dock_input_hwnd) }.as_bool();
                let _ = unsafe { AttachThreadInput(foreground_thread, current_thread, false) };
            }
        }
        // SAFETY: moves keyboard focus to the input proxy.
        let _ = unsafe {
            windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(
                self.floating_dock_input_hwnd,
            ))
        };
        let focus = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() };
        if !activated || focus != self.floating_dock_input_hwnd {
            write_diagnostic_log_entry(
                &format!(
                    "Floating Dock input proxy focus FAILED hwnd={:?} activated={} focus={:?}",
                    self.floating_dock_input_hwnd, activated, focus
                ),
                DiagnosticLogLevel::Error,
            );
        }
    }

    /// Legacy `EndFloatingDockKeyboardSession`.
    pub(crate) unsafe fn end_floating_dock_keyboard_session(
        &mut self,
        focus_policy: crate::app::desktop_app::FloatingDockCloseFocusPolicy,
    ) {
        use crate::app::desktop_app::FloatingDockCloseFocusPolicy;
        if !self.floating_dock_keyboard_session_active {
            self.floating_dock_logical_foreground_window = HWND::default();
            return;
        }

        let mut restore_window = if focus_policy == FloatingDockCloseFocusPolicy::RestorePrevious {
            self.resolve_dock_semantic_foreground_window()
        } else {
            HWND::default()
        };
        let mut restore_process = 0u32;
        if !restore_window.0.is_null() {
            // SAFETY: thread/process id query.
            unsafe { GetWindowThreadProcessId(restore_window, Some(&mut restore_process)) };
        }
        if restore_window.0.is_null()
            || restore_process == unsafe { GetCurrentProcessId() }
            || !is_dock_task_window(restore_window)
        {
            restore_window = HWND::default();
        }
        self.floating_dock_keyboard_session_active = false;
        if !self.floating_dock_input_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.floating_dock_input_hwnd)) }.as_bool()
        {
            // SAFETY: hides the input proxy.
            unsafe {
                let _ = ShowWindow(self.floating_dock_input_hwnd, SW_HIDE);
            }
        }
        self.floating_dock_logical_foreground_window = HWND::default();

        if focus_policy == FloatingDockCloseFocusPolicy::RestorePrevious
            && !restore_window.0.is_null()
            && unsafe { IsWindow(Some(restore_window)) }.as_bool()
            && !unsafe { IsIconic(restore_window) }.as_bool()
        {
            // SAFETY: restores the previous task window.
            unsafe {
                let _ = SetForegroundWindow(restore_window);
            }
        }
    }

    /// Legacy `RestoreInteractionInputFocus`.
    pub(crate) unsafe fn restore_interaction_input_focus(&mut self) {
        if self.floating_dock_keyboard_session_active && self.floating_dock_visible {
            unsafe { self.refocus_floating_dock_keyboard_session() };
            return;
        }
        unsafe { self.focus_desktop_input_window() };
    }

    /// Legacy `ResolveDockSemanticForegroundWindow`.
    #[must_use]
    pub(crate) fn resolve_dock_semantic_foreground_window(&mut self) -> HWND {
        // SAFETY: plain foreground query.
        let mut actual = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        if actual.0.is_null() || !unsafe { IsWindow(Some(actual)) }.as_bool() {
            actual = HWND(
                crate::app::app_taskbar_integration::DOCK_FOREGROUND_WINDOW
                    .load(std::sync::atomic::Ordering::Relaxed)
                    as *mut core::ffi::c_void,
            );
        }
        if !actual.0.is_null() {
            // SAFETY: plain ancestor query.
            let root = unsafe {
                windows::Win32::UI::WindowsAndMessaging::GetAncestor(
                    actual,
                    windows::Win32::UI::WindowsAndMessaging::GA_ROOT,
                )
            };
            if !root.0.is_null() {
                actual = root;
            }
        }
        if !self.floating_dock_keyboard_session_active {
            return actual;
        }

        let mut process_id = 0u32;
        if !actual.0.is_null() {
            // SAFETY: thread/process id query.
            unsafe { GetWindowThreadProcessId(actual, Some(&mut process_id)) };
        }
        // SAFETY: plain process id.
        let owned_by_current_process =
            process_id != 0 && process_id == unsafe { GetCurrentProcessId() };
        let task_window = !actual.0.is_null() && is_dock_task_window(actual);
        if crate::floating_dock_rules::should_use_floating_dock_logical_foreground(
            true,
            owned_by_current_process,
            self.shell_file_operation_in_flight > 0,
            task_window,
        ) {
            return if !self.floating_dock_logical_foreground_window.0.is_null()
                && unsafe { IsWindow(Some(self.floating_dock_logical_foreground_window)) }.as_bool()
            {
                self.floating_dock_logical_foreground_window
            } else {
                HWND::default()
            };
        }

        if !actual.0.is_null() && !owned_by_current_process && task_window {
            self.floating_dock_logical_foreground_window = actual;
        }
        actual
    }

    /// Legacy `ShellDialogOwnerHwnd`.
    #[must_use]
    pub(crate) fn shell_dialog_owner_hwnd(&self) -> HWND {
        if !self.control_hwnd.0.is_null() && unsafe { IsWindow(Some(self.control_hwnd)).as_bool() }
        {
            return self.control_hwnd;
        }
        self.hwnd
    }

    /// Legacy `CreateDesktopOverlayWindow`.
    pub(crate) unsafe fn create_desktop_overlay_window(&mut self) -> bool {
        let parent = if !self.desktop_windows.host.0.is_null()
            && unsafe { IsWindow(Some(self.desktop_windows.host)).as_bool() }
        {
            self.desktop_windows.host
        } else {
            unsafe { windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow() }
        };

        let class = wide_z("NeatPaneWindow");
        let title = wide_z("NeatPane");
        let created = unsafe {
            CreateWindowExW(
                windows::Win32::UI::WindowsAndMessaging::WS_EX_TOOLWINDOW
                    | windows::Win32::UI::WindowsAndMessaging::WS_EX_NOREDIRECTIONBITMAP
                    | windows::Win32::UI::WindowsAndMessaging::WS_EX_LAYERED,
                pcwstr(&class),
                pcwstr(&title),
                WS_POPUP,
                self.virtual_left,
                self.virtual_top,
                self.virtual_width,
                self.virtual_height,
                None,
                None,
                Some(self.instance),
                Some(self as *mut Self as *const std::ffi::c_void),
            )
        };
        let Ok(window) = created else {
            return false;
        };
        self.hwnd = window;
        unsafe { self.attach_window_to_desktop_host(parent) };
        if !unsafe { self.create_desktop_input_window(parent) } {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            unsafe { self.reset_desktop_window_resources() };
            return false;
        }

        let Some(device) = self.dcomp_device.as_ref() else {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            unsafe { self.reset_desktop_window_resources() };
            return false;
        };
        // SAFETY: the device outlives the target and visual.
        let target = unsafe { device.CreateTargetForHwnd(self.hwnd, false) };
        let visual = unsafe { device.CreateVisual() };
        let (Ok(target), Ok(visual)) = (target, visual) else {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            unsafe { self.reset_desktop_window_resources() };
            return false;
        };
        if let Err(error) = unsafe { target.SetRoot(&visual) } {
            write_diagnostic_log_entry(
                &format!("CreateTargetForHwnd FAILED {error}"),
                DiagnosticLogLevel::Error,
            );
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            unsafe { self.reset_desktop_window_resources() };
            return false;
        }
        self.dcomp_target = Some(target);
        self.dcomp_visual = Some(visual);
        if let Err(error) = unsafe { self.create_or_resize_composition_surface() } {
            write_diagnostic_log_entry(
                &format!("CreateCompositionSurface FAILED {error}"),
                DiagnosticLogLevel::Error,
            );
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            unsafe { self.reset_desktop_window_resources() };
            return false;
        }

        let initialized = self
            .desktop_backdrop_compositor
            .borrow_mut()
            .initialize(self.hwnd);
        if initialized {
            self.native_glass_panel_ready_logged = false;
            write_diagnostic_log_entry(
                "Native desktop CompositionBackdropBrush initialized",
                DiagnosticLogLevel::Info,
            );
        } else {
            let message = format!(
                "Native desktop CompositionBackdropBrush unavailable: {}",
                self.desktop_backdrop_compositor.borrow().last_error()
            );
            write_diagnostic_log_entry(&message, DiagnosticLogLevel::Info);
        }

        if let Some(icon) = load_app_icon() {
            unsafe {
                SendMessageW(
                    self.hwnd,
                    WM_SETICON,
                    Some(windows::Win32::Foundation::WPARAM(ICON_BIG as usize)),
                    Some(windows::Win32::Foundation::LPARAM(icon.0 as isize)),
                );
                SendMessageW(
                    self.hwnd,
                    WM_SETICON,
                    Some(windows::Win32::Foundation::WPARAM(ICON_SMALL as usize)),
                    Some(windows::Win32::Foundation::LPARAM(icon.0 as isize)),
                );
            }
        }

        self.register_ole_drop_target();
        if !self.hwnd.0.is_null() {
            unsafe {
                SetTimer(
                    Some(self.hwnd),
                    RECYCLE_BIN_POLL_TIMER_ID,
                    crate::constants::RECYCLE_BIN_POLL_INTERVAL_MS,
                    None,
                );
                SetTimer(
                    Some(self.hwnd),
                    WIDGET_REFRESH_TIMER_ID,
                    crate::constants::WIDGET_REFRESH_INTERVAL_MS,
                    None,
                );
                SetTimer(
                    Some(self.hwnd),
                    TASKBAR_REVEAL_GUARD_TIMER_ID,
                    crate::constants::TASKBAR_REVEAL_GUARD_INTERVAL_MS,
                    None,
                );
            }
        }

        unsafe { self.start_dock_foreground_monitor() };
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(self.hwnd), None, true);
            let _ = windows::Win32::Graphics::Gdi::UpdateWindow(self.hwnd);
        }
        true
    }

    /// Legacy `RecoverDesktopHostAfterExplorerRestart`.
    pub(crate) unsafe fn recover_desktop_host_after_explorer_restart(&mut self) {
        if self.exit_requested || self.composition_paint_in_progress {
            return;
        }

        if self.startup_initialization_complete {
            self.add_tray_icon(true);
        }
        if !self.control_hwnd.0.is_null() && unsafe { IsWindow(Some(self.control_hwnd)).as_bool() }
        {
            unsafe {
                SetTimer(
                    Some(self.control_hwnd),
                    DESKTOP_HOST_WATCH_TIMER_ID,
                    crate::constants::DESKTOP_HOST_WATCH_INTERVAL_MS,
                    None,
                );
            }
        }

        if !self.custom_desktop_visible {
            return;
        }

        let current = find_desktop_windows();
        if current.host.0.is_null() || !unsafe { IsWindow(Some(current.host)).as_bool() } {
            return;
        }
        self.desktop_windows = current;

        if self.explorer_desktop_recreate_pending
            && !self.hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.hwnd)).as_bool() }
        {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }

        if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
            unsafe { self.attach_window_to_desktop_host(self.desktop_windows.host) };
        } else {
            unsafe { self.reset_desktop_window_resources() };
            if !unsafe { self.create_desktop_overlay_window() } {
                return;
            }
        }
        self.explorer_desktop_recreate_pending = false;
        unsafe {
            GetWindowThreadProcessId(
                self.desktop_windows.host,
                Some(&mut self.desktop_host_explorer_process_id),
            );
        }
        unsafe { self.hide_explorer_icons() };
        self.register_ole_drop_target();

        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, true);
            }
        }
    }

    /// Legacy `WatchDesktopHost`.
    pub(crate) unsafe fn watch_desktop_host(&mut self) {
        if self.exit_requested {
            return;
        }
        if !self.custom_desktop_visible {
            return;
        }

        if self.explorer_desktop_recreate_pending
            || self.hwnd.0.is_null()
            || !unsafe { IsWindow(Some(self.hwnd)).as_bool() }
        {
            unsafe { self.recover_desktop_host_after_explorer_restart() };
            return;
        }

        let current = find_desktop_windows();
        let current_host = current.host;
        let parent = unsafe { GetParent(self.hwnd) }.ok();
        let parent_missing = parent.is_none();
        let known_host_missing = self.desktop_windows.host.0.is_null()
            || !unsafe { IsWindow(Some(self.desktop_windows.host)).as_bool() };
        let known_list_view_missing = !self.desktop_windows.list_view.0.is_null()
            && !unsafe { IsWindow(Some(self.desktop_windows.list_view)).as_bool() };
        let host_changed = !current_host.0.is_null()
            && unsafe { IsWindow(Some(current_host)).as_bool() }
            && current_host != self.desktop_windows.host;
        let parent_detached = !current_host.0.is_null()
            && unsafe { IsWindow(Some(current_host)).as_bool() }
            && parent != Some(current_host);
        let input_missing =
            self.input_hwnd.0.is_null() || !unsafe { IsWindow(Some(self.input_hwnd)).as_bool() };
        let input_detached = !current_host.0.is_null()
            && unsafe { IsWindow(Some(current_host)).as_bool() }
            && !self.input_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.input_hwnd)).as_bool() }
            && unsafe { GetParent(self.input_hwnd) }.ok() != Some(current_host);

        if parent_missing
            || known_host_missing
            || known_list_view_missing
            || host_changed
            || parent_detached
            || input_missing
            || input_detached
        {
            unsafe { self.recover_desktop_host_after_explorer_restart() };
            return;
        }

        if !current.list_view.0.is_null()
            && unsafe { IsWindow(Some(current.list_view)).as_bool() }
            && unsafe { IsWindowVisible(current.list_view).as_bool() }
        {
            self.desktop_windows = current;
            unsafe { self.hide_explorer_icons() };
        }
    }

    /// Legacy `RequestRestart`.
    pub(crate) unsafe fn request_restart(&mut self) {
        let mut exe_path = vec![0u16; windows::Win32::Foundation::MAX_PATH as usize * 4];
        let path_len = unsafe { GetModuleFileNameW(None, &mut exe_path) } as usize;
        if path_len == 0 || path_len >= exe_path.len() {
            let title = crate::l10n::tr("app.run.restart_failed");
            let text = crate::l10n::tr("app.run.no_path");
            unsafe {
                MessageBoxW(
                    Some(self.shell_dialog_owner_hwnd()),
                    pcwstr(&wide_z(&text)),
                    pcwstr(&wide_z(&title)),
                    MB_OK | MB_ICONERROR,
                );
            }
            return;
        }

        let executable = String::from_utf16_lossy(&exe_path[..path_len]);
        let mut command_line = format!("\"{executable}\" --wait-for-pid={}", unsafe {
            GetCurrentProcessId()
        });
        command_line.push('\0');
        let mut command_line: Vec<u16> = command_line.encode_utf16().collect();
        let working_directory = std::path::Path::new(&executable)
            .parent()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let working = wide_z(&working_directory);
        let application = wide_z(&executable);
        let startup = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            ..STARTUPINFOW::default()
        };
        let mut process = PROCESS_INFORMATION::default();
        let created = unsafe {
            CreateProcessW(
                pcwstr(&application),
                Some(windows::core::PWSTR(command_line.as_mut_ptr())),
                None,
                None,
                false,
                Default::default(),
                None,
                pcwstr(&working),
                &startup,
                &mut process,
            )
        };
        if created.is_err() {
            let error = windows::core::Error::from_thread();
            let title = crate::l10n::tr("app.run.restart_failed");
            let text =
                crate::l10n::tr_format("app.run.restart_error", &[&error.code().0.to_string()]);
            unsafe {
                MessageBoxW(
                    Some(self.shell_dialog_owner_hwnd()),
                    pcwstr(&wide_z(&text)),
                    pcwstr(&wide_z(&title)),
                    MB_OK | MB_ICONERROR,
                );
            }
            return;
        }

        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(process.hThread);
            let _ = windows::Win32::Foundation::CloseHandle(process.hProcess);
        }
        self.request_exit();
    }
}

/// Keeps the numeric matrix type referenced by the graphics translation unit
/// in one place while the render port is staged.
#[allow(dead_code)]
fn _identity() -> Matrix3x2 {
    Matrix3x2::identity()
}
