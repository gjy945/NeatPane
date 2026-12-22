//! Native host window for the WebView2 settings page.
//!
//! Port of the window lifecycle in legacy `src/settings_window.cpp`
//! (`Init`, `Show`, `RequestClose`, `Shutdown` and the `WndProc` cases) around
//! the new Web UI from `assets/web-settings`.

use std::ffi::c_void;
use std::sync::atomic::Ordering;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetDC, GetDeviceCaps, InvalidateRect, ReleaseDC, UpdateWindow, COLOR_WINDOW, HBRUSH, LOGPIXELSX,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowRect, KillTimer, RegisterClassExW, SendMessageW, SetTimer,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, CREATESTRUCTW, CW_USEDEFAULT,
    GWLP_USERDATA, ICON_BIG, ICON_SMALL, IDC_ARROW, MINMAXINFO, SIZE_MINIMIZED, SM_CXSCREEN,
    SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, WM_CLOSE, WM_DESTROY,
    WM_DPICHANGED, WM_GETMINMAXINFO, WM_NCCREATE, WM_SETICON, WM_SIZE, WM_TIMER, WNDCLASSEXW,
    WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW,
};

use crate::category_settings::{get_category_settings_path, load_category_settings};
use crate::deployment_context::is_packaged;
use crate::dock_settings::{
    get_dock_settings_path, is_system_taskbar_alignment_centered,
    is_system_taskbar_auto_hide_enabled, load_dock_settings,
};
use crate::general_settings::{get_general_settings_path, load_general_settings};
use crate::l10n;
use crate::personalization::{
    get_personalization_path, load_personalization, save_personalization,
};
use crate::settings::wallpaper_settings_commands::{
    SettingsEventPacket, SETTINGS_EVENT_POST_MESSAGE, SETTINGS_FILE_PICKER_TIMER_ID,
    SETTINGS_FOLDER_PICKER_TIMER_ID, SETTINGS_STEAM_PICKER_TIMER_ID,
};
use crate::settings::web_settings_bridge::WebSettingsBridge;
use crate::settings_window::SettingsWindow;
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

/// Legacy `L"NeatPaneSettingsWindow"`.
pub(crate) const SETTINGS_WINDOW_CLASS_NAME: &str = "NeatPaneSettingsWindow";
/// Legacy `kSettingsRefreshTimerId`.
pub(crate) const SETTINGS_REFRESH_TIMER_ID: usize = 1;
/// Legacy `kSettingsRefreshIntervalMs`.
const SETTINGS_REFRESH_INTERVAL_MS: u32 = 1000;

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn pcwstr(text: &[u16]) -> PCWSTR {
    PCWSTR(text.as_ptr())
}

fn loword(value: usize) -> u32 {
    (value & 0xFFFF) as u32
}

fn hiword(value: usize) -> u32 {
    ((value >> 16) & 0xFFFF) as u32
}

