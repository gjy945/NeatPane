//! DesktopApp integration for the docked full-width Top Shell Bar.
//!
//! Owns the AppBar registration, full-width composition surface, rendering,
//! hit testing, fullscreen avoidance, emergency hotkey and cleanup.

use std::time::Instant;

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_UNIT_MODE_PIXELS,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromWindow,
    ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, TrackMouseEvent, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_SHIFT, TME_LEAVE,
    TRACKMOUSEEVENT, VK_F12,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClassNameW, GetClientRect, GetForegroundWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsWindow, IsWindowVisible, IsZoomed,
    KillTimer, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWLP_USERDATA, HTCLIENT,
    HTTRANSPARENT, HWND_NOTOPMOST, HWND_TOPMOST, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, WM_DESTROY, WM_DPICHANGED, WM_DISPLAYCHANGE,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCCREATE,
    WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::Matrix3x2;

use crate::app::desktop_app::DesktopApp;
use crate::constants::{
    TOP_BAR_APPBAR_MESSAGE, TOP_BAR_HOTKEY_ID, TOP_BAR_REFRESH_INTERVAL_MS, TOP_BAR_REFRESH_MESSAGE,
    TOP_BAR_TIMER_ID, TOP_BAR_WINDOW_CLASS_NAME,
};
use crate::telemetry::format::{format_bytes_compact, format_percent, PLACEHOLDER};
use crate::telemetry::hub::{TelemetryConfig, TelemetryHub, TelemetrySnapshot};
use crate::top_bar::appbar::AppBarRegistration;
use crate::top_bar::geometry::{dip_to_px, point_in_rect, query_target_monitor};
use crate::top_bar::layout::{layout_top_bar, TopBarCellKind};
use crate::top_bar::backdrop::apply_material_attributes;
use crate::top_bar::settings::{
    TASKBAR_MODE_RESERVE, TASKBAR_MODE_RESTORE, TASKBAR_MODE_TAKEOVER, THEME_AUTO,
};
use crate::top_bar::theme::resolve_theme;
use crate::top_bar::wallpaper::{light_theme_for_luminance, sample_top_wallpaper_luminance};
use crate::top_bar::{color, notify_callback, TopBar, TopBarTextFormats};
use crate::ui_animation_scheduler::{UiAnimationScheduler, UiAnimationSurface};
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn window_valid(window: HWND) -> bool {
    !window.0.is_null() && unsafe { IsWindow(Some(window)) }.as_bool()
}

fn client_point_from_lparam(lparam: LPARAM) -> POINT {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    POINT { x, y }
}

fn screen_point_from_lparam(lparam: LPARAM) -> POINT {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    POINT { x, y }
}

fn rects_equal(a: &RECT, b: &RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

fn window_class_name(hwnd: HWND) -> String {
    let mut buffer = [0u16; 128];
    // SAFETY: buffer is writable and sized.
    let length = unsafe { GetClassNameW(hwnd, &mut buffer) };
    if length <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

/// True when the current foreground window is a fullscreen app covering the
/// monitor that hosts the bar. Maximized windows are excluded because they
/// already respect the reserved work area.
fn foreground_fullscreen_covers(bar_monitor: &RECT) -> bool {
    // SAFETY: plain foreground query.
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0.is_null() || !unsafe { IsWindowVisible(foreground) }.as_bool() {
        return false;
    }
    if unsafe { IsZoomed(foreground) }.as_bool() {
        return false;
    }
    let mut pid = 0u32;
    // SAFETY: pid output is writable.
    unsafe { GetWindowThreadProcessId(foreground, Some(&mut pid)) };
    // SAFETY: plain pid query.
    if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
        return false;
    }
    let class = window_class_name(foreground);
    if matches!(
        class.as_str(),
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    ) {
        return false;
    }
    let mut rect = RECT::default();
    // SAFETY: `rect` is writable.
    if unsafe { GetWindowRect(foreground, &mut rect) }.is_err() {
        return false;
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return false;
    }
    let covers_bar_monitor = rect.left <= bar_monitor.left
        && rect.top <= bar_monitor.top
        && rect.right >= bar_monitor.right
        && rect.bottom >= bar_monitor.bottom;
    if !covers_bar_monitor {
        return false;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..MONITORINFO::default()
    };
    // SAFETY: monitor info is writable and correctly sized.
    if !unsafe {
        GetMonitorInfoW(
            MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST),
            &mut info,
        )
    }
    .as_bool()
    {
        return false;
    }
    let mon_w = info.rcMonitor.right - info.rcMonitor.left;
    let mon_h = info.rcMonitor.bottom - info.rcMonitor.top;
    width >= mon_w.saturating_sub(2) && height >= mon_h.saturating_sub(2)
}

impl DesktopApp {
    /// Static window procedure for the Shell Bar host window.
    pub(crate) unsafe extern "system" fn top_bar_wnd_proc(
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
            // SAFETY: the create structure carries the app pointer.
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, app as isize) };
            app
        } else {
            // SAFETY: plain user-data lookup.
            unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Self }
        };
        if let Some(app) = unsafe { app.as_mut() } {
            return unsafe { app.handle_top_bar_message(hwnd, message, wparam, lparam) };
        }
        // SAFETY: default handling before the app pointer exists.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    /// Loads persisted settings during startup and starts the bar if enabled.
    pub(crate) fn top_bar_init(&mut self) {
        self.top_bar = TopBar::load();
        if self.top_bar.settings.taskbar_mode == TASKBAR_MODE_RESTORE {
            // "restore" returns the system to its default state: no bar and
            // no native taskbar override.
            self.top_bar.settings.enabled = false;
        }
        if self.top_bar.settings.enabled {
            self.top_bar_start();
        }
        write_diagnostic_log_entry(
            &format!(
                "TopBar initialized enabled={} mode={} hwnd={:?}",
                self.top_bar.settings.enabled,
                self.top_bar.settings.taskbar_mode,
                self.top_bar.hwnd
            ),
            DiagnosticLogLevel::Info,
        );
    }

    /// Toggles the bar and persists the new state.
    pub(crate) fn top_bar_toggle(&mut self) {
        if self.top_bar.settings.enabled || window_valid(self.top_bar.hwnd) {
            self.top_bar.settings.enabled = false;
            self.top_bar.settings.save();
            self.top_bar_shutdown();
            write_diagnostic_log_entry("TopBar toggled OFF", DiagnosticLogLevel::Info);
        } else {
            if self.top_bar.settings.taskbar_mode == TASKBAR_MODE_RESTORE {
                self.top_bar.settings.taskbar_mode = TASKBAR_MODE_RESERVE.to_owned();
            }
            self.top_bar.settings.enabled = true;
            self.top_bar.settings.normalize();
            self.top_bar.settings.save();
            self.top_bar_start();
            write_diagnostic_log_entry("TopBar toggled ON", DiagnosticLogLevel::Info);
        }
    }

    fn top_bar_hotkey_target(&self) -> HWND {
        if !self.control_hwnd.0.is_null() {
            self.control_hwnd
        } else {
            self.top_bar.hwnd
        }
    }

    fn top_bar_register_hotkey(&mut self) {
        if !self.top_bar.settings.emergency_hotkey || self.top_bar.hotkey_registered {
            return;
        }
        let target = self.top_bar_hotkey_target();
        if target.0.is_null() {
            return;
        }
        // SAFETY: registers a system-wide hotkey owned by the control window.
        let result = unsafe {
            RegisterHotKey(
                Some(target),
                TOP_BAR_HOTKEY_ID,
                MOD_CONTROL | MOD_ALT | MOD_SHIFT,
                VK_F12.0 as u32,
            )
        };
        if result.is_ok() {
            self.top_bar.hotkey_registered = true;
            write_diagnostic_log_entry(
                "TopBar emergency hotkey registered (Ctrl+Alt+Shift+F12)",
                DiagnosticLogLevel::Info,
            );
        } else {
            write_diagnostic_log_entry(
                "TopBar emergency hotkey registration failed",
                DiagnosticLogLevel::Warning,
            );
        }
    }

    fn top_bar_unregister_hotkey(&mut self) {
        if !self.top_bar.hotkey_registered {
            return;
        }
        let target = self.top_bar_hotkey_target();
        if !target.0.is_null() {
            // SAFETY: matches the successful `RegisterHotKey`.
            let _ = unsafe { UnregisterHotKey(Some(target), TOP_BAR_HOTKEY_ID) };
        }
        self.top_bar.hotkey_registered = false;
    }

    fn top_bar_apply_taskbar_mode(&mut self) {
        match self.top_bar.settings.taskbar_mode.as_str() {
            TASKBAR_MODE_TAKEOVER => {
                let _ = self.top_bar.taskbar_lease.acquire();
            }
            _ => self.top_bar.taskbar_lease.restore(),
        }
    }

    /// Creates the host window, registers the AppBar, starts providers and
    /// shows the bar.
    pub(crate) fn top_bar_start(&mut self) {
        if window_valid(self.top_bar.hwnd) {
            return;
        }
        self.top_bar.settings.normalize();
        let class = wide_z(TOP_BAR_WINDOW_CLASS_NAME);
        let title = wide_z("NeatPane Top Bar");
        let ex_style = WS_EX_NOACTIVATE
            | WS_EX_TOOLWINDOW
            | WS_EX_NOREDIRECTIONBITMAP
            | WS_EX_TOPMOST;
        // SAFETY: creates the Shell Bar host owned by this app.
        let created = unsafe {
            CreateWindowExW(
                ex_style,
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                0,
                0,
                10,
                10,
                None,
                None,
                Some(self.instance),
                Some(self as *mut Self as *const core::ffi::c_void),
            )
        };
        let Ok(hwnd) = created else {
            write_diagnostic_log_entry("TopBar CreateWindowExW failed", DiagnosticLogLevel::Error);
            self.top_bar.settings.enabled = false;
            self.top_bar.settings.save();
            return;
        };
        self.top_bar.hwnd = hwnd;
        // Real blurred backdrop behind the low-alpha tint (sibling WinComp
        // helper window, clipped to the square full-width panel).
        self.top_bar.backdrop = crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor::new();
        let backdrop_ready = self.top_bar.backdrop.initialize_popup(hwnd, true, true);
        self.top_bar.backdrop_available = backdrop_ready;
        if !backdrop_ready {
            write_diagnostic_log_entry(
                &format!(
                    "TopBar native backdrop unavailable: {}",
                    self.top_bar.backdrop.last_error()
                ),
                DiagnosticLogLevel::Warning,
            );
        }

        self.top_bar_register_hotkey();
        let _ = self.top_bar_refresh_theme(false);
        self.top_bar_apply_taskbar_mode();
        self.top_bar_reposition();
        self.ensure_top_bar_formats();

        let notify_target = self.top_bar_hotkey_target();
        let on_dirty = notify_callback(notify_target, TOP_BAR_REFRESH_MESSAGE);
        let providers = &self.top_bar.settings.providers;
        let config = TelemetryConfig {
            cpu_enabled: providers.cpu.enabled,
            cpu_interval_ms: providers.cpu.interval_ms,
            memory_enabled: providers.memory.enabled,
            memory_interval_ms: providers.memory.interval_ms,
            clock_enabled: providers.clock.enabled,
            clock_interval_ms: providers.clock.interval_ms,
            active_window_enabled: providers.active_window.enabled,
            active_window_interval_ms: providers.active_window.interval_ms,
        };
        self.top_bar.hub = Some(TelemetryHub::start(config, on_dirty));
        // SAFETY: plain timer registration on the stable control window.
        unsafe {
            SetTimer(
                Some(notify_target),
                TOP_BAR_TIMER_ID,
                TOP_BAR_REFRESH_INTERVAL_MS,
                None,
            );
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        self.top_bar.visible = true;
        self.top_bar_invalidate();
        write_diagnostic_log_entry(
            &format!(
                "TopBar started hwnd={hwnd:?} dpi={} rect={:?} appbar={}",
                self.top_bar.dpi,
                self.top_bar.window_rect,
                self.top_bar.appbar.as_ref().is_some_and(|a| a.is_reserved())
            ),
            DiagnosticLogLevel::Info,
        );
    }

    /// Stops threads, releases the AppBar and restores the native taskbar.
    /// Idempotent; safe to call from any shutdown path.
    pub(crate) fn top_bar_shutdown(&mut self) {
        self.top_bar_unregister_hotkey();
        let timer_owner = self.top_bar_hotkey_target();
        if !timer_owner.0.is_null() {
            // SAFETY: kills the Shell Bar tick timer if it was set.
            unsafe {
                let _ = KillTimer(Some(timer_owner), TOP_BAR_TIMER_ID);
            }
        }
        if !self.top_bar.hwnd.0.is_null() {
            // SAFETY: kills any timer registered on the bar window itself.
            unsafe {
                let _ = KillTimer(Some(self.top_bar.hwnd), TOP_BAR_TIMER_ID);
            }
        }
        if self.top_bar.hover_frame_token != 0 {
            self.scheduler.cancel(self.top_bar.hover_frame_token);
            self.top_bar.hover_frame_token = 0;
        }
        // 1. Stop provider threads first.
        if let Some(mut hub) = self.top_bar.hub.take() {
            hub.stop_all();
        }
        // 2. Release the AppBar work-area reservation, then restore taskbar.
        if let Some(mut appbar) = self.top_bar.appbar.take() {
            appbar.release();
        }
        self.top_bar.taskbar_lease.restore();
        // 3. Drop composition/backdrop resources and destroy the window.
        self.top_bar.backdrop.reset();
        self.top_bar.backdrop_available = false;
        self.top_bar.surface = None;
        self.top_bar.visual = None;
        self.top_bar.target = None;
        self.top_bar.surface_width = 0;
        self.top_bar.surface_height = 0;
        let hwnd = self.top_bar.hwnd;
        if window_valid(hwnd) {
            // SAFETY: destroys the Shell Bar host window owned by this app.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        self.top_bar.hwnd = HWND::default();
        self.top_bar.visible = false;
        self.top_bar.hover_cell = None;
        self.top_bar.hover_target = None;
        self.top_bar.hover_progress = 0.0;
        self.top_bar.hover_last_frame_ms = 0.0;
        self.top_bar.last_signature.clear();
        self.top_bar.cell_rects.clear();
        self.top_bar.brand_rect = RECT::default();
        self.top_bar.formats = None;
        self.top_bar.formats_dpi = 0;
        self.top_bar.render_error_logged = false;
        self.top_bar.appbar_warning_logged = false;
        self.top_bar.fullscreen_hidden = false;
        self.top_bar.emergency_hidden = false;
        self.top_bar.monitor_check_counter = 0;
        self.top_bar.reposition_in_progress = false;
        self.top_bar.wallpaper_light = None;
        self.top_bar.wallpaper_luma = None;
        self.top_bar.last_wallpaper_probe = None;
        self.top_bar.last_material_light = None;
    }

    fn top_bar_refresh_theme(&mut self, force_wallpaper_probe: bool) -> bool {
        let mode = self.top_bar.settings.theme.clone();
        if mode == THEME_AUTO || mode == "followPersonalization" {
            let stale = self
                .top_bar
                .last_wallpaper_probe
                .map(|probe| probe.elapsed().as_secs() >= 20)
                .unwrap_or(true);
            if force_wallpaper_probe || stale {
                self.top_bar.last_wallpaper_probe = Some(Instant::now());
                let luma = sample_top_wallpaper_luminance();
                self.top_bar.wallpaper_luma = luma;
                self.top_bar.wallpaper_light = luma.map(light_theme_for_luminance);
            }
        }
        let follow_light = self.is_light_content_theme();
        let system_light = crate::app::app_context_commands::is_windows_app_light_theme_enabled();
        let tokens = resolve_theme(
            &mode,
            follow_light,
            system_light,
            self.top_bar.wallpaper_light,
        );
        let changed = tokens != self.top_bar.tokens;
        if changed {
            self.top_bar.tokens = tokens;
            self.top_bar.light_theme = tokens.light;
            write_diagnostic_log_entry(
                &format!(
                    "TopBar theme -> {} (mode={} wallpaperLuma={:?} systemLight={})",
                    if tokens.light { "light" } else { "dark" },
                    mode,
                    self.top_bar.wallpaper_luma,
                    system_light
                ),
                DiagnosticLogLevel::Info,
            );
        }
        let hwnd = self.top_bar.hwnd;
        if window_valid(hwnd) && self.top_bar.last_material_light != Some(tokens.light) {
            apply_material_attributes(hwnd, tokens.light);
            self.top_bar.last_material_light = Some(tokens.light);
        }
        changed
    }

    fn ensure_top_bar_formats(&mut self) -> bool {
        let dpi = self.top_bar.dpi;
        if self.top_bar.formats.is_none() || self.top_bar.formats_dpi != dpi {
            self.top_bar.formats = self
                .dwrite_factory
                .as_ref()
                .and_then(|factory| TopBarTextFormats::create(factory, dpi));
            self.top_bar.formats_dpi = dpi;
            true
        } else {
            false
        }
    }

    fn refresh_top_bar_hit_rects(&mut self) {
        let layout = layout_top_bar(
            self.top_bar.bar_client_rect,
            self.top_bar.dpi,
            &self.top_bar.settings.item_order,
            self.top_bar.settings.show_active_window,
        );
        self.top_bar.brand_rect = layout.brand_rect;
        self.top_bar.cell_rects = layout.cells.iter().map(|cell| cell.rect).collect();
    }

    /// Registers/updates the AppBar reservation and moves the window to the
    /// system-approved rectangle for the target monitor.
    pub(crate) fn top_bar_reposition(&mut self) -> bool {
        if self.top_bar.reposition_in_progress {
            return false;
        }
        self.top_bar.reposition_in_progress = true;
        let result = self.top_bar_reposition_inner();
        self.top_bar.reposition_in_progress = false;
        result
    }

    fn top_bar_reposition_inner(&mut self) -> bool {
        let hwnd = self.top_bar.hwnd;
        if !window_valid(hwnd) {
            return false;
        }
        let policy = self.top_bar.settings.monitor.clone();
        let Some(monitor) = query_target_monitor(&policy, hwnd) else {
            return false;
        };
        let thickness = dip_to_px(self.top_bar.settings.height_dip, monitor.dpi).max(1);

        if self.top_bar.appbar.is_none() {
            self.top_bar.appbar = AppBarRegistration::register(hwnd, TOP_BAR_APPBAR_MESSAGE);
            if self.top_bar.appbar.is_none() && !self.top_bar.appbar_warning_logged {
                self.top_bar.appbar_warning_logged = true;
                write_diagnostic_log_entry(
                    "TopBar AppBar registration failed; falling back to plain topmost bar",
                    DiagnosticLogLevel::Warning,
                );
            }
        }
        let reserved = self
            .top_bar
            .appbar
            .as_mut()
            .and_then(|appbar| appbar.reserve_top(monitor.monitor, thickness));
        let rect = reserved.unwrap_or(RECT {
            left: monitor.monitor.left,
            top: monitor.monitor.top,
            right: monitor.monitor.right,
            bottom: monitor.monitor.top + thickness,
        });
        let width = (rect.right - rect.left).max(1);
        let height = (rect.bottom - rect.top).max(1);

        let old_rect = self.top_bar.window_rect;
        let old_dpi = self.top_bar.dpi;
        let old_width = self.top_bar.window_rect.right - self.top_bar.window_rect.left;
        let old_height = self.top_bar.window_rect.bottom - self.top_bar.window_rect.top;
        let size_changed =
            self.top_bar.surface_width != width as u32 || self.top_bar.surface_height != height as u32;
        self.top_bar.window_rect = rect;
        self.top_bar.bar_client_rect = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let rect_changed = !rects_equal(&old_rect, &rect);
        self.top_bar.dpi = monitor.dpi;
        if rect_changed || old_dpi != monitor.dpi || self.top_bar.surface_width == 0 {
            let insert_after = if self.top_bar.fullscreen_hidden || self.top_bar.emergency_hidden {
                HWND_NOTOPMOST
            } else {
                HWND_TOPMOST
            };
            // SAFETY: plain window placement; never activates the bar.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(insert_after),
                    rect.left,
                    rect.top,
                    width,
                    height,
                    SWP_NOACTIVATE,
                );
            }
            if self.top_bar.backdrop.is_available() {
                self.top_bar.backdrop.set_popup_topmost(
                    !self.top_bar.fullscreen_hidden && !self.top_bar.emergency_hidden,
                );
                self.top_bar.backdrop.reattach(hwnd);
            }
        }
        // SAFETY: plain DPI query on the live bar window.
        let window_dpi = unsafe { GetDpiForWindow(hwnd) };
        let effective_dpi = if window_dpi == 0 {
            monitor.dpi
        } else {
            window_dpi
        };
        if old_dpi != effective_dpi {
            self.top_bar.dpi = effective_dpi;
        }
        self.refresh_top_bar_hit_rects();
        if size_changed || old_width != width || old_height != height || old_dpi != effective_dpi {
            self.top_bar.surface = None;
            self.top_bar.surface_width = 0;
            self.top_bar.surface_height = 0;
            self.top_bar.formats = None;
            self.top_bar.formats_dpi = 0;
            let _ = self.ensure_top_bar_formats();
        }
        rect_changed || old_dpi != effective_dpi
    }

    fn top_bar_invalidate(&self) {
        let hwnd = self.top_bar.hwnd;
        if self.top_bar.visible
            && !self.top_bar.fullscreen_hidden
            && !self.top_bar.emergency_hidden
            && window_valid(hwnd)
        {
            // SAFETY: plain invalidation of the Shell Bar host.
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }

    fn ensure_top_bar_surface(&mut self) -> bool {
        let hwnd = self.top_bar.hwnd;
        if !window_valid(hwnd) {
            return false;
        }
        let mut client = RECT::default();
        // SAFETY: `client` is writable.
        if unsafe { GetClientRect(hwnd, &mut client) }.is_err() {
            return false;
        }
        let width = (client.right - client.left).max(1) as u32;
        let height = (client.bottom - client.top).max(1) as u32;
        if self.top_bar.surface.is_some()
            && self.top_bar.surface_width == width
            && self.top_bar.surface_height == height
        {
            return true;
        }
        let Some(device) = self.dcomp_device.clone() else {
            return false;
        };
        if self.top_bar.target.is_none() {
            // SAFETY: creates the composition target for the bar host.
            let Ok(target) = (unsafe { device.CreateTargetForHwnd(hwnd, false) }) else {
                return false;
            };
            // SAFETY: creates a root visual.
            let Ok(visual) = (unsafe { device.CreateVisual() }) else {
                return false;
            };
            // SAFETY: sets the root visual on the live target.
            if unsafe { target.SetRoot(&visual) }.is_err() {
                return false;
            }
            self.top_bar.target = Some(target);
            self.top_bar.visual = Some(visual);
        }
        // SAFETY: creates the premultiplied composition surface.
        let surface = unsafe {
            device.CreateSurface(
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )
        };
        let Ok(surface) = surface else {
            return false;
        };
        let Some(visual) = self.top_bar.visual.as_ref() else {
            return false;
        };
        // SAFETY: binds the surface to the bar visual.
        if unsafe { visual.SetContent(&surface) }.is_err() {
            return false;
        }
        self.top_bar.surface = Some(surface);
        self.top_bar.surface_width = width;
        self.top_bar.surface_height = height;
        // SAFETY: commits the live composition device.
        if let Err(error) = unsafe { self.commit_composition_frame() } {
            write_diagnostic_log_entry(
                &format!("TopBar commit failed: {error}"),
                DiagnosticLogLevel::Warning,
            );
            return false;
        }
        true
    }

    unsafe fn paint_top_bar_window(&mut self, hwnd: HWND) {
        let mut paint = PAINTSTRUCT::default();
        // SAFETY: begins and ends the paint cycle for the bar host.
        let dc = unsafe { BeginPaint(hwnd, &mut paint) };
        if dc.0.is_null() {
            return;
        }
        if self.top_bar.visible && !self.top_bar.fullscreen_hidden && !self.top_bar.emergency_hidden
        {
            let _ = self.render_top_bar_frame();
        }
        // SAFETY: balances `BeginPaint`.
        let _ = unsafe { EndPaint(hwnd, &paint) };
    }

    fn render_top_bar_frame(&mut self) -> bool {
        if self.top_bar.formats.is_none() {
            let _ = self.ensure_top_bar_formats();
        }
        if self.top_bar.formats.is_none() {
            return false;
        }
        if !self.ensure_top_bar_surface() {
            if !self.top_bar.render_error_logged {
                self.top_bar.render_error_logged = true;
                write_diagnostic_log_entry(
                    "TopBar surface unavailable",
                    DiagnosticLogLevel::Warning,
                );
            }
            return false;
        }
        let Some(surface) = self.top_bar.surface.clone() else {
            return false;
        };
        self.top_bar.render_error_logged = false;
        if self.top_bar.backdrop.is_available() {
            let blur = (self.top_bar.tokens.blur_radius * self.top_bar.dpi.max(96) as f32 / 96.0)
                .clamp(8.0, 48.0);
            let frame = RECT {
                left: 0,
                top: 0,
                right: self.top_bar.surface_width as i32,
                bottom: self.top_bar.surface_height as i32,
            };
            let backdrop = &mut self.top_bar.backdrop;
            backdrop.begin_frame(true);
            backdrop.add_panel(frame, 0.0, blur);
            backdrop.end_frame(true);
        }
        let mut update_offset = POINT::default();
        // SAFETY: draws into the live composition surface.
        let context: windows::Win32::Graphics::Direct2D::ID2D1DeviceContext =
            match unsafe { surface.BeginDraw(None, &mut update_offset) } {
                Ok(context) => context,
                Err(error) => {
                    write_diagnostic_log_entry(
                        &format!("TopBar BeginDraw failed: {error}"),
                        DiagnosticLogLevel::Warning,
                    );
                    return false;
                }
            };
        let result = (|| -> windows::core::Result<()> {
            // SAFETY: configuring the draw context for physical pixels.
            unsafe {
                context.SetDpi(96.0, 96.0);
                context.SetUnitMode(D2D1_UNIT_MODE_PIXELS);
                context.SetTransform(&Matrix3x2::translation(
                    update_offset.x as f32,
                    update_offset.y as f32,
                ));
                context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                context.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));
            }
            let target: ID2D1RenderTarget = context.cast()?;
            self.draw_top_bar_content(&target);
            // SAFETY: restores identity before ending the draw.
            unsafe {
                context.SetTransform(&Matrix3x2::identity());
            }
            Ok(())
        })();
        if let Err(error) = result {
            write_diagnostic_log_entry(
                &format!("TopBar render failed: {error}"),
                DiagnosticLogLevel::Warning,
            );
            // SAFETY: always balance BeginDraw.
            let _ = unsafe { surface.EndDraw() };
            return false;
        }
        // SAFETY: ends the composition draw.
        if let Err(error) = unsafe { surface.EndDraw() } {
            write_diagnostic_log_entry(
                &format!("TopBar EndDraw failed: {error}"),
                DiagnosticLogLevel::Warning,
            );
            return false;
        }
        // SAFETY: commits the composition frame.
        if let Err(error) = unsafe { self.commit_composition_frame() } {
            write_diagnostic_log_entry(
                &format!("TopBar commit failed: {error}"),
                DiagnosticLogLevel::Warning,
            );
            return false;
        }
        true
    }

    fn draw_top_bar_content(&self, target: &ID2D1RenderTarget) {
        let tokens = self.top_bar.tokens;
        let dpi = self.top_bar.dpi;
        let bar = self.top_bar.bar_client_rect;
        let transparent = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };

        // Full-width square tint over the blurred backdrop. When the native
        // backdrop is unavailable fall back to a denser tint so text stays
        // readable on any wallpaper.
        let mut surface = tokens.surface_rgba;
        if !self.top_bar.backdrop.is_available() {
            let boost = if tokens.light { 0.34 } else { 0.24 };
            surface[3] = (surface[3] + boost).min(0.96);
        }
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            bar,
            0.0,
            color(surface, 1.0),
            transparent,
            0.0,
        );
        // 1 px bottom divider separating the bar from the windows below.
        let divider = RECT {
            left: bar.left,
            top: (bar.bottom - 1).max(bar.top),
            right: bar.right,
            bottom: bar.bottom,
        };
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            divider,
            0.0,
            color(tokens.divider_rgba, 1.0),
            transparent,
            0.0,
        );

        let layout = layout_top_bar(
            bar,
            dpi,
            &self.top_bar.settings.item_order,
            self.top_bar.settings.show_active_window,
        );
        let Some(formats) = self.top_bar.formats.as_ref() else {
            return;
        };
        let snapshot = self
            .top_bar
            .hub
            .as_ref()
            .map(TelemetryHub::snapshot)
            .unwrap_or_default();
        let cpu_text = snapshot
            .cpu
            .map(|sample| format_percent(sample.usage_percent))
            .unwrap_or_else(|| PLACEHOLDER.to_owned());
        let memory_text = snapshot
            .memory
            .map(|sample| format_bytes_compact(sample.used_bytes))
            .unwrap_or_else(|| PLACEHOLDER.to_owned());
        let (time_text, date_text) = match snapshot.clock.as_ref() {
            Some(clock) => (clock.time_text.clone(), clock.date_text.clone()),
            None => (PLACEHOLDER.to_owned(), PLACEHOLDER.to_owned()),
        };
        let cpu_placeholder = snapshot.cpu.is_none();
        let memory_placeholder = snapshot.memory.is_none();
        let clock_placeholder = snapshot.clock.is_none();

        // Hover micro-tint behind the active cell (no persistent frames).
        if let Some(hover_index) = self.top_bar.hover_cell {
            if self.top_bar.hover_progress > 0.01 {
                if let Some(cell) = layout.cells.get(hover_index) {
                    let progress = self.top_bar.hover_progress;
                    self.draw_d2d_rounded_rectangle_stroke_impl(
                        target,
                        cell.rect,
                        dip_to_px(4, dpi) as f32,
                        color(tokens.hover_tint_rgba, progress),
                        color(tokens.hover_stroke_rgba, progress),
                        1.0,
                    );
                }
            }
        }

        // Brand mark + wordmark (launcher entry).
        let mark = layout.brand_mark_rect;
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            mark,
            dip_to_px(5, dpi) as f32,
            color(tokens.accent_rgba, 1.0),
            transparent,
            0.0,
        );
        let dot = dip_to_px(3, dpi).max(2);
        let gap = dip_to_px(2, dpi).max(1);
        let center_x = mark.left + (mark.right - mark.left - (dot * 2 + gap)) / 2;
        let center_y = mark.top + (mark.bottom - mark.top - (dot * 2 + gap)) / 2;
        let dot_color = D2D1_COLOR_F {
            r: 0.98,
            g: 0.99,
            b: 1.0,
            a: 0.95,
        };
        for row in 0..2 {
            for col in 0..2 {
                let left = center_x + col * (dot + gap);
                let top = center_y + row * (dot + gap);
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    RECT {
                        left,
                        top,
                        right: left + dot,
                        bottom: top + dot,
                    },
                    (dot as f32) * 0.32,
                    dot_color,
                    transparent,
                    0.0,
                );
            }
        }
        self.draw_d2d_text_ellipsis(
            target,
            "NeatPane",
            layout.brand_text_rect,
            Some(&formats.brand),
            color(tokens.brand_text_rgba, 1.0),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        );

        // Center: current active window short title (ellipsized, no paths).
        if let Some(title_rect) = layout.title_rect {
            if self.top_bar.settings.show_active_window {
                if let Some(active) = snapshot.active_window.as_ref() {
                    if !active.title.is_empty() {
                        self.draw_d2d_text_ellipsis(
                            target,
                            &active.title,
                            title_rect,
                            Some(&formats.title),
                            color(tokens.muted_rgba, 0.82),
                            DWRITE_TEXT_ALIGNMENT_CENTER,
                            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            true,
                        );
                    }
                }
            }
        }

        // Right: telemetry micro-group with weak labels and strong values.
        let text_color = color(tokens.text_rgba, 1.0);
        let muted_color = color(tokens.muted_rgba, 1.0);
        for cell in &layout.cells {
            match cell.kind {
                TopBarCellKind::Cpu => {
                    self.draw_d2d_text_ellipsis(
                        target,
                        "CPU",
                        cell.label_rect,
                        Some(&formats.label),
                        muted_color,
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        false,
                    );
                    self.draw_d2d_text_ellipsis(
                        target,
                        &cpu_text,
                        cell.value_rect,
                        Some(&formats.value),
                        if cpu_placeholder {
                            muted_color
                        } else {
                            text_color
                        },
                        DWRITE_TEXT_ALIGNMENT_TRAILING,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        false,
                    );
                }
                TopBarCellKind::Memory => {
                    self.draw_d2d_text_ellipsis(
                        target,
                        "MEM",
                        cell.label_rect,
                        Some(&formats.label),
                        muted_color,
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        false,
                    );
                    self.draw_d2d_text_ellipsis(
                        target,
                        &memory_text,
                        cell.value_rect,
                        Some(&formats.value),
                        if memory_placeholder {
                            muted_color
                        } else {
                            text_color
                        },
                        DWRITE_TEXT_ALIGNMENT_TRAILING,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        false,
                    );
                }
                TopBarCellKind::Clock => {
                    let value_color = if clock_placeholder {
                        muted_color
                    } else {
                        text_color
                    };
                    self.draw_d2d_text_ellipsis(
                        target,
                        &time_text,
                        cell.value_rect,
                        Some(&formats.time),
                        value_color,
                        DWRITE_TEXT_ALIGNMENT_TRAILING,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        false,
                    );
                    self.draw_d2d_text_ellipsis(
                        target,
                        &date_text,
                        cell.sub_rect,
                        Some(&formats.date),
                        muted_color,
                        DWRITE_TEXT_ALIGNMENT_TRAILING,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        false,
                    );
                }
            }
        }
    }

    /// Periodic UI-thread refresh: theme, fullscreen avoidance, layout sync
    /// and re-render only when the rendered signature changed.
    pub(crate) fn top_bar_tick(&mut self) {
        if !window_valid(self.top_bar.hwnd) || self.top_bar.hub.is_none() {
            return;
        }
        if self.top_bar.emergency_hidden {
            return;
        }
        let mut dirty = self.top_bar_refresh_theme(false);
        if self.ensure_top_bar_formats() {
            dirty = true;
        }
        self.top_bar.monitor_check_counter = self.top_bar.monitor_check_counter.wrapping_add(1);
        if self.top_bar.monitor_check_counter % 2 == 0 && self.top_bar_check_fullscreen() {
            dirty = true;
        }
        if self.top_bar.monitor_check_counter % 4 == 0 && self.top_bar_reposition() {
            dirty = true;
        }
        let snapshot = self
            .top_bar
            .hub
            .as_ref()
            .map(TelemetryHub::snapshot)
            .unwrap_or_default();
        let signature = top_bar_signature(
            &snapshot,
            self.top_bar.tokens.light,
            self.top_bar.settings.show_active_window,
        );
        if signature != self.top_bar.last_signature {
            self.top_bar.last_signature = signature;
            dirty = true;
        }
        if dirty {
            self.top_bar_invalidate();
        }
    }

    /// Hides the bar (and drops TopMost) while a fullscreen window covers the
    /// bar monitor; restores it afterwards.
    fn top_bar_check_fullscreen(&mut self) -> bool {
        let hwnd = self.top_bar.hwnd;
        let Some(monitor) = query_target_monitor(&self.top_bar.settings.monitor, hwnd) else {
            return false;
        };
        let avoid = foreground_fullscreen_covers(&monitor.monitor);
        if avoid == self.top_bar.fullscreen_hidden {
            return false;
        }
        self.top_bar.fullscreen_hidden = avoid;
        if avoid {
            // SAFETY: drop TopMost and hide while fullscreen owns the screen.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            self.top_bar.backdrop.set_visible(false);
            self.top_bar.backdrop.set_popup_topmost(false);
            write_diagnostic_log_entry(
                "TopBar yielded to fullscreen app",
                DiagnosticLogLevel::Info,
            );
        } else {
            // SAFETY: restore visibility without activating.
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            self.top_bar.backdrop.set_popup_topmost(true);
            self.top_bar.backdrop.reattach(hwnd);
            self.top_bar.backdrop.set_visible(true);
            let _ = self.top_bar_reposition();
            // SAFETY: re-assert topmost after leaving fullscreen.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
            self.top_bar_invalidate();
            write_diagnostic_log_entry(
                "TopBar restored after fullscreen app",
                DiagnosticLogLevel::Info,
            );
        }
        true
    }

    /// Emergency hotkey (Ctrl+Alt+Shift+F12): hides the bar, releases the
    /// AppBar reservation and restores the native taskbar; pressing again
    /// brings them back.
    pub(crate) fn top_bar_emergency_toggle(&mut self) {
        if !window_valid(self.top_bar.hwnd) {
            return;
        }
        if self.top_bar.emergency_hidden {
            self.top_bar.emergency_hidden = false;
            self.top_bar.fullscreen_hidden = false;
            self.top_bar.visible = true;
            self.top_bar_apply_taskbar_mode();
            let _ = self.top_bar_reposition();
            // SAFETY: restore visibility without activating.
            unsafe {
                let _ = ShowWindow(self.top_bar.hwnd, SW_SHOWNOACTIVATE);
            }
            self.top_bar.backdrop.set_popup_topmost(true);
            self.top_bar.backdrop.reattach(self.top_bar.hwnd);
            self.top_bar.backdrop.set_visible(true);
            self.top_bar_invalidate();
            write_diagnostic_log_entry("TopBar emergency restore", DiagnosticLogLevel::Info);
        } else {
            self.top_bar.emergency_hidden = true;
            self.top_bar.visible = false;
            // SAFETY: hide immediately and release the reserved strip.
            unsafe {
                let _ = ShowWindow(self.top_bar.hwnd, SW_HIDE);
            }
            if let Some(mut appbar) = self.top_bar.appbar.take() {
                appbar.release();
            }
            self.top_bar.backdrop.set_visible(false);
            self.top_bar.taskbar_lease.restore();
            write_diagnostic_log_entry("TopBar emergency hide", DiagnosticLogLevel::Info);
        }
    }

    /// Explorer restarted (`TaskbarCreated`): rebuild the AppBar registration
    /// and the taskbar takeover lease without restarting the process.
    pub(crate) fn top_bar_on_taskbar_created(&mut self) {
        if !window_valid(self.top_bar.hwnd) {
            return;
        }
        if let Some(mut appbar) = self.top_bar.appbar.take() {
            appbar.release();
        }
        self.top_bar_apply_taskbar_mode();
        let _ = self.top_bar_reposition();
        if !self.top_bar.emergency_hidden && !self.top_bar.fullscreen_hidden {
            // SAFETY: re-show the bar without activating.
            unsafe {
                let _ = ShowWindow(self.top_bar.hwnd, SW_SHOWNOACTIVATE);
            }
            self.top_bar.backdrop.set_popup_topmost(true);
            self.top_bar.backdrop.reattach(self.top_bar.hwnd);
            self.top_bar.backdrop.set_visible(true);
        }
        self.top_bar_invalidate();
        write_diagnostic_log_entry(
            "TopBar re-registered after TaskbarCreated",
            DiagnosticLogLevel::Info,
        );
    }

    /// Handles `ABN_POSCHANGED` notifications from the AppBar manager.
    pub(crate) fn top_bar_on_appbar_pos_changed(&mut self) {
        if !window_valid(self.top_bar.hwnd) || self.top_bar.emergency_hidden {
            return;
        }
        let _ = self.top_bar_reposition();
        self.top_bar_invalidate();
    }

    fn ensure_top_bar_hover_animation(&mut self) {
        if self.top_bar.hover_frame_token != 0 {
            return;
        }
        let app_ptr = self.self_ptr.get();
        if app_ptr.is_null() {
            return;
        }
        self.top_bar.hover_last_frame_ms = 0.0;
        let token = self.scheduler.start_animation(
            UiAnimationSurface::FloatingDock,
            Some(Box::new(move |now_milliseconds| {
                // SAFETY: `self_ptr` is stable for the app lifetime.
                let app = unsafe { &mut *app_ptr };
                app.top_bar_hover_frame(now_milliseconds)
            })),
        );
        self.top_bar.hover_frame_token = token;
    }

    fn top_bar_set_hover(&mut self, target: Option<usize>) {
        if self.top_bar.hover_target == target {
            return;
        }
        self.top_bar.hover_target = target;
        if let Some(index) = target {
            if self.top_bar.hover_cell != Some(index) {
                self.top_bar.hover_cell = Some(index);
                self.top_bar.hover_progress = 0.0;
            }
        }
        self.ensure_top_bar_hover_animation();
    }

    fn top_bar_hover_frame(&mut self, now_milliseconds: f64) -> bool {
        if !window_valid(self.top_bar.hwnd) || !self.top_bar.visible {
            self.top_bar.hover_frame_token = 0;
            return false;
        }
        let now = if now_milliseconds > 0.0 {
            now_milliseconds
        } else {
            UiAnimationScheduler::monotonic_milliseconds()
        };
        let dt = if self.top_bar.hover_last_frame_ms > 0.0 {
            (now - self.top_bar.hover_last_frame_ms).clamp(0.0, 50.0) as f32
        } else {
            16.0
        };
        self.top_bar.hover_last_frame_ms = now;
        let step = dt / self.top_bar.tokens.hover_ms.max(1.0);
        let keep;
        if self.top_bar.hover_target.is_some() {
            self.top_bar.hover_progress = (self.top_bar.hover_progress + step).min(1.0);
            keep = self.top_bar.hover_progress < 1.0;
        } else {
            self.top_bar.hover_progress = (self.top_bar.hover_progress - step).max(0.0);
            if self.top_bar.hover_progress <= 0.0 {
                self.top_bar.hover_cell = None;
            }
            keep = self.top_bar.hover_progress > 0.0;
        }
        self.top_bar_invalidate();
        if !keep {
            self.top_bar.hover_frame_token = 0;
            self.top_bar.hover_last_frame_ms = 0.0;
        }
        keep
    }

    unsafe fn handle_top_bar_message(
        &mut self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_NCHITTEST => {
                if !self.top_bar.visible
                    || self.top_bar.fullscreen_hidden
                    || self.top_bar.emergency_hidden
                {
                    return LRESULT(HTTRANSPARENT as isize);
                }
                let mut point = screen_point_from_lparam(lparam);
                // SAFETY: converts screen to client coordinates for the bar.
                let _ = unsafe { ScreenToClient(hwnd, &mut point) };
                let interactive = point_in_rect(&self.top_bar.brand_rect, point)
                    || self
                        .top_bar
                        .cell_rects
                        .iter()
                        .any(|rect| point_in_rect(rect, point));
                if interactive {
                    LRESULT(HTCLIENT as isize)
                } else {
                    // Blank and title areas stay click-through.
                    LRESULT(HTTRANSPARENT as isize)
                }
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                unsafe { self.paint_top_bar_window(hwnd) };
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let mut tracking = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: registers a leave notification for the bar.
                unsafe {
                    let _ = TrackMouseEvent(&mut tracking);
                }
                let point = client_point_from_lparam(lparam);
                let hovered = self
                    .top_bar
                    .cell_rects
                    .iter()
                    .position(|rect| point_in_rect(rect, point));
                self.top_bar_set_hover(hovered);
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                self.top_bar_set_hover(None);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let point = client_point_from_lparam(lparam);
                if point_in_rect(&self.top_bar.brand_rect, point) {
                    // Left entry opens NeatPane's own surface (settings).
                    self.show_settings_window();
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_RBUTTONUP => LRESULT(0),
            0x001A => {
                // WM_SETTINGCHANGE: AppsUseLightTheme / wallpaper changed.
                let _ = self.top_bar_refresh_theme(true);
                self.top_bar_invalidate();
                LRESULT(0)
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                let _ = self.top_bar_reposition();
                self.top_bar.formats = None;
                self.top_bar.formats_dpi = 0;
                let _ = self.ensure_top_bar_formats();
                self.top_bar_invalidate();
                LRESULT(0)
            }
            WM_DESTROY => {
                if self.top_bar.hwnd == hwnd {
                    self.top_bar.hwnd = HWND::default();
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }
}

fn top_bar_signature(snapshot: &TelemetrySnapshot, light: bool, show_title: bool) -> String {
    let cpu = snapshot
        .cpu
        .map(|sample| format_percent(sample.usage_percent))
        .unwrap_or_else(|| PLACEHOLDER.to_owned());
    let memory = snapshot
        .memory
        .map(|sample| format_bytes_compact(sample.used_bytes))
        .unwrap_or_else(|| PLACEHOLDER.to_owned());
    let (time, date) = match snapshot.clock.as_ref() {
        Some(clock) => (clock.time_text.as_str(), clock.date_text.as_str()),
        None => (PLACEHOLDER, PLACEHOLDER),
    };
    let title = if show_title {
        snapshot
            .active_window
            .as_ref()
            .map(|window| window.title.as_str())
            .unwrap_or("")
    } else {
        ""
    };
    format!("{cpu}|{memory}|{time}|{date}|{title}|{light}")
}