impl SettingsWindow {
    /// Legacy `SettingsWindow::Init` (window creation and initial loads).
    ///
    /// # Safety
    /// The instance must own the registered settings window class.
    pub(crate) unsafe fn init_host(&mut self, instance: HINSTANCE) -> bool {
        self.instance_ = instance;

        let class = wide_z(SETTINGS_WINDOW_CLASS_NAME);
        let icon = crate::utils::load_app_icon();
        unsafe {
            let mut window_class: WNDCLASSEXW = std::mem::zeroed();
            window_class.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
            window_class.lpfnWndProc = Some(settings_window_proc);
            window_class.hInstance = instance;
            window_class.hCursor =
                windows::Win32::UI::WindowsAndMessaging::LoadCursorW(None, IDC_ARROW)
                    .unwrap_or_default();
            window_class.hIcon = icon.unwrap_or_default();
            window_class.hIconSm = icon.unwrap_or_default();
            window_class.hbrBackground = HBRUSH((COLOR_WINDOW.0 + 1) as isize as *mut c_void);
            window_class.lpszClassName = pcwstr(&class);
            let _ = RegisterClassExW(&window_class);
        }

        let dpi = unsafe {
            let mut dpi = GetDpiForSystem();
            let screen = GetDC(None);
            if !screen.is_invalid() {
                dpi = GetDeviceCaps(Some(screen), LOGPIXELSX) as u32;
                let _ = ReleaseDC(None, screen);
            }
            dpi
        };
        let dpi_scale = f64::from(dpi) / 96.0;
        self.dpi_scale_ = dpi_scale as f32;
        let window_width = (800.0 * dpi_scale).round() as i32;
        let window_height = (560.0 * dpi_scale).round() as i32;

        let title = wide_z(&l10n::tr("app.settings.title"));
        let created = unsafe {
            CreateWindowExW(
                WS_EX_APPWINDOW,
                pcwstr(&class),
                pcwstr(&title),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                window_width,
                window_height,
                None,
                None,
                Some(instance),
                Some(self as *mut Self as *const c_void),
            )
        };
        let Ok(hwnd) = created else {
            return false;
        };
        self.hwnd_ = hwnd;

        if let Some(icon) = icon {
            unsafe {
                let _ = SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_BIG as usize)),
                    Some(LPARAM(icon.0 as isize)),
                );
                let _ = SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_SMALL as usize)),
                    Some(LPARAM(icon.0 as isize)),
                );
            }
        }

        let mut categorized_tab_font_size_loaded = false;
        load_personalization(
            &get_personalization_path(),
            &mut self.personalization_,
            Some(&mut categorized_tab_font_size_loaded),
        );
        load_dock_settings(&get_dock_settings_path(), &mut self.dock_settings_);
        load_general_settings(&get_general_settings_path(), &mut self.general_settings_);
        if self.general_settings_.language != "system"
            && !l10n::has_language(&self.general_settings_.language)
        {
            self.general_settings_.language = "system".to_owned();
        }
        self.category_settings_ = crate::category_settings::CategorySettings::defaults();
        load_category_settings(&get_category_settings_path(), &mut self.category_settings_);
        if !categorized_tab_font_size_loaded {
            // The value lived in the category settings before 1.0.1.0; migrate
            // it once so resetting category rules no longer resets the shared
            // appearance of the three categorized widgets.
            self.personalization_.categorized_tab_font_size =
                self.category_settings_.tab_font_size.clamp(10.0, 22.0);
            save_personalization(&get_personalization_path(), &self.personalization_);
        }

        let mut rect = RECT::default();
        unsafe {
            if GetWindowRect(hwnd, &mut rect).is_ok() {
                let screen_width = GetSystemMetrics(SM_CXSCREEN);
                let screen_height = GetSystemMetrics(SM_CYSCREEN);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    (screen_width - (rect.right - rect.left)) / 2,
                    (screen_height - (rect.bottom - rect.top)) / 2,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER,
                );
            }
        }
        true
    }

    /// Legacy `SettingsWindow::Show`.
    pub(crate) fn show(&mut self) {
        self.show_with(false, None);
    }

    /// Opens the settings window directly on the General page, scrolled to the
    /// detailed Dock section (`ShowDockSettings`).
    pub(crate) fn show_dock_settings(&mut self) {
        self.show_with(true, None);
    }

    /// Opens the settings window on the appearance page scoped to one widget.
    pub(crate) fn show_widget_style(&mut self, widget_id: &str) {
        self.show_with(false, Some(widget_id));
    }

    fn show_with(&mut self, focus_dock: bool, style_scope: Option<&str>) {
        if is_packaged() {
            self.packaged_auto_start_state_known_.set(false);
        }
        // Closing hides the window without destroying it; reopening clears
        // the closing flag so background scans may write again.
        self.settings_closing_.store(false, Ordering::SeqCst);
        if self.hwnd_.0.is_null() {
            return;
        }

        if self.web_ui_.is_none() {
            // Headless 模式：命令注册表保留，界面由 Slint 设置窗口直接分发，
            // 不再创建 WebView2 及其浏览器进程。
            self.web_ui_ = Some(WebSettingsBridge::new());
            let created = self
                .web_ui_
                .as_mut()
                .is_some_and(WebSettingsBridge::create_headless);
            if created {
                self.register_web_settings_commands();
                self.register_slint_commands();
                write_diagnostic_log_entry("[settings] Slint UI ready", DiagnosticLogLevel::Info);
            } else {
                self.web_ui_ = None;
                write_diagnostic_log_entry(
                    "[settings] Slint UI unavailable",
                    DiagnosticLogLevel::Error,
                );
            }
        }

        self.dock_settings_.system_taskbar_auto_hide = is_system_taskbar_auto_hide_enabled();
        self.dock_settings_.system_taskbar_alignment =
            i32::from(is_system_taskbar_alignment_centered());
        // 宿主窗口始终隐藏；可见窗口由 Slint UI 线程按需创建。
        unsafe {
            SetTimer(
                Some(self.hwnd_),
                SETTINGS_REFRESH_TIMER_ID,
                SETTINGS_REFRESH_INTERVAL_MS,
                None,
            );
        }
        let opened = if let Some(widget_id) = style_scope {
            crate::settings_slint::open_widget_style(self.hwnd_, widget_id)
        } else if focus_dock {
            crate::settings_slint::open_dock_settings(self.hwnd_)
        } else {
            crate::settings_slint::open(self.hwnd_)
        };
        if !opened {
            write_diagnostic_log_entry(
                "[settings] failed to open Slint window",
                DiagnosticLogLevel::Error,
            );
        }
        self.render_requested_ = true;
    }

    /// Legacy `SettingsWindow::RequestClose` plus the close-time persistence.
    pub(crate) fn request_close(&mut self) {
        self.settings_closing_.store(true, Ordering::SeqCst);
        if let Some(handle) = self.wallpaper_scan_thread_.take() {
            let _ = handle.join();
        }
        if self.personalization_dirty_ {
            self.personalization_save_requested_ = true;
        }
        if self.dock_settings_dirty_ {
            self.dock_settings_save_requested_ = true;
        }
        if self.category_settings_dirty_ {
            self.category_settings_save_requested_ = true;
        }
        self.flush_dirty_settings();
        if !self.hwnd_.0.is_null() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd_), SETTINGS_REFRESH_TIMER_ID);
            }
            unsafe {
                let _ = ShowWindow(self.hwnd_, SW_HIDE);
            }
        }
        self.render_requested_ = false;
    }

    /// Legacy `SettingsWindow::Shutdown`.
    pub(crate) fn shutdown(&mut self) {
        // Notify and wait for background scan threads before tearing down
        // members they may still touch.
        self.settings_closing_.store(true, Ordering::SeqCst);
        if let Some(handle) = self.wallpaper_scan_thread_.take() {
            let _ = handle.join();
        }
        self.wallpaper_rotator_.stop();
        if self.personalization_dirty_ {
            crate::personalization::save_personalization(
                &get_personalization_path(),
                &self.personalization_,
            );
            self.personalization_dirty_ = false;
            self.personalization_save_requested_ = false;
        }
        if self.dock_settings_dirty_ {
            crate::dock_settings::save_dock_settings(
                &get_dock_settings_path(),
                &self.dock_settings_,
            );
            self.dock_settings_dirty_ = false;
            self.dock_settings_preview_dirty_ = false;
            self.dock_settings_save_requested_ = false;
        }
        if self.category_settings_dirty_ {
            crate::category_settings::save_category_settings(
                &get_category_settings_path(),
                &self.category_settings_,
            );
            self.category_settings_dirty_ = false;
            self.category_settings_save_requested_ = false;
        }
        crate::settings_slint::close();
        self.web_ui_ = None;
        if !self.hwnd_.0.is_null() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd_), SETTINGS_REFRESH_TIMER_ID);
                let _ = DestroyWindow(self.hwnd_);
            }
            self.hwnd_ = HWND::default();
        }
        self.render_requested_ = false;
    }

    /// Legacy persistence block at the end of `SettingsWindow::Render`.
    pub(crate) fn flush_dirty_settings(&mut self) {
        if self.personalization_preview_dirty_ {
            self.personalization_preview_dirty_ = false;
            if let Some(callback) = self.invalidate_callback_.as_mut() {
                callback();
            }
        }

        if self.personalization_save_requested_ && self.personalization_dirty_ {
            crate::personalization::save_personalization(
                &get_personalization_path(),
                &self.personalization_,
            );
            self.personalization_dirty_ = false;
            self.personalization_save_requested_ = false;
            if let Some(callback) = self.personalization_changed_callback_.as_mut() {
                callback();
            }
        }

        if self.dock_settings_preview_dirty_ {
            self.dock_settings_preview_dirty_ = false;
            if let Some(callback) = self.dock_settings_preview_changed_callback_.as_mut() {
                let settings = self.dock_settings_.clone();
                callback(&settings);
            }
        }

        if self.dock_settings_save_requested_ && self.dock_settings_dirty_ {
            crate::dock_settings::save_dock_settings(
                &get_dock_settings_path(),
                &self.dock_settings_,
            );
            self.dock_settings_dirty_ = false;
            self.dock_settings_save_requested_ = false;
            if let Some(callback) = self.dock_settings_changed_callback_.as_mut() {
                callback();
            }
        }

        if self.general_settings_dirty_ {
            crate::general_settings::save_general_settings(
                &get_general_settings_path(),
                &self.general_settings_,
            );
            self.general_settings_dirty_ = false;
            if let Some(callback) = self.general_settings_changed_callback_.as_mut() {
                callback();
            }
        }

        if self.topbar_settings_dirty_ {
            self.topbar_settings_dirty_ = false;
            if let Some(callback) = self.topbar_settings_changed_callback_.as_mut() {
                callback();
            }
        }

        if self.category_settings_save_requested_ && self.category_settings_dirty_ {
            crate::category_settings::save_category_settings(
                &get_category_settings_path(),
                &self.category_settings_,
            );
            self.category_settings_dirty_ = false;
            self.category_settings_save_requested_ = false;
            if let Some(callback) = self.category_settings_changed_callback_.as_mut() {
                callback();
            }
        }
    }

    /// Legacy `SettingsWindow::PushWebStatus`.
    pub(crate) fn push_web_status(&self) {
        let Some(web_ui) = self.web_ui_.as_ref() else {
            return;
        };
        if !web_ui.is_ready() {
            return;
        }
        let memory_mb = {
            let mut counters = PROCESS_MEMORY_COUNTERS {
                cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                ..Default::default()
            };
            let ok =
                unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) }
                    .is_ok();
            if ok {
                counters.WorkingSetSize as f64 / (1024.0 * 1024.0)
            } else {
                0.0
            }
        };
        let playing =
            crate::wallpaper::video_wallpaper_player::DynamicWallpaperManager::is_playing()
                || crate::wallpaper::web_wallpaper_host::is_web_wallpaper_playing();
        let paused = crate::wallpaper::video_wallpaper_player::DynamicWallpaperManager::is_paused();
        web_ui.post_event(
            "status",
            &format!(
                "{{\"memoryMb\":{},\"playing\":{},\"paused\":{},\"applyOk\":true}}",
                memory_mb, playing, paused
            ),
        );
    }

    /// Legacy `SettingsWindow::ApplyLanguageChange` (window-owned part).
    pub(crate) fn apply_language_change(&mut self) {
        if !self.hwnd_.0.is_null() {
            let title = wide_z(&l10n::tr("app.settings.title"));
            unsafe {
                let _ = SetWindowTextW(self.hwnd_, pcwstr(&title));
            }
        }
        self.render_requested_ = true;
    }

    /// Legacy `SyncDockEnabled`.
    pub(crate) fn sync_dock_enabled(&mut self, enabled: bool) {
        self.dock_enabled_ = enabled;
    }

    /// Legacy `SyncDisplaySettings`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sync_display_settings(
        &mut self,
        spacing_scale: f32,
        component_spacing_scale: f32,
        item_font_size: f32,
        item_font_weight: f32,
        shortcut_arrow_mode: i32,
        icon_beautify_enabled: bool,
        icon_beautify_mode: i32,
        icon_beautify_bg_opacity: f32,
        icon_beautify_gradient_enabled: bool,
        icon_beautify_bg_start_r: f32,
        icon_beautify_bg_start_g: f32,
        icon_beautify_bg_start_b: f32,
        icon_beautify_bg_end_r: f32,
        icon_beautify_bg_end_g: f32,
        icon_beautify_bg_end_b: f32,
        icon_beautify_gradient_direction: i32,
    ) {
        self.icon_spacing_scale_ = spacing_scale;
        self.component_spacing_scale_ = component_spacing_scale;
        self.item_font_size_ = item_font_size;
        self.item_font_weight_ = item_font_weight;
        self.shortcut_arrow_mode_ = shortcut_arrow_mode;
        self.icon_beautify_enabled_ = icon_beautify_enabled;
        self.icon_beautify_mode_ = icon_beautify_mode;
        self.icon_beautify_bg_opacity_ = icon_beautify_bg_opacity;
        self.icon_beautify_gradient_enabled_ = icon_beautify_gradient_enabled;
        self.icon_beautify_bg_start_r_ = icon_beautify_bg_start_r;
        self.icon_beautify_bg_start_g_ = icon_beautify_bg_start_g;
        self.icon_beautify_bg_start_b_ = icon_beautify_bg_start_b;
        self.icon_beautify_bg_end_r_ = icon_beautify_bg_end_r;
        self.icon_beautify_bg_end_g_ = icon_beautify_bg_end_g;
        self.icon_beautify_bg_end_b_ = icon_beautify_bg_end_b;
        self.icon_beautify_gradient_direction_ = icon_beautify_gradient_direction;
    }
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Legacy static `SettingsWindow::WndProc`.
unsafe extern "system" fn settings_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let app = if message == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        let app = unsafe { create.as_ref() }
            .map(|create| create.lpCreateParams as *mut SettingsWindow)
            .unwrap_or(std::ptr::null_mut());
        if !app.is_null() {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, app as isize);
            }
        }
        app
    } else {
        unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsWindow }
    };

    match message {
        crate::settings_slint::SLINT_REQUEST_MESSAGE => {
            // SAFETY: wparam owns the boxed request frame posted by the UI thread.
            let frame = unsafe { Box::from_raw(wparam.0 as *mut String) };
            if !app.is_null() {
                // SAFETY: the pointer belongs to the live settings window.
                let window = unsafe { &*app };
                if let Some(web_ui) = window.web_ui_.as_ref() {
                    crate::settings_slint::dispatch_request(web_ui, &frame);
                }
            }
            return LRESULT(0);
        }
        crate::settings_slint::SLINT_CLOSED_MESSAGE => {
            if !app.is_null() {
                // SAFETY: the pointer belongs to the live settings window.
                unsafe { (*app).request_close() };
            }
            return LRESULT(0);
        }
        WM_TIMER => {
            if !app.is_null() {
                // SAFETY: the pointer belongs to the live settings window.
                let window = unsafe { &mut *app };
                if wparam.0 == SETTINGS_REFRESH_TIMER_ID {
                    window.flush_dirty_settings();
                    window.push_web_status();
                    window.render_requested_ = true;
                    return LRESULT(0);
                }
                if wparam.0 == SETTINGS_FOLDER_PICKER_TIMER_ID {
                    window.show_folder_picker_deferred();
                    return LRESULT(0);
                }
                if wparam.0 == SETTINGS_STEAM_PICKER_TIMER_ID {
                    window.show_steam_folder_picker_deferred();
                    return LRESULT(0);
                }
                if wparam.0 == SETTINGS_FILE_PICKER_TIMER_ID {
                    window.show_file_picker_deferred();
                    return LRESULT(0);
                }
            }
        }
        SETTINGS_EVENT_POST_MESSAGE => {
            // SAFETY: the wparam owns the boxed packet posted by a
            // background thread; it is freed exactly once here.
            let packet = unsafe { Box::from_raw(wparam.0 as *mut SettingsEventPacket) };
            if !app.is_null() {
                // SAFETY: the pointer belongs to the live settings window.
                let window = unsafe { &*app };
                if let Some(web_ui) = window.web_ui_.as_ref() {
                    web_ui.post_event(&packet.name, &packet.json);
                }
            }
            return LRESULT(0);
        }
        WM_SIZE => {
            if wparam.0 != SIZE_MINIMIZED as usize && !app.is_null() {
                // SAFETY: the pointer belongs to the live settings window.
                let window = unsafe { &mut *app };
                if let Some(web_ui) = window.web_ui_.as_ref() {
                    web_ui.resize(
                        loword(lparam.0 as usize) as i32,
                        hiword(lparam.0 as usize) as i32,
                    );
                }
                let mut client = RECT::default();
                if !window.hwnd_.0.is_null()
                    && unsafe { GetClientRect(window.hwnd_, &mut client) }.is_ok()
                {
                    let _ = unsafe { InvalidateRect(Some(window.hwnd_), Some(&client), true) };
                    let _ = unsafe { UpdateWindow(window.hwnd_) };
                }
            }
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            if !app.is_null() {
                // SAFETY: the pointer belongs to the live settings window.
                let window = unsafe { &mut *app };
                window.dpi_scale_ = loword(wparam.0) as f32 / 96.0;
                let suggested = lparam.0 as *const RECT;
                if let Some(suggested) = unsafe { suggested.as_ref() } {
                    let _ = unsafe {
                        SetWindowPos(
                            hwnd,
                            None,
                            suggested.left,
                            suggested.top,
                            suggested.right - suggested.left,
                            suggested.bottom - suggested.top,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        )
                    };
                }
            }
            return LRESULT(0);
        }
        WM_GETMINMAXINFO => {
            let info = lparam.0 as *mut MINMAXINFO;
            if let Some(info) = unsafe { info.as_mut() } {
                info.ptMinTrackSize = POINT { x: 500, y: 350 };
            }
            return LRESULT(0);
        }
        WM_CLOSE => {
            if !app.is_null() {
                // SAFETY: the pointer belongs to the live settings window.
                unsafe { (*app).request_close() };
            }
            return LRESULT(0);
        }
        WM_DESTROY => return LRESULT(0),
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}
