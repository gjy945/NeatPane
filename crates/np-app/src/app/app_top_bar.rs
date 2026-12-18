//! DesktopApp integration for the docked full-width Top Shell Bar.
//!
//! Owns the AppBar registration, full-width composition surface, rendering,
//! hit testing, fullscreen avoidance, emergency hotkey and cleanup.

use std::time::Instant;

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_UNIT_MODE_PIXELS,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, MF_STRING, TrackPopupMenu, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_MBUTTONUP, WM_MOUSEWHEEL,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, DeleteObject, EndPaint, GetMonitorInfoW, InvalidateRect,
    MonitorFromWindow, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetTickCount64};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, ReleaseCapture, SetCapture, TrackMouseEvent, UnregisterHotKey,
    MOD_ALT, MOD_CONTROL, MOD_SHIFT, TME_LEAVE, TRACKMOUSEEVENT, VK_F12, VK_LBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, GetClassNameW, GetClientRect,
    GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
    IsWindow, IsWindowVisible, IsZoomed, KillTimer, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, GWLP_USERDATA, HTCLIENT, HTTRANSPARENT, HWND_NOTOPMOST, HWND_TOPMOST,
    MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE,
    SW_SHOWNOACTIVATE, WM_DESTROY, WM_DPICHANGED, WM_DISPLAYCHANGE, WM_ERASEBKGND,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCCREATE, WM_NCHITTEST,
    WM_CHAR, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::Matrix3x2;

use crate::app::desktop_app::DesktopApp;
use crate::constants::{
    TOP_BAR_APPBAR_MESSAGE, TOP_BAR_CALENDAR_CLASS_NAME, TOP_BAR_HOTKEY_ID,
    TOP_BAR_NETWORK_CLASS_NAME, TOP_BAR_REFRESH_INTERVAL_MS, TOP_BAR_REFRESH_MESSAGE,
    TOP_BAR_TIMER_ID, TOP_BAR_TRAY_CLASS_NAME, TOP_BAR_VOLUME_CLASS_NAME,
    TOP_BAR_WINDOW_CLASS_NAME,
};
use crate::telemetry::format::{format_percent, format_rate_compact, PLACEHOLDER};
use crate::telemetry::hub::{TelemetryConfig, TelemetryHub, TelemetrySnapshot};
use crate::top_bar::appbar::AppBarRegistration;
use crate::top_bar::geometry::{dip_to_px, point_in_rect, query_target_monitor};
use crate::top_bar::calendar::{
    layout_calendar, month_cells, month_title, next_month, prev_month, CALENDAR_HEIGHT_DIP,
    CALENDAR_WIDTH_DIP, WEEKDAY_LABELS,
};
use crate::top_bar::layout::{layout_top_bar, SystemIconKind, TopBarCellKind, TopBarLayout};
use crate::top_bar::network::{layout_network, NetworkHover, NETWORK_MAX_ROWS};
use crate::top_bar::tasks;
use crate::top_bar::volume::{
    layout_volume, stepped_volume, volume_from_track_x, VOLUME_HEIGHT_DIP, VOLUME_WIDTH_DIP,
};
use crate::top_bar::pinned::PinnedApp;
use crate::top_bar::backdrop::apply_material_attributes;
use crate::top_bar::settings::{
    TopBarProviders, TASKBAR_MODE_RESERVE, TASKBAR_MODE_RESTORE, TASKBAR_MODE_TAKEOVER,
    THEME_AUTO,
};
use crate::top_bar::theme::resolve_theme;
use crate::top_bar::wallpaper::{light_theme_for_luminance, sample_top_wallpaper_luminance};
use crate::top_bar::{
    color, notify_callback, TopBar, TopBarCalendarFormats, TopBarTextFormats,
};
use crate::ui_animation_scheduler::{UiAnimationScheduler, UiAnimationSurface};
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TopBarAppSlot {
    Pinned(usize),
    Running(usize),
}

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

fn telemetry_config_from(providers: &TopBarProviders) -> TelemetryConfig {
    TelemetryConfig {
        cpu_enabled: providers.cpu.enabled,
        cpu_interval_ms: providers.cpu.interval_ms,
        memory_enabled: providers.memory.enabled,
        memory_interval_ms: providers.memory.interval_ms,
        gpu_enabled: providers.gpu.enabled,
        gpu_interval_ms: providers.gpu.interval_ms,
        network_enabled: providers.network.enabled,
        network_interval_ms: providers.network.interval_ms,
        volume_enabled: providers.volume.enabled,
        volume_interval_ms: providers.volume.interval_ms,
        battery_enabled: providers.battery.enabled,
        battery_interval_ms: providers.battery.interval_ms,
        ime_enabled: providers.ime.enabled,
        ime_interval_ms: providers.ime.interval_ms,
        media_enabled: providers.media.enabled,
        media_interval_ms: providers.media.interval_ms,
        clock_enabled: providers.clock.enabled,
        clock_interval_ms: providers.clock.interval_ms,
        active_window_enabled: providers.active_window.enabled,
        active_window_interval_ms: providers.active_window.interval_ms,
    }
}

impl DesktopApp {
    fn top_bar_load_icon_bitmap(&self, path: &str) -> Option<ID2D1Bitmap> {
        let wide = wide_z(path);
        let mut info = SHFILEINFOW::default();
        // SAFETY: path is NUL-terminated and `info` is writable.
        let _ = unsafe {
            SHGetFileInfoW(
                PCWSTR(wide.as_ptr()),
                FILE_FLAGS_AND_ATTRIBUTES(0),
                Some(&mut info),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON,
            )
        };
        let mut icon = None;
        if !info.hIcon.0.is_null() {
            let created = crate::utils::create_alpha_bitmap_from_icon(Some(info.hIcon), 32, 32)
                .and_then(|(hbitmap, _)| {
                    let bitmap = self.create_d2d_bitmap_from_hbitmap(hbitmap, false);
                    // SAFETY: the temporary alpha bitmap is owned here.
                    unsafe {
                        let _ = DeleteObject(hbitmap.into());
                    }
                    bitmap.and_then(|bitmap| {
                        windows::core::Interface::cast::<ID2D1Bitmap>(&bitmap).ok()
                    })
                });
            // SAFETY: icon returned by SHGetFileInfoW is owned here.
            unsafe {
                let _ = DestroyIcon(info.hIcon);
            }
            icon = created;
        }
        icon
    }

    fn top_bar_load_pinned_apps(&mut self) {
        let specs = crate::top_bar::pinned::load_pinned_shortcuts();
        let mut apps = Vec::with_capacity(specs.len());
        for (name, path) in specs {
            let target_path = crate::top_bar::pinned::resolve_shortcut_target(&path);
            // Load the icon from the resolved target executable so the
            // shortcut overlay arrow is not baked into the taskbar icon.
            let icon = self
                .top_bar_load_icon_bitmap(target_path.as_deref().unwrap_or(&path));
            apps.push(PinnedApp {
                name,
                path,
                target_path,
                icon,
            });
        }
        self.top_bar.pinned_apps = apps;
    }

    /// Ordered app-strip slots: running groups first (active group first),
    /// then pinned shortcuts that are not already running.
    fn top_bar_app_slots(&self) -> Vec<TopBarAppSlot> {
        let mut slots = Vec::new();
        for (index, _) in self.top_bar.task_groups.iter().enumerate() {
            slots.push(TopBarAppSlot::Running(index));
        }
        if self.top_bar.settings.show_pinned_apps {
            for (index, app) in self.top_bar.pinned_apps.iter().enumerate() {
                let running = app.target_path.as_ref().is_some_and(|target| {
                    self.top_bar
                        .task_groups
                        .iter()
                        .any(|group| group.exe_path.eq_ignore_ascii_case(target))
                });
                if !running {
                    slots.push(TopBarAppSlot::Pinned(index));
                }
            }
        }
        slots
    }

    fn top_bar_layout(&self) -> TopBarLayout {
        let slots = self.top_bar_app_slots();
        layout_top_bar(
            self.top_bar.bar_client_rect,
            self.top_bar.dpi,
            &self.top_bar.settings.item_order,
            !slots.is_empty(),
            slots.len(),
        )
    }

    /// Polls running windows, caches icons and invalidates when the task strip
    /// changed. Cheap enough for a 1 s cadence (EnumWindows only).
    fn top_bar_refresh_tasks(&mut self) {
        let exclude = [
            self.top_bar.hwnd,
            self.top_bar.calendar_hwnd,
            self.top_bar.volume_hwnd,
            self.top_bar.tray_hwnd,
            self.top_bar.network_hwnd,
        ];
        // SAFETY: plain process id query.
        let own_pid = unsafe { GetCurrentProcessId() };
        let groups = tasks::enumerate_task_windows(own_pid, &exclude);
        let signature = groups
            .iter()
            .map(|group| {
                format!(
                    "{}:{}:{}:{}",
                    group.key,
                    group.active,
                    group.minimized,
                    group.windows.len()
                )
            })
            .collect::<Vec<_>>()
            .join("|");
        let mut icon_missing = false;
        for group in &groups {
            if !self.top_bar.task_icons.contains_key(&group.key) {
                let icon = self.top_bar_load_icon_bitmap(&group.exe_path);
                self.top_bar
                    .task_icons
                    .insert(group.key.clone(), icon);
                icon_missing = true;
            }
        }
        let count_changed = groups.len() != self.top_bar.task_groups.len();
        self.top_bar.task_groups = groups;
        if signature != self.top_bar.last_task_signature || icon_missing {
            self.top_bar.last_task_signature = signature;
            if count_changed || icon_missing {
                self.refresh_top_bar_hit_rects();
            }
            // Slots can change even when the group count is stable (a pinned
            // app starts/stops), so always rebuild hit rects when dirty.
            self.refresh_top_bar_hit_rects();
            self.top_bar_invalidate();
        }
    }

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

    /// Window procedure for the clock calendar flyout.
    pub(crate) unsafe extern "system" fn top_bar_calendar_wnd_proc(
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
            return unsafe { app.handle_top_bar_calendar_message(hwnd, message, wparam, lparam) };
        }
        // SAFETY: default handling before the app pointer exists.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    fn top_bar_calendar_ensure_formats(&mut self) -> bool {
        let dpi = self.top_bar.calendar_dpi.max(96);
        if self.top_bar.calendar_formats.is_none() {
            self.top_bar.calendar_formats = self
                .dwrite_factory
                .as_ref()
                .and_then(|factory| TopBarCalendarFormats::create(factory, dpi));
        }
        self.top_bar.calendar_formats.is_some()
    }

    fn top_bar_calendar_ensure_surface(&mut self) -> bool {
        let hwnd = self.top_bar.calendar_hwnd;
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
        if self.top_bar.calendar_surface.is_some()
            && self.top_bar.calendar_surface_width == width
            && self.top_bar.calendar_surface_height == height
        {
            return true;
        }
        let Some(device) = self.dcomp_device.clone() else {
            return false;
        };
        if self.top_bar.calendar_target.is_none() {
            // SAFETY: creates the composition target for the calendar popup.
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
            self.top_bar.calendar_target = Some(target);
            self.top_bar.calendar_visual = Some(visual);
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
        let Some(visual) = self.top_bar.calendar_visual.as_ref() else {
            return false;
        };
        // SAFETY: binds the surface to the calendar visual.
        if unsafe { visual.SetContent(&surface) }.is_err() {
            return false;
        }
        self.top_bar.calendar_surface = Some(surface);
        self.top_bar.calendar_surface_width = width;
        self.top_bar.calendar_surface_height = height;
        // SAFETY: commits the live composition device.
        let _ = unsafe { self.commit_composition_frame() };
        true
    }

    fn render_top_bar_calendar_frame(&mut self) -> bool {
        if !self.top_bar_calendar_ensure_formats() {
            return false;
        }
        if !self.top_bar_calendar_ensure_surface() {
            return false;
        }
        let Some(surface) = self.top_bar.calendar_surface.clone() else {
            return false;
        };
        let width = self.top_bar.calendar_surface_width as i32;
        let height = self.top_bar.calendar_surface_height as i32;
        let dpi = self.top_bar.calendar_dpi.max(96);
        if self.top_bar.calendar_backdrop.is_available() {
            let blur = (self.top_bar.tokens.blur_radius * dpi as f32 / 96.0).clamp(8.0, 48.0);
            let frame = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            let backdrop = &mut self.top_bar.calendar_backdrop;
            backdrop.begin_frame(true);
            backdrop.add_panel(frame, 0.0, blur);
            backdrop.end_frame(true);
        }
        let mut update_offset = POINT::default();
        // SAFETY: draws into the live composition surface.
        let context: windows::Win32::Graphics::Direct2D::ID2D1DeviceContext =
            match unsafe { surface.BeginDraw(None, &mut update_offset) } {
                Ok(context) => context,
                Err(_) => return false,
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
            self.draw_top_bar_calendar_content(&target, width, height, dpi);
            // SAFETY: restores identity before ending the draw.
            unsafe {
                context.SetTransform(&Matrix3x2::identity());
            }
            Ok(())
        })();
        if result.is_err() {
            // SAFETY: always balance BeginDraw.
            let _ = unsafe { surface.EndDraw() };
            return false;
        }
        // SAFETY: ends the composition draw.
        if unsafe { surface.EndDraw() }.is_err() {
            return false;
        }
        // SAFETY: commits the composition frame.
        unsafe { self.commit_composition_frame() }.is_ok()
    }

    fn draw_top_bar_calendar_content(
        &self,
        target: &ID2D1RenderTarget,
        width: i32,
        height: i32,
        dpi: u32,
    ) {
        let tokens = self.top_bar.tokens;
        let transparent = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };
        let full = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let mut surface = tokens.surface_rgba;
        if self.top_bar.calendar_backdrop.is_available() {
            surface[3] = (surface[3] + 0.14).min(0.90);
        } else {
            let boost = if tokens.light { 0.34 } else { 0.24 };
            surface[3] = (surface[3] + boost).min(0.96);
        }
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            full,
            0.0,
            color(surface, 1.0),
            transparent,
            0.0,
        );
        // 1 px border around the flyout to separate it from windows below.
        let line = dip_to_px(1, dpi).max(1);
        let border = color(tokens.hover_stroke_rgba, 1.0);
        for rect in [
            RECT { left: 0, top: 0, right: width, bottom: line },
            RECT { left: 0, top: (height - line).max(0), right: width, bottom: height },
            RECT { left: 0, top: 0, right: line, bottom: height },
            RECT { left: (width - line).max(0), top: 0, right: width, bottom: height },
        ] {
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                rect,
                0.0,
                border,
                transparent,
                0.0,
            );
        }
        let layout = layout_calendar(width, height, dpi);
        let Some(formats) = self.top_bar.calendar_formats.as_ref() else {
            return;
        };
        let text = color(tokens.text_rgba, 1.0);
        let muted = color(tokens.muted_rgba, 1.0);
        self.draw_d2d_text_ellipsis(
            target,
            "‹",
            layout.prev_rect,
            Some(&formats.title),
            muted,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        );
        self.draw_d2d_text_ellipsis(
            target,
            "›",
            layout.next_rect,
            Some(&formats.title),
            muted,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        );
        let title = month_title(self.top_bar.calendar_year, self.top_bar.calendar_month);
        self.draw_d2d_text_ellipsis(
            target,
            &title,
            layout.title_rect,
            Some(&formats.title),
            text,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        );
        for (index, label) in WEEKDAY_LABELS.iter().enumerate() {
            self.draw_d2d_text_ellipsis(
                target,
                label,
                layout.weekday_rects[index],
                Some(&formats.weekday),
                muted,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
        }
        // SAFETY: GetLocalTime returns a value struct.
        let today = unsafe { GetLocalTime() };
        let cells = month_cells(self.top_bar.calendar_year, self.top_bar.calendar_month);
        for (index, day) in cells.iter().enumerate() {
            let Some(day) = *day else { continue };
            let rect = layout.cells[index];
            let is_today = self.top_bar.calendar_year == today.wYear as i32
                && self.top_bar.calendar_month == u32::from(today.wMonth)
                && day == u32::from(today.wDay);
            let column = index % 7;
            if is_today {
                let inset_x = dip_to_px(4, dpi);
                let inset_y = dip_to_px(3, dpi);
                let highlight = RECT {
                    left: rect.left + inset_x,
                    top: rect.top + inset_y,
                    right: (rect.right - inset_x).max(rect.left + inset_x + 1),
                    bottom: (rect.bottom - inset_y).max(rect.top + inset_y + 1),
                };
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    highlight,
                    dip_to_px(7, dpi) as f32,
                    color(tokens.accent_rgba, 1.0),
                    transparent,
                    0.0,
                );
            }
            let day_text = day.to_string();
            let day_color = if is_today {
                D2D1_COLOR_F {
                    r: 0.98,
                    g: 0.99,
                    b: 1.0,
                    a: 0.98,
                }
            } else if column >= 5 {
                muted
            } else {
                text
            };
            let format = if is_today {
                &formats.day_today
            } else {
                &formats.day
            };
            self.draw_d2d_text_ellipsis(
                target,
                &day_text,
                rect,
                Some(format),
                day_color,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
        }
    }

    fn top_bar_calendar_position(&mut self) -> bool {
        let hwnd = self.top_bar.calendar_hwnd;
        if !window_valid(hwnd) {
            return false;
        }
        let dpi = self.top_bar.dpi.max(96);
        let width = dip_to_px(CALENDAR_WIDTH_DIP, dpi);
        let height = dip_to_px(CALENDAR_HEIGHT_DIP, dpi);
        let bar_rect = self.top_bar.window_rect;
        let layout = self.top_bar_layout();
        let clock_right = layout
            .clock_rect
            .map(|rect| rect.right)
            .unwrap_or(self.top_bar.bar_client_rect.right - dip_to_px(12, self.top_bar.dpi));
        let mut anchor = POINT {
            x: clock_right,
            y: self.top_bar.bar_client_rect.bottom,
        };
        // SAFETY: converts client anchor to screen coordinates.
        let bar_hwnd = self.top_bar.hwnd;
        if window_valid(bar_hwnd) {
            let _ = unsafe { ClientToScreen(bar_hwnd, &mut anchor) };
        }
        let mut x = anchor.x - width;
        x = x.clamp(bar_rect.left + dip_to_px(4, dpi), (bar_rect.right - width - dip_to_px(4, dpi)).max(bar_rect.left));
        let y = bar_rect.bottom + dip_to_px(4, dpi);
        let rect = RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        };
        self.top_bar.calendar_rect = rect;
        let dpi_changed = self.top_bar.calendar_dpi != dpi;
        self.top_bar.calendar_dpi = dpi;
        if dpi_changed {
            self.top_bar.calendar_formats = None;
            self.top_bar.calendar_surface = None;
            self.top_bar.calendar_surface_width = 0;
            self.top_bar.calendar_surface_height = 0;
        }
        // SAFETY: positions the popup below the bar without activating it.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
        if self.top_bar.calendar_surface_width != width as u32
            || self.top_bar.calendar_surface_height != height as u32
        {
            self.top_bar.calendar_surface = None;
            self.top_bar.calendar_surface_width = 0;
            self.top_bar.calendar_surface_height = 0;
        }
        self.top_bar.calendar_backdrop.set_popup_topmost(true);
        self.top_bar.calendar_backdrop.reattach(hwnd);
        true
    }

    fn top_bar_calendar_toggle(&mut self) {
        if self.top_bar.calendar_visible {
            self.top_bar_calendar_hide();
            return;
        }
        let hwnd = self.top_bar.calendar_hwnd;
        if !window_valid(hwnd) {
            let class = wide_z(TOP_BAR_CALENDAR_CLASS_NAME);
            let title = wide_z("NeatPane Calendar");
            let ex_style = WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST
                | WS_EX_NOACTIVATE
                | WS_EX_NOREDIRECTIONBITMAP;
            // SAFETY: creates the calendar popup owned by this app.
            let created = unsafe {
                CreateWindowExW(
                    ex_style,
                    PCWSTR(class.as_ptr()),
                    PCWSTR(title.as_ptr()),
                    WS_POPUP,
                    0,
                    0,
                    dip_to_px(CALENDAR_WIDTH_DIP, self.top_bar.dpi),
                    dip_to_px(CALENDAR_HEIGHT_DIP, self.top_bar.dpi),
                    None,
                    None,
                    Some(self.instance),
                    Some(self as *const Self as *const core::ffi::c_void),
                )
            };
            let Ok(created_hwnd) = created else {
                write_diagnostic_log_entry(
                    "TopBar calendar CreateWindowExW failed",
                    DiagnosticLogLevel::Warning,
                );
                return;
            };
            self.top_bar.calendar_hwnd = created_hwnd;
            self.top_bar.calendar_dpi = self.top_bar.dpi;
            self.top_bar.calendar_formats = None;
            self.top_bar.calendar_surface = None;
            self.top_bar.calendar_target = None;
            self.top_bar.calendar_visual = None;
            self.top_bar.calendar_backdrop =
                crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor::new();
            let _ = self
                .top_bar
                .calendar_backdrop
                .initialize_popup(created_hwnd, true, true);
            apply_material_attributes(created_hwnd, self.top_bar.tokens.light);
        }
        // SAFETY: GetLocalTime returns a value struct.
        let today = unsafe { GetLocalTime() };
        self.top_bar.calendar_year = today.wYear as i32;
        self.top_bar.calendar_month = u32::from(today.wMonth);
        self.top_bar.calendar_visible = true;
        if !self.top_bar_calendar_position() {
            self.top_bar_calendar_hide();
            return;
        }
        let _ = self.render_top_bar_calendar_frame();
        self.top_bar.calendar_lbutton_was_down = true;
    }

    fn top_bar_calendar_hide(&mut self) {
        if !self.top_bar.calendar_visible
            && !window_valid(self.top_bar.calendar_hwnd)
        {
            return;
        }
        self.top_bar.calendar_visible = false;
        self.top_bar.calendar_lbutton_was_down = false;
        self.top_bar.calendar_backdrop.set_visible(false);
        let hwnd = self.top_bar.calendar_hwnd;
        if window_valid(hwnd) {
            // SAFETY: hides the popup without changing focus.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    fn top_bar_calendar_shutdown(&mut self) {
        self.top_bar.calendar_visible = false;
        self.top_bar.calendar_backdrop.reset();
        self.top_bar.calendar_target = None;
        self.top_bar.calendar_visual = None;
        self.top_bar.calendar_surface = None;
        self.top_bar.calendar_surface_width = 0;
        self.top_bar.calendar_surface_height = 0;
        self.top_bar.calendar_formats = None;
        self.top_bar.calendar_dpi = 0;
        self.top_bar.calendar_lbutton_was_down = false;
        let hwnd = self.top_bar.calendar_hwnd;
        self.top_bar.calendar_hwnd = HWND::default();
        if window_valid(hwnd) {
            // SAFETY: destroys the popup window owned by this app.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    fn top_bar_calendar_tick(&mut self) {
        if !self.top_bar.calendar_visible {
            self.top_bar.calendar_lbutton_was_down = false;
            return;
        }
        // SAFETY: plain async key/cursor queries.
        let down = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
        let was_down = self.top_bar.calendar_lbutton_was_down;
        if down && !was_down {
            let mut point = POINT::default();
            if unsafe { GetCursorPos(&mut point) }.is_ok() {
                let in_popup = point_in_rect(&self.top_bar.calendar_rect, point);
                let in_bar = point_in_rect(&self.top_bar.window_rect, point);
                if !in_popup && !in_bar {
                    self.top_bar_calendar_hide();
                }
            }
        }
        self.top_bar.calendar_lbutton_was_down = down;
    }

    fn top_bar_calendar_click(&mut self, point: POINT) {
        let width = self.top_bar.calendar_surface_width.max(1) as i32;
        let height = self.top_bar.calendar_surface_height.max(1) as i32;
        let dpi = self.top_bar.calendar_dpi.max(96);
        let layout = layout_calendar(width, height, dpi);
        let mut changed = false;
        if point_in_rect(&layout.prev_rect, point) {
            let (year, month) = prev_month(self.top_bar.calendar_year, self.top_bar.calendar_month);
            self.top_bar.calendar_year = year;
            self.top_bar.calendar_month = month;
            changed = true;
        } else if point_in_rect(&layout.next_rect, point) {
            let (year, month) = next_month(self.top_bar.calendar_year, self.top_bar.calendar_month);
            self.top_bar.calendar_year = year;
            self.top_bar.calendar_month = month;
            changed = true;
        } else if point_in_rect(&layout.title_rect, point) {
            let today = unsafe { GetLocalTime() };
            self.top_bar.calendar_year = today.wYear as i32;
            self.top_bar.calendar_month = u32::from(today.wMonth);
            changed = true;
        }
        if changed {
            let _ = self.render_top_bar_calendar_frame();
        }
    }

    unsafe fn handle_top_bar_calendar_message(
        &mut self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_NCHITTEST => LRESULT(HTCLIENT as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                // SAFETY: standard paint cycle; composition surface draws the content.
                unsafe {
                    let _ = BeginPaint(hwnd, &mut paint);
                    let _ = EndPaint(hwnd, &paint);
                }
                if self.top_bar.calendar_visible {
                    let _ = self.render_top_bar_calendar_frame();
                }
                LRESULT(0)
            }
            WM_LBUTTONUP | WM_LBUTTONDOWN => {
                if message == WM_LBUTTONUP {
                    let point = client_point_from_lparam(lparam);
                    self.top_bar_calendar_click(point);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                if self.top_bar.calendar_hwnd == hwnd {
                    self.top_bar.calendar_hwnd = HWND::default();
                    self.top_bar.calendar_visible = false;
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }

    /// Window procedure for the volume flyout.
    pub(crate) unsafe extern "system" fn top_bar_volume_wnd_proc(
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
            return unsafe { app.handle_top_bar_volume_message(hwnd, message, wparam, lparam) };
        }
        // SAFETY: default handling before the app pointer exists.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    fn top_bar_volume_ensure_surface(&mut self) -> bool {
        let hwnd = self.top_bar.volume_hwnd;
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
        if self.top_bar.volume_surface.is_some()
            && self.top_bar.volume_surface_width == width
            && self.top_bar.volume_surface_height == height
        {
            return true;
        }
        let Some(device) = self.dcomp_device.clone() else {
            return false;
        };
        if self.top_bar.volume_target.is_none() {
            // SAFETY: creates the composition target for the volume flyout.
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
            self.top_bar.volume_target = Some(target);
            self.top_bar.volume_visual = Some(visual);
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
        let Some(visual) = self.top_bar.volume_visual.as_ref() else {
            return false;
        };
        // SAFETY: binds the surface to the volume visual.
        if unsafe { visual.SetContent(&surface) }.is_err() {
            return false;
        }
        self.top_bar.volume_surface = Some(surface);
        self.top_bar.volume_surface_width = width;
        self.top_bar.volume_surface_height = height;
        // SAFETY: commits the live composition device.
        let _ = unsafe { self.commit_composition_frame() };
        true
    }

    fn render_top_bar_volume_frame(&mut self) -> bool {
        let _ = self.ensure_top_bar_formats();
        if !self.top_bar_volume_ensure_surface() {
            return false;
        }
        let Some(surface) = self.top_bar.volume_surface.clone() else {
            return false;
        };
        let width = self.top_bar.volume_surface_width as i32;
        let height = self.top_bar.volume_surface_height as i32;
        let dpi = self.top_bar.volume_dpi.max(96);
        if self.top_bar.volume_backdrop.is_available() {
            let blur = (self.top_bar.tokens.blur_radius * dpi as f32 / 96.0).clamp(8.0, 48.0);
            let frame = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            let backdrop = &mut self.top_bar.volume_backdrop;
            backdrop.begin_frame(true);
            backdrop.add_panel(frame, dip_to_px(8, dpi) as f32, blur);
            backdrop.end_frame(true);
        }
        let mut update_offset = POINT::default();
        // SAFETY: draws into the live composition surface.
        let context: windows::Win32::Graphics::Direct2D::ID2D1DeviceContext =
            match unsafe { surface.BeginDraw(None, &mut update_offset) } {
                Ok(context) => context,
                Err(_) => return false,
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
            self.draw_top_bar_volume_content(&target, width, height, dpi);
            // SAFETY: restores identity before ending the draw.
            unsafe {
                context.SetTransform(&Matrix3x2::identity());
            }
            Ok(())
        })();
        if result.is_err() {
            // SAFETY: always balance BeginDraw.
            let _ = unsafe { surface.EndDraw() };
            return false;
        }
        // SAFETY: ends the composition draw.
        if unsafe { surface.EndDraw() }.is_err() {
            return false;
        }
        // SAFETY: commits the composition frame.
        unsafe { self.commit_composition_frame() }.is_ok()
    }

    fn draw_top_bar_volume_content(
        &self,
        target: &ID2D1RenderTarget,
        width: i32,
        height: i32,
        dpi: u32,
    ) {
        let tokens = self.top_bar.tokens;
        let transparent = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };
        let full = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let mut surface = tokens.surface_rgba;
        if self.top_bar.volume_backdrop.is_available() {
            surface[3] = (surface[3] + 0.16).min(0.92);
        } else {
            let boost = if tokens.light { 0.34 } else { 0.24 };
            surface[3] = (surface[3] + boost).min(0.96);
        }
        let radius = dip_to_px(8, dpi) as f32;
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            full,
            radius,
            color(surface, 1.0),
            color(tokens.divider_rgba, 1.0),
            1.0,
        );
        let layout = layout_volume(
            width,
            height,
            dpi,
            self.top_bar.volume_display.volume,
            self.top_bar.volume_display.muted,
        );
        let Some(formats) = self.top_bar.formats.as_ref() else {
            return;
        };
        let text_color = color(tokens.text_rgba, 1.0);
        let muted_color = color(tokens.muted_rgba, 1.0);
        let glyph = if self.top_bar.volume_display.muted {
            "\u{E74F}"
        } else {
            "\u{E767}"
        };
        self.draw_d2d_text_ellipsis(
            target,
            glyph,
            layout.mute_rect,
            Some(&formats.glyph),
            if self.top_bar.volume_display.muted {
                muted_color
            } else {
                text_color
            },
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        );
        let track_radius = (layout.track_rect.bottom - layout.track_rect.top) as f32 / 2.0;
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            layout.track_rect,
            track_radius,
            color(tokens.muted_rgba, 0.22),
            transparent,
            0.0,
        );
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            layout.fill_rect,
            track_radius,
            color(tokens.accent_rgba, 0.92),
            transparent,
            0.0,
        );
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            layout.knob_rect,
            (layout.knob_rect.right - layout.knob_rect.left) as f32 / 2.0,
            color(tokens.text_rgba, 1.0),
            color(tokens.surface_rgba, 0.9),
            1.0,
        );
        let percent = format!(
            "{}%",
            (self.top_bar.volume_display.volume * 100.0).round() as i32
        );
        self.draw_d2d_text_ellipsis(
            target,
            &percent,
            layout.value_rect,
            Some(&formats.value),
            if self.top_bar.volume_display.muted {
                muted_color
            } else {
                text_color
            },
            DWRITE_TEXT_ALIGNMENT_TRAILING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        );
    }

    fn top_bar_volume_position(&mut self) -> bool {
        let hwnd = self.top_bar.volume_hwnd;
        if !window_valid(hwnd) {
            return false;
        }
        let dpi = self.top_bar.dpi.max(96);
        let width = dip_to_px(VOLUME_WIDTH_DIP, dpi);
        let height = dip_to_px(VOLUME_HEIGHT_DIP, dpi);
        let layout = self.top_bar_layout();
        let anchor = layout
            .system_icons
            .iter()
            .find(|icon| icon.kind == SystemIconKind::Volume)
            .map(|icon| icon.rect)
            .unwrap_or(RECT {
                left: self.top_bar.bar_client_rect.right - dip_to_px(120, dpi),
                top: 0,
                right: self.top_bar.bar_client_rect.right - dip_to_px(80, dpi),
                bottom: 0,
            });
        let mut bar_point = POINT {
            x: anchor.right,
            y: self.top_bar.bar_client_rect.bottom,
        };
        // SAFETY: converts client anchor to screen coordinates.
        let bar_hwnd = self.top_bar.hwnd;
        if window_valid(bar_hwnd) {
            let _ = unsafe { ClientToScreen(bar_hwnd, &mut bar_point) };
        }
        let bar_rect = self.top_bar.window_rect;
        let mut x = bar_point.x - width;
        x = x.clamp(
            bar_rect.left + dip_to_px(4, dpi),
            (bar_rect.right - width - dip_to_px(4, dpi)).max(bar_rect.left),
        );
        let y = bar_rect.bottom + dip_to_px(4, dpi);
        let rect = RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        };
        self.top_bar.volume_rect = rect;
        let dpi_changed = self.top_bar.volume_dpi != dpi;
        self.top_bar.volume_dpi = dpi;
        if dpi_changed {
            self.top_bar.volume_surface = None;
            self.top_bar.volume_surface_width = 0;
            self.top_bar.volume_surface_height = 0;
        }
        // SAFETY: positions the popup below the bar without activating it.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
        if self.top_bar.volume_surface_width != width as u32
            || self.top_bar.volume_surface_height != height as u32
        {
            self.top_bar.volume_surface = None;
            self.top_bar.volume_surface_width = 0;
            self.top_bar.volume_surface_height = 0;
        }
        self.top_bar.volume_backdrop.set_popup_topmost(true);
        self.top_bar.volume_backdrop.reattach(hwnd);
        true
    }

    fn top_bar_volume_toggle(&mut self) {
        if self.top_bar.volume_visible {
            self.top_bar_volume_hide();
            return;
        }
        let hwnd = self.top_bar.volume_hwnd;
        if !window_valid(hwnd) {
            let class = wide_z(TOP_BAR_VOLUME_CLASS_NAME);
            let title = wide_z("NeatPane Volume");
            // The volume flyout is activatable so mouse-wheel adjustment works
            // immediately after opening, like the native volume flyout.
            let ex_style = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP;
            // SAFETY: creates the volume flyout owned by this app.
            let created = unsafe {
                CreateWindowExW(
                    ex_style,
                    PCWSTR(class.as_ptr()),
                    PCWSTR(title.as_ptr()),
                    WS_POPUP,
                    0,
                    0,
                    dip_to_px(VOLUME_WIDTH_DIP, self.top_bar.dpi),
                    dip_to_px(VOLUME_HEIGHT_DIP, self.top_bar.dpi),
                    None,
                    None,
                    Some(self.instance),
                    Some(self as *const Self as *const core::ffi::c_void),
                )
            };
            let Ok(created_hwnd) = created else {
                write_diagnostic_log_entry(
                    "TopBar volume CreateWindowExW failed",
                    DiagnosticLogLevel::Warning,
                );
                return;
            };
            self.top_bar.volume_hwnd = created_hwnd;
            self.top_bar.volume_dpi = self.top_bar.dpi;
            self.top_bar.volume_surface = None;
            self.top_bar.volume_target = None;
            self.top_bar.volume_visual = None;
            self.top_bar.volume_backdrop =
                crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor::new();
            let _ = self
                .top_bar
                .volume_backdrop
                .initialize_popup(created_hwnd, true, true);
            apply_material_attributes(created_hwnd, self.top_bar.tokens.light);
        }
        self.top_bar.volume_display =
            crate::telemetry::providers::volume::read_default_volume().unwrap_or_else(|_| {
                self.top_bar
                    .hub
                    .as_ref()
                    .map(TelemetryHub::snapshot)
                    .and_then(|snapshot| snapshot.volume)
                    .unwrap_or_default()
            });
        self.top_bar.volume_visible = true;
        if !self.top_bar_volume_position() {
            self.top_bar_volume_hide();
            return;
        }
        let _ = self.render_top_bar_volume_frame();
        // SAFETY: focuses the flyout so WM_MOUSEWHEEL reaches the slider.
        let volume_hwnd = self.top_bar.volume_hwnd;
        if window_valid(volume_hwnd) {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(volume_hwnd);
            }
        }
        self.top_bar.volume_lbutton_was_down = true;
    }

    fn top_bar_volume_hide(&mut self) {
        if !self.top_bar.volume_visible && !window_valid(self.top_bar.volume_hwnd) {
            return;
        }
        self.top_bar.volume_visible = false;
        self.top_bar.volume_dragging = false;
        self.top_bar.volume_lbutton_was_down = false;
        self.top_bar.volume_backdrop.set_visible(false);
        let hwnd = self.top_bar.volume_hwnd;
        if window_valid(hwnd) {
            // SAFETY: hides the popup without changing focus.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    fn top_bar_volume_shutdown(&mut self) {
        self.top_bar.volume_visible = false;
        self.top_bar.volume_dragging = false;
        self.top_bar.volume_backdrop.reset();
        self.top_bar.volume_target = None;
        self.top_bar.volume_visual = None;
        self.top_bar.volume_surface = None;
        self.top_bar.volume_surface_width = 0;
        self.top_bar.volume_surface_height = 0;
        self.top_bar.volume_dpi = 0;
        self.top_bar.volume_lbutton_was_down = false;
        let hwnd = self.top_bar.volume_hwnd;
        self.top_bar.volume_hwnd = HWND::default();
        if window_valid(hwnd) {
            // SAFETY: destroys the popup window owned by this app.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    fn top_bar_volume_tick(&mut self) {
        if !self.top_bar.volume_visible {
            self.top_bar.volume_lbutton_was_down = false;
            return;
        }
        // SAFETY: plain async key/cursor queries.
        let down = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
        let was_down = self.top_bar.volume_lbutton_was_down;
        if down && !was_down {
            let mut point = POINT::default();
            if unsafe { GetCursorPos(&mut point) }.is_ok() {
                let in_popup = point_in_rect(&self.top_bar.volume_rect, point);
                let in_bar = point_in_rect(&self.top_bar.window_rect, point);
                if !in_popup && !in_bar {
                    self.top_bar_volume_hide();
                }
            }
        }
        self.top_bar.volume_lbutton_was_down = down;
    }

    fn top_bar_apply_volume(&mut self, volume: f32, muted: bool) {
        let volume = volume.clamp(0.0, 1.0);
        let result = if muted {
            crate::telemetry::providers::volume::set_default_mute(true)
        } else {
            crate::telemetry::providers::volume::set_default_volume(volume)
        };
        if let Err(error) = result {
            write_diagnostic_log_entry(
                &format!("TopBar volume update failed: {error}"),
                DiagnosticLogLevel::Warning,
            );
        }
        self.top_bar.volume_display =
            crate::telemetry::providers::volume::VolumeSample { volume, muted };
        // SAFETY: plain tick-count query.
        self.top_bar.volume_ui_until_ms = unsafe { GetTickCount64() } + 1500;
        self.top_bar.last_signature.clear();
        if self.top_bar.volume_visible {
            let _ = self.render_top_bar_volume_frame();
        }
        self.top_bar_invalidate();
    }

    fn top_bar_volume_toggle_mute(&mut self) {
        let muted = !self.top_bar.volume_display.muted;
        let volume = if self.top_bar.volume_display.volume <= 0.0 {
            0.5
        } else {
            self.top_bar.volume_display.volume
        };
        self.top_bar_apply_volume(volume, muted);
    }

    fn top_bar_volume_apply_point(&mut self, point: POINT) {
        let width = self.top_bar.volume_surface_width.max(1) as i32;
        let height = self.top_bar.volume_surface_height.max(1) as i32;
        let dpi = self.top_bar.volume_dpi.max(96);
        let layout = layout_volume(
            width,
            height,
            dpi,
            self.top_bar.volume_display.volume,
            self.top_bar.volume_display.muted,
        );
        let volume = volume_from_track_x(layout.track_rect, point.x);
        self.top_bar_apply_volume(volume, false);
    }

    fn top_bar_volume_click(&mut self, point: POINT) {
        let width = self.top_bar.volume_surface_width.max(1) as i32;
        let height = self.top_bar.volume_surface_height.max(1) as i32;
        let dpi = self.top_bar.volume_dpi.max(96);
        let layout = layout_volume(
            width,
            height,
            dpi,
            self.top_bar.volume_display.volume,
            self.top_bar.volume_display.muted,
        );
        if point_in_rect(&layout.mute_rect, point) {
            self.top_bar_volume_toggle_mute();
        } else if point_in_rect(&layout.track_rect, point)
            || point_in_rect(&layout.knob_rect, point)
        {
            self.top_bar_volume_apply_point(point);
        }
    }

    unsafe fn handle_top_bar_volume_message(
        &mut self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            WM_NCHITTEST => LRESULT(HTCLIENT as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                // SAFETY: standard paint cycle; composition surface draws the content.
                unsafe {
                    let _ = BeginPaint(hwnd, &mut paint);
                    let _ = EndPaint(hwnd, &paint);
                }
                if self.top_bar.volume_visible {
                    let _ = self.render_top_bar_volume_frame();
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let point = client_point_from_lparam(lparam);
                let width = self.top_bar.volume_surface_width.max(1) as i32;
                let height = self.top_bar.volume_surface_height.max(1) as i32;
                let dpi = self.top_bar.volume_dpi.max(96);
                let layout = layout_volume(
                    width,
                    height,
                    dpi,
                    self.top_bar.volume_display.volume,
                    self.top_bar.volume_display.muted,
                );
                if point_in_rect(&layout.track_rect, point)
                    || point_in_rect(&layout.knob_rect, point)
                {
                    self.top_bar.volume_dragging = true;
                    // SAFETY: captures mouse input while dragging the slider.
                    unsafe {
                        let _ = SetCapture(hwnd);
                    }
                    self.top_bar_volume_apply_point(point);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                if self.top_bar.volume_dragging {
                    self.top_bar_volume_apply_point(client_point_from_lparam(lparam));
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let point = client_point_from_lparam(lparam);
                if self.top_bar.volume_dragging {
                    self.top_bar.volume_dragging = false;
                    // SAFETY: releases the capture taken on button down.
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    self.top_bar_volume_apply_point(point);
                } else {
                    self.top_bar_volume_click(point);
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let volume = stepped_volume(self.top_bar.volume_display.volume, delta);
                self.top_bar_apply_volume(volume, false);
                LRESULT(0)
            }
            WM_DESTROY => {
                if self.top_bar.volume_hwnd == hwnd {
                    self.top_bar.volume_hwnd = HWND::default();
                    self.top_bar.volume_visible = false;
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }

    /// Window procedure for the tray dropdown panel.
    pub(crate) unsafe extern "system" fn top_bar_tray_wnd_proc(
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
            return unsafe { app.handle_top_bar_tray_message(hwnd, message, wparam, lparam) };
        }
        // SAFETY: default handling before the app pointer exists.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    fn top_bar_tray_ensure_surface(&mut self) -> bool {
        let hwnd = self.top_bar.tray_hwnd;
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
        if self.top_bar.tray_surface.is_some()
            && self.top_bar.tray_surface_width == width
            && self.top_bar.tray_surface_height == height
        {
            return true;
        }
        let Some(device) = self.dcomp_device.clone() else {
            return false;
        };
        if self.top_bar.tray_target.is_none() {
            // SAFETY: creates the composition target for the tray dropdown.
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
            self.top_bar.tray_target = Some(target);
            self.top_bar.tray_visual = Some(visual);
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
        let Some(visual) = self.top_bar.tray_visual.as_ref() else {
            return false;
        };
        // SAFETY: binds the surface to the tray visual.
        if unsafe { visual.SetContent(&surface) }.is_err() {
            return false;
        }
        self.top_bar.tray_surface = Some(surface);
        self.top_bar.tray_surface_width = width;
        self.top_bar.tray_surface_height = height;
        // SAFETY: commits the live composition device.
        let _ = unsafe { self.commit_composition_frame() };
        true
    }

    fn render_top_bar_tray_frame(&mut self) -> bool {
        let _ = self.ensure_top_bar_formats();
        if !self.top_bar_tray_ensure_surface() {
            return false;
        }
        let Some(surface) = self.top_bar.tray_surface.clone() else {
            return false;
        };
        let width = self.top_bar.tray_surface_width as i32;
        let height = self.top_bar.tray_surface_height as i32;
        let dpi = self.top_bar.tray_dpi.max(96);
        if self.top_bar.tray_backdrop.is_available() {
            let blur = (self.top_bar.tokens.blur_radius * dpi as f32 / 96.0).clamp(8.0, 48.0);
            let frame = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            let backdrop = &mut self.top_bar.tray_backdrop;
            backdrop.begin_frame(true);
            backdrop.add_panel(frame, dip_to_px(8, dpi) as f32, blur);
            backdrop.end_frame(true);
        }
        let mut update_offset = POINT::default();
        // SAFETY: draws into the live composition surface.
        let context: windows::Win32::Graphics::Direct2D::ID2D1DeviceContext =
            match unsafe { surface.BeginDraw(None, &mut update_offset) } {
                Ok(context) => context,
                Err(_) => return false,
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
            self.draw_top_bar_tray_content(&target, width, height, dpi);
            // SAFETY: restores identity before ending the draw.
            unsafe {
                context.SetTransform(&Matrix3x2::identity());
            }
            Ok(())
        })();
        if result.is_err() {
            // SAFETY: always balance BeginDraw.
            let _ = unsafe { surface.EndDraw() };
            return false;
        }
        // SAFETY: ends the composition draw.
        if unsafe { surface.EndDraw() }.is_err() {
            return false;
        }
        // SAFETY: commits the composition frame.
        unsafe { self.commit_composition_frame() }.is_ok()
    }

    fn draw_top_bar_tray_content(
        &self,
        target: &ID2D1RenderTarget,
        width: i32,
        height: i32,
        dpi: u32,
    ) {
        let tokens = self.top_bar.tokens;
        let transparent = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };
        let full = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let mut surface = tokens.surface_rgba;
        if self.top_bar.tray_backdrop.is_available() {
            surface[3] = (surface[3] + 0.16).min(0.92);
        } else {
            let boost = if tokens.light { 0.34 } else { 0.24 };
            surface[3] = (surface[3] + boost).min(0.96);
        }
        let radius = dip_to_px(8, dpi) as f32;
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            full,
            radius,
            color(surface, 1.0),
            color(tokens.divider_rgba, 1.0),
            1.0,
        );
        let Some(formats) = self.top_bar.formats.as_ref() else {
            return;
        };
        let tiles = crate::top_bar::tray::layout_tray_tiles(
            width,
            height,
            dpi,
            self.top_bar.tray_items.len(),
        );
        let icon_size = dip_to_px(24, dpi).max(8);
        let icon_pad = dip_to_px(6, dpi);
        let label_gap = dip_to_px(3, dpi);
        let text_color = color(tokens.text_rgba, 0.92);
        let glyph_color = color(tokens.muted_rgba, 0.9);
        for (index, tile) in tiles.iter().enumerate() {
            let Some(item) = self.top_bar.tray_items.get(index) else {
                continue;
            };
            if self.top_bar.tray_hover == Some(index) {
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    *tile,
                    dip_to_px(6, dpi) as f32,
                    color(tokens.hover_tint_rgba, 1.0),
                    transparent,
                    0.0,
                );
            }
            let left = tile.left + (tile.right - tile.left - icon_size) / 2;
            let top = tile.top + icon_pad;
            let icon_rect = RECT {
                left,
                top,
                right: left + icon_size,
                bottom: top + icon_size,
            };
            if let Some(bitmap) = item.icon.as_ref() {
                let dest = D2D_RECT_F {
                    left: icon_rect.left as f32,
                    top: icon_rect.top as f32,
                    right: icon_rect.right as f32,
                    bottom: icon_rect.bottom as f32,
                };
                // SAFETY: bitmap belongs to the active D2D device context.
                unsafe {
                    let _ = target.DrawBitmap(
                        bitmap,
                        Some(&dest),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                }
            } else {
                // Neutral system-tray glyph: never a guessed letter monogram.
                self.draw_d2d_text_ellipsis(
                    target,
                    "\u{E71D}",
                    icon_rect,
                    Some(&formats.glyph),
                    glyph_color,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    false,
                );
            }
            let label = crate::top_bar::tray::tray_display_label(&item.name);
            let label_rect = RECT {
                left: tile.left + dip_to_px(2, dpi),
                top: icon_rect.bottom + label_gap,
                right: tile.right - dip_to_px(2, dpi),
                bottom: tile.bottom - dip_to_px(2, dpi),
            };
            self.draw_d2d_text_ellipsis(
                target,
                &label,
                label_rect,
                Some(&formats.label),
                text_color,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
        }
    }

    fn top_bar_tray_position(&mut self) -> bool {
        let hwnd = self.top_bar.tray_hwnd;
        if !window_valid(hwnd) {
            return false;
        }
        let dpi = self.top_bar.dpi.max(96);
        let (width, height) =
            crate::top_bar::tray::tray_panel_size_px(self.top_bar.tray_items.len(), dpi);
        let layout = self.top_bar_layout();
        let anchor = layout
            .system_icons
            .iter()
            .find(|icon| icon.kind == SystemIconKind::Tray)
            .map(|icon| icon.rect)
            .unwrap_or(RECT {
                left: self.top_bar.bar_client_rect.right - dip_to_px(120, dpi),
                top: 0,
                right: self.top_bar.bar_client_rect.right - dip_to_px(80, dpi),
                bottom: 0,
            });
        let mut bar_point = POINT {
            x: anchor.right,
            y: self.top_bar.bar_client_rect.bottom,
        };
        // SAFETY: converts client anchor to screen coordinates.
        let bar_hwnd = self.top_bar.hwnd;
        if window_valid(bar_hwnd) {
            let _ = unsafe { ClientToScreen(bar_hwnd, &mut bar_point) };
        }
        let bar_rect = self.top_bar.window_rect;
        let mut x = bar_point.x - width + dip_to_px(10, dpi);
        x = x.clamp(
            bar_rect.left + dip_to_px(4, dpi),
            (bar_rect.right - width - dip_to_px(4, dpi)).max(bar_rect.left),
        );
        let y = bar_rect.bottom + dip_to_px(4, dpi);
        let rect = RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        };
        self.top_bar.tray_rect = rect;
        let dpi_changed = self.top_bar.tray_dpi != dpi;
        self.top_bar.tray_dpi = dpi;
        if dpi_changed {
            self.top_bar.tray_surface = None;
            self.top_bar.tray_surface_width = 0;
            self.top_bar.tray_surface_height = 0;
        }
        // SAFETY: positions the dropdown below the bar without activating it.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
        if self.top_bar.tray_surface_width != width as u32
            || self.top_bar.tray_surface_height != height as u32
        {
            self.top_bar.tray_surface = None;
            self.top_bar.tray_surface_width = 0;
            self.top_bar.tray_surface_height = 0;
        }
        self.top_bar.tray_backdrop.set_popup_topmost(true);
        self.top_bar.tray_backdrop.reattach(hwnd);
        true
    }

    fn top_bar_tray_toggle(&mut self) {
        if self.top_bar.tray_visible {
            self.top_bar_tray_hide();
            return;
        }
        // SAFETY: plain tick-count query.
        let now = unsafe { GetTickCount64() };
        let stale = self.top_bar.tray_items.is_empty()
            || now.saturating_sub(self.top_bar.tray_last_refresh_ms) > 30_000;
        if stale && !self.top_bar_refresh_tray_items() {
            return;
        }
        let hwnd = self.top_bar.tray_hwnd;
        if !window_valid(hwnd) {
            let class = wide_z(TOP_BAR_TRAY_CLASS_NAME);
            let title = wide_z("NeatPane Tray");
            let ex_style = WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST
                | WS_EX_NOREDIRECTIONBITMAP
                | WS_EX_NOACTIVATE;
            let dpi = self.top_bar.dpi.max(96);
            let (width, height) =
                crate::top_bar::tray::tray_panel_size_px(self.top_bar.tray_items.len(), dpi);
            // SAFETY: creates the tray dropdown window owned by this app.
            let created = unsafe {
                CreateWindowExW(
                    ex_style,
                    PCWSTR(class.as_ptr()),
                    PCWSTR(title.as_ptr()),
                    WS_POPUP,
                    0,
                    0,
                    width,
                    height,
                    None,
                    None,
                    Some(self.instance),
                    Some(self as *const Self as *const core::ffi::c_void),
                )
            };
            let Ok(created_hwnd) = created else {
                write_diagnostic_log_entry(
                    "TopBar tray CreateWindowExW failed",
                    DiagnosticLogLevel::Warning,
                );
                return;
            };
            self.top_bar.tray_hwnd = created_hwnd;
            self.top_bar.tray_dpi = dpi;
            self.top_bar.tray_surface = None;
            self.top_bar.tray_target = None;
            self.top_bar.tray_visual = None;
            self.top_bar.tray_backdrop =
                crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor::new();
            let _ = self
                .top_bar
                .tray_backdrop
                .initialize_popup(created_hwnd, true, true);
            apply_material_attributes(created_hwnd, self.top_bar.tokens.light);
        }
        self.top_bar_calendar_hide();
        self.top_bar_volume_hide();
        self.top_bar.tray_visible = true;
        self.top_bar.tray_hover = None;
        if !self.top_bar_tray_position() {
            self.top_bar_tray_hide();
            return;
        }
        let _ = self.render_top_bar_tray_frame();
        self.top_bar.tray_lbutton_was_down = true;
        write_diagnostic_log_entry(
            &format!(
                "TopBar tray opened items={} rect={:?}",
                self.top_bar.tray_items.len(),
                self.top_bar.tray_rect
            ),
            DiagnosticLogLevel::Info,
        );
    }

    fn top_bar_tray_hide(&mut self) {
        if !self.top_bar.tray_visible && !window_valid(self.top_bar.tray_hwnd) {
            return;
        }
        self.top_bar.tray_visible = false;
        self.top_bar.tray_hover = None;
        self.top_bar.tray_lbutton_was_down = false;
        self.top_bar.tray_backdrop.set_visible(false);
        let hwnd = self.top_bar.tray_hwnd;
        if window_valid(hwnd) {
            // SAFETY: hides the dropdown without changing focus.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    fn top_bar_tray_shutdown(&mut self) {
        self.top_bar.tray_visible = false;
        self.top_bar.tray_hover = None;
        self.top_bar.tray_backdrop.reset();
        self.top_bar.tray_target = None;
        self.top_bar.tray_visual = None;
        self.top_bar.tray_surface = None;
        self.top_bar.tray_surface_width = 0;
        self.top_bar.tray_surface_height = 0;
        self.top_bar.tray_dpi = 0;
        self.top_bar.tray_lbutton_was_down = false;
        let hwnd = self.top_bar.tray_hwnd;
        self.top_bar.tray_hwnd = HWND::default();
        if window_valid(hwnd) {
            // SAFETY: destroys the popup window owned by this app.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    fn top_bar_tray_tick(&mut self) {
        if !self.top_bar.tray_visible {
            self.top_bar.tray_lbutton_was_down = false;
            return;
        }
        // SAFETY: plain async key/cursor queries.
        let down = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
        let was_down = self.top_bar.tray_lbutton_was_down;
        if down && !was_down {
            let mut point = POINT::default();
            if unsafe { GetCursorPos(&mut point) }.is_ok() {
                let in_popup = point_in_rect(&self.top_bar.tray_rect, point);
                let in_bar = point_in_rect(&self.top_bar.window_rect, point);
                if !in_popup && !in_bar {
                    self.top_bar_tray_hide();
                }
            }
        }
        self.top_bar.tray_lbutton_was_down = down;
    }

    fn top_bar_tray_click(&mut self, point: POINT) {
        let width = self.top_bar.tray_surface_width.max(1) as i32;
        let height = self.top_bar.tray_surface_height.max(1) as i32;
        let dpi = self.top_bar.tray_dpi.max(96);
        let tiles = crate::top_bar::tray::layout_tray_tiles(
            width,
            height,
            dpi,
            self.top_bar.tray_items.len(),
        );
        let Some(index) = tiles.iter().position(|tile| point_in_rect(tile, point)) else {
            return;
        };
        self.top_bar_tray_hide();
        let Some((name, element)) = self
            .top_bar
            .tray_items
            .get(index)
            .map(|item| (item.name.clone(), item.element.clone()))
        else {
            return;
        };
        let mut invoked = crate::top_bar::tray::invoke_element(&element).is_ok();
        if !invoked {
            if let Ok(fresh) = crate::top_bar::tray::enumerate_tray_items() {
                if let Some(item) = fresh.iter().find(|item| item.name == name) {
                    invoked = crate::top_bar::tray::invoke_element(&item.element).is_ok();
                }
            }
        }
        if !invoked {
            write_diagnostic_log_entry("TopBar tray invoke failed", DiagnosticLogLevel::Warning);
        }
    }

    unsafe fn handle_top_bar_tray_message(
        &mut self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_NCHITTEST => LRESULT(HTCLIENT as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                // SAFETY: standard paint cycle; composition surface draws the content.
                unsafe {
                    let _ = BeginPaint(hwnd, &mut paint);
                    let _ = EndPaint(hwnd, &paint);
                }
                if self.top_bar.tray_visible {
                    let _ = self.render_top_bar_tray_frame();
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                if self.top_bar.tray_visible {
                    let mut tracking = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: registers a leave notification for the dropdown.
                    unsafe {
                        let _ = TrackMouseEvent(&mut tracking);
                    }
                    let point = client_point_from_lparam(lparam);
                    let width = self.top_bar.tray_surface_width.max(1) as i32;
                    let height = self.top_bar.tray_surface_height.max(1) as i32;
                    let dpi = self.top_bar.tray_dpi.max(96);
                    let tiles = crate::top_bar::tray::layout_tray_tiles(
                        width,
                        height,
                        dpi,
                        self.top_bar.tray_items.len(),
                    );
                    let hovered = tiles.iter().position(|tile| point_in_rect(tile, point));
                    if hovered != self.top_bar.tray_hover {
                        self.top_bar.tray_hover = hovered;
                        let _ = self.render_top_bar_tray_frame();
                    }
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                if self.top_bar.tray_hover.take().is_some() && self.top_bar.tray_visible {
                    let _ = self.render_top_bar_tray_frame();
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let point = client_point_from_lparam(lparam);
                self.top_bar_tray_click(point);
                LRESULT(0)
            }
            WM_DESTROY => {
                if self.top_bar.tray_hwnd == hwnd {
                    self.top_bar.tray_hwnd = HWND::default();
                    self.top_bar.tray_visible = false;
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }

    /// Window procedure for the Wi-Fi dropdown flyout.
    pub(crate) unsafe extern "system" fn top_bar_network_wnd_proc(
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
            return unsafe { app.handle_top_bar_network_message(hwnd, message, wparam, lparam) };
        }
        // SAFETY: default handling before the app pointer exists.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    fn network_footer_visible(&self) -> bool {
        !self.top_bar.network_message.is_empty() && !self.top_bar.network_password_mode
    }

    fn network_row_count(&self) -> usize {
        if self.top_bar.network_password_mode {
            1
        } else {
            self.top_bar
                .network_snapshot
                .networks
                .len()
                .clamp(1, NETWORK_MAX_ROWS)
        }
    }

    fn top_bar_network_ensure_surface(&mut self) -> bool {
        let hwnd = self.top_bar.network_hwnd;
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
        if self.top_bar.network_surface.is_some()
            && self.top_bar.network_surface_width == width
            && self.top_bar.network_surface_height == height
        {
            return true;
        }
        let Some(device) = self.dcomp_device.clone() else {
            return false;
        };
        if self.top_bar.network_target.is_none() {
            // SAFETY: creates the composition target for the network flyout.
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
            self.top_bar.network_target = Some(target);
            self.top_bar.network_visual = Some(visual);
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
        let Some(visual) = self.top_bar.network_visual.as_ref() else {
            return false;
        };
        // SAFETY: binds the surface to the network visual.
        if unsafe { visual.SetContent(&surface) }.is_err() {
            return false;
        }
        self.top_bar.network_surface = Some(surface);
        self.top_bar.network_surface_width = width;
        self.top_bar.network_surface_height = height;
        // SAFETY: commits the live composition device.
        let _ = unsafe { self.commit_composition_frame() };
        true
    }

    fn render_top_bar_network_frame(&mut self) -> bool {
        let _ = self.ensure_top_bar_formats();
        if !self.top_bar_network_ensure_surface() {
            return false;
        }
        let Some(surface) = self.top_bar.network_surface.clone() else {
            return false;
        };
        let width = self.top_bar.network_surface_width as i32;
        let height = self.top_bar.network_surface_height as i32;
        let dpi = self.top_bar.network_dpi.max(96);
        if self.top_bar.network_backdrop.is_available() {
            let blur = (self.top_bar.tokens.blur_radius * dpi as f32 / 96.0).clamp(8.0, 48.0);
            let frame = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            let backdrop = &mut self.top_bar.network_backdrop;
            backdrop.begin_frame(true);
            backdrop.add_panel(frame, dip_to_px(8, dpi) as f32, blur);
            backdrop.end_frame(true);
        }
        let mut update_offset = POINT::default();
        // SAFETY: draws into the live composition surface.
        let context: windows::Win32::Graphics::Direct2D::ID2D1DeviceContext =
            match unsafe { surface.BeginDraw(None, &mut update_offset) } {
                Ok(context) => context,
                Err(_) => return false,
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
            self.draw_top_bar_network_content(&target, width, height, dpi);
            // SAFETY: restores identity before ending the draw.
            unsafe {
                context.SetTransform(&Matrix3x2::identity());
            }
            Ok(())
        })();
        if result.is_err() {
            // SAFETY: always balance BeginDraw.
            let _ = unsafe { surface.EndDraw() };
            return false;
        }
        // SAFETY: ends the composition draw.
        if unsafe { surface.EndDraw() }.is_err() {
            return false;
        }
        // SAFETY: commits the composition frame.
        unsafe { self.commit_composition_frame() }.is_ok()
    }

    fn draw_top_bar_network_content(
        &self,
        target: &ID2D1RenderTarget,
        width: i32,
        height: i32,
        dpi: u32,
    ) {
        let tokens = self.top_bar.tokens;
        let transparent = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };
        let full = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let mut surface = tokens.surface_rgba;
        if self.top_bar.network_backdrop.is_available() {
            surface[3] = (surface[3] + 0.16).min(0.92);
        } else {
            let boost = if tokens.light { 0.34 } else { 0.24 };
            surface[3] = (surface[3] + boost).min(0.96);
        }
        let radius = dip_to_px(8, dpi) as f32;
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            full,
            radius,
            color(surface, 1.0),
            color(tokens.divider_rgba, 1.0),
            1.0,
        );
        let Some(formats) = self.top_bar.formats.as_ref() else {
            return;
        };
        let text_color = color(tokens.text_rgba, 1.0);
        let muted_color = color(tokens.muted_rgba, 1.0);
        let accent_color = color(tokens.accent_rgba, 1.0);
        let hover_tint = color(tokens.hover_tint_rgba, 1.0);
        let divider_color = color(tokens.divider_rgba, 1.0);
        let error_color = D2D1_COLOR_F {
            r: 0.86,
            g: 0.25,
            b: 0.25,
            a: 1.0,
        };
        let password_mode = self.top_bar.network_password_mode;
        let footer = self.network_footer_visible();
        let rows = self.network_row_count();
        let layout = layout_network(width, height, dpi, rows, password_mode, footer);
        let hover = self.top_bar.network_hover;

        if password_mode {
            if hover == Some(NetworkHover::Back) {
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    layout.back_rect,
                    dip_to_px(6, dpi) as f32,
                    hover_tint,
                    transparent,
                    0.0,
                );
            }
            self.draw_d2d_text_ellipsis(
                target,
                "\u{E72B}",
                layout.back_rect,
                Some(&formats.glyph),
                text_color,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
            let title = format!("连接到 {}", self.top_bar.network_password_ssid);
            self.draw_d2d_text_ellipsis(
                target,
                &title,
                layout.title_rect,
                Some(&formats.brand),
                text_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
            self.draw_d2d_text_ellipsis(
                target,
                "输入网络安全密钥",
                layout.prompt_rect,
                Some(&formats.label),
                muted_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
            let input_border = if hover == Some(NetworkHover::Input) {
                accent_color
            } else {
                divider_color
            };
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                layout.input_rect,
                dip_to_px(6, dpi) as f32,
                hover_tint,
                input_border,
                1.0,
            );
            let count = self.top_bar.network_password_text.chars().count();
            let (display, display_color) = if count == 0 {
                ("输入密码".to_owned(), muted_color)
            } else {
                (format!("{}|", "●".repeat(count)), text_color)
            };
            let inner = RECT {
                left: layout.input_rect.left + dip_to_px(10, dpi),
                top: layout.input_rect.top,
                right: layout.input_rect.right - dip_to_px(10, dpi),
                bottom: layout.input_rect.bottom,
            };
            self.draw_d2d_text_ellipsis(
                target,
                &display,
                inner,
                Some(&formats.value),
                display_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
            let connect_fill = if hover == Some(NetworkHover::Connect) {
                color(tokens.accent_rgba, 1.0)
            } else {
                color(tokens.accent_rgba, 0.9)
            };
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                layout.connect_rect,
                dip_to_px(6, dpi) as f32,
                connect_fill,
                transparent,
                0.0,
            );
            let white = D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            };
            self.draw_d2d_text_ellipsis(
                target,
                "连接",
                layout.connect_rect,
                Some(&formats.label),
                white,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                layout.cancel_rect,
                dip_to_px(6, dpi) as f32,
                if hover == Some(NetworkHover::Cancel) {
                    hover_tint
                } else {
                    transparent
                },
                divider_color,
                1.0,
            );
            self.draw_d2d_text_ellipsis(
                target,
                "取消",
                layout.cancel_rect,
                Some(&formats.label),
                text_color,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
            if !self.top_bar.network_message.is_empty() {
                self.draw_d2d_text_ellipsis(
                    target,
                    &self.top_bar.network_message,
                    layout.error_rect,
                    Some(&formats.label),
                    error_color,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    true,
                );
            }
            return;
        }

        // ── Normal list mode ───────────────────────────────────────────
        self.draw_d2d_text_ellipsis(
            target,
            "Wi-Fi",
            layout.title_rect,
            Some(&formats.brand),
            text_color,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        );
        if hover == Some(NetworkHover::Refresh) {
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                layout.refresh_rect,
                dip_to_px(6, dpi) as f32,
                hover_tint,
                transparent,
                0.0,
            );
        }
        self.draw_d2d_text_ellipsis(
            target,
            "\u{E72C}",
            layout.refresh_rect,
            Some(&formats.glyph),
            if hover == Some(NetworkHover::Refresh) || self.top_bar.network_scanning {
                text_color
            } else {
                muted_color
            },
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        );

        let snapshot = &self.top_bar.network_snapshot;
        let pending = !self.top_bar.network_pending_ssid.is_empty();
        let (status_text, status_muted) = if !snapshot.available {
            ("未检测到无线网卡".to_owned(), true)
        } else if pending {
            (
                format!("正在连接 {}…", self.top_bar.network_pending_ssid),
                false,
            )
        } else if snapshot.connected {
            (format!("已连接 · {}", snapshot.connected_ssid), false)
        } else {
            ("未连接".to_owned(), true)
        };
        let glyph_rect = RECT {
            left: layout.status_rect.left,
            top: layout.status_rect.top,
            right: layout.status_rect.left + dip_to_px(18, dpi),
            bottom: layout.status_rect.bottom,
        };
        self.draw_d2d_text_ellipsis(
            target,
            if snapshot.connected || pending {
                "\u{E701}"
            } else {
                "\u{E774}"
            },
            glyph_rect,
            Some(&formats.glyph),
            if snapshot.connected || pending {
                text_color
            } else {
                muted_color
            },
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        );
        let status_text_rect = RECT {
            left: glyph_rect.right + dip_to_px(6, dpi),
            top: layout.status_rect.top,
            right: layout.status_rect.right,
            bottom: layout.status_rect.bottom,
        };
        self.draw_d2d_text_ellipsis(
            target,
            &status_text,
            status_text_rect,
            Some(&formats.label),
            if status_muted { muted_color } else { text_color },
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            true,
        );
        if snapshot.connected && !pending {
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                layout.disconnect_rect,
                dip_to_px(6, dpi) as f32,
                if hover == Some(NetworkHover::Disconnect) {
                    hover_tint
                } else {
                    transparent
                },
                divider_color,
                1.0,
            );
            self.draw_d2d_text_ellipsis(
                target,
                "断开",
                layout.disconnect_rect,
                Some(&formats.label),
                text_color,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
        }
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            layout.divider_rect,
            0.0,
            divider_color,
            transparent,
            0.0,
        );

        let networks = &snapshot.networks;
        if networks.is_empty() {
            let row = layout.rows[0];
            let empty_text = if snapshot.error.is_some() {
                "无法获取网络列表"
            } else if self.top_bar.network_scanning {
                "正在扫描…"
            } else {
                "未发现可用网络"
            };
            self.draw_d2d_text_ellipsis(
                target,
                empty_text,
                row,
                Some(&formats.label),
                muted_color,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
        } else {
            for (index, row) in layout.rows.iter().enumerate() {
                let Some(net) = networks.get(index) else {
                    break;
                };
                if hover == Some(NetworkHover::Row(index)) {
                    self.draw_d2d_rounded_rectangle_stroke_impl(
                        target,
                        *row,
                        dip_to_px(6, dpi) as f32,
                        hover_tint,
                        transparent,
                        0.0,
                    );
                }
                let mid_y = (row.top + row.bottom) / 2;
                let base_x = row.left + dip_to_px(10, dpi);
                let bar_w = dip_to_px(3, dpi).max(2);
                let bar_gap = dip_to_px(2, dpi);
                let bars = crate::top_bar::network::signal_bars(net.signal) as usize;
                let bar_bottom = mid_y + dip_to_px(7, dpi);
                for bar in 0..4usize {
                    let bar_h = dip_to_px(4 + bar as i32 * 3, dpi);
                    let left = base_x + bar as i32 * (bar_w + bar_gap);
                    let bar_rect = RECT {
                        left,
                        top: bar_bottom - bar_h,
                        right: left + bar_w,
                        bottom: bar_bottom,
                    };
                    let fill = if bar < bars {
                        if net.connected {
                            accent_color
                        } else {
                            text_color
                        }
                    } else {
                        color(tokens.muted_rgba, 0.22)
                    };
                    self.draw_d2d_rounded_rectangle_stroke_impl(
                        target,
                        bar_rect,
                        bar_w as f32 / 2.0,
                        fill,
                        transparent,
                        0.0,
                    );
                }
                let mut right_cursor = row.right - dip_to_px(12, dpi);
                if net.secured {
                    let lock_size = dip_to_px(16, dpi);
                    let lock_rect = RECT {
                        left: right_cursor - lock_size,
                        top: mid_y - lock_size / 2,
                        right: right_cursor,
                        bottom: mid_y + lock_size / 2,
                    };
                    self.draw_d2d_text_ellipsis(
                        target,
                        "\u{E72E}",
                        lock_rect,
                        Some(&formats.glyph),
                        muted_color,
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        false,
                    );
                    right_cursor = lock_rect.left - dip_to_px(6, dpi);
                }
                if net.connected {
                    let label_w = dip_to_px(46, dpi);
                    let label_rect = RECT {
                        left: right_cursor - label_w,
                        top: row.top,
                        right: right_cursor,
                        bottom: row.bottom,
                    };
                    self.draw_d2d_text_ellipsis(
                        target,
                        "已连接",
                        label_rect,
                        Some(&formats.label),
                        accent_color,
                        DWRITE_TEXT_ALIGNMENT_TRAILING,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        false,
                    );
                    right_cursor = label_rect.left - dip_to_px(6, dpi);
                }
                let ssid_rect = RECT {
                    left: base_x + 4 * (bar_w + bar_gap) + dip_to_px(10, dpi),
                    top: row.top,
                    right: right_cursor,
                    bottom: row.bottom,
                };
                self.draw_d2d_text_ellipsis(
                    target,
                    &net.ssid,
                    ssid_rect,
                    Some(&formats.value),
                    if net.connected {
                        text_color
                    } else {
                        color(tokens.text_rgba, 0.95)
                    },
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    true,
                );
            }
        }
        if footer {
            let message = &self.top_bar.network_message;
            let is_error = message.starts_with("连接失败") || message.starts_with("断开失败");
            self.draw_d2d_text_ellipsis(
                target,
                message,
                layout.footer_rect,
                Some(&formats.label),
                if is_error { error_color } else { muted_color },
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
        }
    }

    fn top_bar_network_position(&mut self) -> bool {
        let hwnd = self.top_bar.network_hwnd;
        if !window_valid(hwnd) {
            return false;
        }
        let dpi = self.top_bar.dpi.max(96);
        let password_mode = self.top_bar.network_password_mode;
        let footer = self.network_footer_visible();
        let rows = self.network_row_count();
        let (width, height) =
            crate::top_bar::network::network_panel_size_px(dpi, rows, password_mode, footer);
        let layout = self.top_bar_layout();
        let anchor = layout
            .system_icons
            .iter()
            .find(|icon| icon.kind == SystemIconKind::Network)
            .map(|icon| icon.rect)
            .unwrap_or(RECT {
                left: self.top_bar.bar_client_rect.right - dip_to_px(120, dpi),
                top: 0,
                right: self.top_bar.bar_client_rect.right - dip_to_px(90, dpi),
                bottom: 0,
            });
        let mut bar_point = POINT {
            x: anchor.right,
            y: self.top_bar.bar_client_rect.bottom,
        };
        // SAFETY: converts client anchor to screen coordinates.
        let bar_hwnd = self.top_bar.hwnd;
        if window_valid(bar_hwnd) {
            let _ = unsafe { ClientToScreen(bar_hwnd, &mut bar_point) };
        }
        let bar_rect = self.top_bar.window_rect;
        let mut x = bar_point.x - width + dip_to_px(10, dpi);
        x = x.clamp(
            bar_rect.left + dip_to_px(4, dpi),
            (bar_rect.right - width - dip_to_px(4, dpi)).max(bar_rect.left),
        );
        let y = bar_rect.bottom + dip_to_px(4, dpi);
        let rect = RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        };
        self.top_bar.network_rect = rect;
        let dpi_changed = self.top_bar.network_dpi != dpi;
        self.top_bar.network_dpi = dpi;
        if dpi_changed {
            self.top_bar.network_surface = None;
            self.top_bar.network_surface_width = 0;
            self.top_bar.network_surface_height = 0;
        }
        // SAFETY: positions the flyout below the bar without activating it.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
        if self.top_bar.network_surface_width != width as u32
            || self.top_bar.network_surface_height != height as u32
        {
            self.top_bar.network_surface = None;
            self.top_bar.network_surface_width = 0;
            self.top_bar.network_surface_height = 0;
        }
        self.top_bar.network_backdrop.set_popup_topmost(true);
        self.top_bar.network_backdrop.reattach(hwnd);
        true
    }

    fn top_bar_network_start_scan(&mut self) {
        // SAFETY: plain tick-count query.
        let now = unsafe { GetTickCount64() };
        match crate::top_bar::network::request_scan() {
            Ok(()) => {
                self.top_bar.network_scanning = true;
                self.top_bar.network_rescan_at_ms = now + 2800;
            }
            Err(error) => {
                self.top_bar.network_scanning = false;
                self.top_bar.network_rescan_at_ms = 0;
                write_diagnostic_log_entry(
                    &format!("TopBar network scan failed: {error}"),
                    DiagnosticLogLevel::Warning,
                );
            }
        }
    }

    fn top_bar_network_relayout(&mut self) {
        if !self.top_bar.network_visible {
            return;
        }
        let _ = self.top_bar_network_position();
        let _ = self.render_top_bar_network_frame();
    }

    fn top_bar_network_toggle(&mut self) {
        if self.top_bar.network_visible {
            self.top_bar_network_hide();
            return;
        }
        let hwnd = self.top_bar.network_hwnd;
        if !window_valid(hwnd) {
            let class = wide_z(TOP_BAR_NETWORK_CLASS_NAME);
            let title = wide_z("NeatPane Network");
            // Activatable: password entry needs keyboard focus.
            let ex_style = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP;
            let dpi = self.top_bar.dpi.max(96);
            let (width, height) =
                crate::top_bar::network::network_panel_size_px(dpi, 1, false, false);
            // SAFETY: creates the Wi-Fi flyout window owned by this app.
            let created = unsafe {
                CreateWindowExW(
                    ex_style,
                    PCWSTR(class.as_ptr()),
                    PCWSTR(title.as_ptr()),
                    WS_POPUP,
                    0,
                    0,
                    width,
                    height,
                    None,
                    None,
                    Some(self.instance),
                    Some(self as *const Self as *const core::ffi::c_void),
                )
            };
            let Ok(created_hwnd) = created else {
                write_diagnostic_log_entry(
                    "TopBar network CreateWindowExW failed",
                    DiagnosticLogLevel::Warning,
                );
                return;
            };
            self.top_bar.network_hwnd = created_hwnd;
            self.top_bar.network_dpi = dpi;
            self.top_bar.network_surface = None;
            self.top_bar.network_target = None;
            self.top_bar.network_visual = None;
            self.top_bar.network_backdrop =
                crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor::new();
            let _ = self
                .top_bar
                .network_backdrop
                .initialize_popup(created_hwnd, true, true);
            apply_material_attributes(created_hwnd, self.top_bar.tokens.light);
        }
        self.top_bar_calendar_hide();
        self.top_bar_volume_hide();
        self.top_bar_tray_hide();
        self.top_bar.network_snapshot = crate::top_bar::network::snapshot(true);
        // SAFETY: plain tick-count query.
        self.top_bar.network_last_refresh_ms = unsafe { GetTickCount64() };
        self.top_bar.network_message.clear();
        self.top_bar.network_pending_ssid.clear();
        self.top_bar.network_connect_until_ms = 0;
        self.top_bar.network_password_mode = false;
        self.top_bar.network_password_text.clear();
        self.top_bar.network_hover = None;
        self.top_bar.network_scanning = false;
        self.top_bar.network_rescan_at_ms = 0;
        self.top_bar.network_poll_counter = 0;
        self.top_bar.network_visible = true;
        self.top_bar_network_start_scan();
        if !self.top_bar_network_position() {
            self.top_bar_network_hide();
            return;
        }
        let _ = self.render_top_bar_network_frame();
        let network_hwnd = self.top_bar.network_hwnd;
        if window_valid(network_hwnd) {
            // SAFETY: focuses the flyout so password entry receives keys.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(network_hwnd);
            }
        }
        self.top_bar.network_lbutton_was_down = true;
        write_diagnostic_log_entry(
            &format!(
                "TopBar network opened connected={} networks={} error={:?}",
                self.top_bar.network_snapshot.connected_ssid,
                self.top_bar.network_snapshot.networks.len(),
                self.top_bar.network_snapshot.error
            ),
            DiagnosticLogLevel::Info,
        );
    }

    fn top_bar_network_hide(&mut self) {
        if !self.top_bar.network_visible && !window_valid(self.top_bar.network_hwnd) {
            return;
        }
        self.top_bar.network_visible = false;
        self.top_bar.network_hover = None;
        self.top_bar.network_lbutton_was_down = false;
        self.top_bar.network_password_mode = false;
        self.top_bar.network_password_text.clear();
        self.top_bar.network_message.clear();
        self.top_bar.network_pending_ssid.clear();
        self.top_bar.network_connect_until_ms = 0;
        self.top_bar.network_scanning = false;
        self.top_bar.network_rescan_at_ms = 0;
        self.top_bar.network_backdrop.set_visible(false);
        let hwnd = self.top_bar.network_hwnd;
        if window_valid(hwnd) {
            // SAFETY: hides the flyout.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    fn top_bar_network_shutdown(&mut self) {
        self.top_bar.network_visible = false;
        self.top_bar.network_hover = None;
        self.top_bar.network_backdrop.reset();
        self.top_bar.network_target = None;
        self.top_bar.network_visual = None;
        self.top_bar.network_surface = None;
        self.top_bar.network_surface_width = 0;
        self.top_bar.network_surface_height = 0;
        self.top_bar.network_dpi = 0;
        self.top_bar.network_lbutton_was_down = false;
        self.top_bar.network_password_mode = false;
        self.top_bar.network_password_text.clear();
        self.top_bar.network_password_ssid.clear();
        self.top_bar.network_message.clear();
        self.top_bar.network_pending_ssid.clear();
        self.top_bar.network_snapshot = Default::default();
        let hwnd = self.top_bar.network_hwnd;
        self.top_bar.network_hwnd = HWND::default();
        if window_valid(hwnd) {
            // SAFETY: destroys the popup window owned by this app.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    fn top_bar_network_tick(&mut self) {
        if !self.top_bar.network_visible {
            self.top_bar.network_lbutton_was_down = false;
            return;
        }
        // SAFETY: plain async key/cursor queries.
        let down = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
        let was_down = self.top_bar.network_lbutton_was_down;
        if down && !was_down {
            let mut point = POINT::default();
            if unsafe { GetCursorPos(&mut point) }.is_ok() {
                let in_popup = point_in_rect(&self.top_bar.network_rect, point);
                let in_bar = point_in_rect(&self.top_bar.window_rect, point);
                if !in_popup && !in_bar {
                    self.top_bar_network_hide();
                    return;
                }
            }
        }
        self.top_bar.network_lbutton_was_down = down;
        self.top_bar.network_poll_counter = self.top_bar.network_poll_counter.wrapping_add(1);
        // SAFETY: plain tick-count query.
        let now = unsafe { GetTickCount64() };
        let rescan_due = self.top_bar.network_scanning
            && self.top_bar.network_rescan_at_ms != 0
            && now >= self.top_bar.network_rescan_at_ms;
        let periodic = self.top_bar.network_poll_counter % 4 == 0;
        if !rescan_due && !periodic {
            return;
        }
        let snapshot = crate::top_bar::network::snapshot(true);
        if rescan_due {
            self.top_bar.network_scanning = false;
            self.top_bar.network_rescan_at_ms = 0;
        }
        if !self.top_bar.network_pending_ssid.is_empty() {
            if snapshot.connected
                && snapshot
                    .connected_ssid
                    .eq_ignore_ascii_case(&self.top_bar.network_pending_ssid)
            {
                self.top_bar.network_pending_ssid.clear();
                self.top_bar.network_connect_until_ms = 0;
                self.top_bar.network_message.clear();
            } else if now >= self.top_bar.network_connect_until_ms {
                let ssid = std::mem::take(&mut self.top_bar.network_pending_ssid);
                self.top_bar.network_connect_until_ms = 0;
                self.top_bar.network_message = format!("连接失败：无法连接到 {ssid}");
            }
        }
        self.top_bar.network_snapshot = snapshot;
        if self.top_bar.network_visible {
            self.top_bar_network_relayout();
        }
    }

    fn top_bar_network_begin_connect(&mut self, ssid: &str, result: Result<(), String>) {
        // SAFETY: plain tick-count query.
        let now = unsafe { GetTickCount64() };
        match result {
            Ok(()) => {
                self.top_bar.network_pending_ssid = ssid.to_owned();
                self.top_bar.network_connect_until_ms = now + 9000;
                self.top_bar.network_message = format!("正在连接 {ssid}…");
            }
            Err(error) => {
                self.top_bar.network_pending_ssid.clear();
                self.top_bar.network_connect_until_ms = 0;
                self.top_bar.network_message = format!("连接失败：{error}");
            }
        }
        self.top_bar_network_relayout();
    }

    fn top_bar_network_click_row(&mut self, index: usize) {
        let Some(net) = self.top_bar.network_snapshot.networks.get(index).cloned() else {
            return;
        };
        if net.connected || self.top_bar.network_pending_ssid.eq_ignore_ascii_case(&net.ssid) {
            return;
        }
        self.top_bar.network_message.clear();
        if net.secured
            && !net.has_profile
            && crate::top_bar::network::is_enterprise_auth(net.auth_alg)
        {
            self.top_bar.network_message = "该网络需要企业认证，暂不支持在此连接".to_owned();
            self.top_bar_network_relayout();
            return;
        }
        if net.secured && !net.has_profile && crate::top_bar::network::is_owe_auth(net.auth_alg) {
            self.top_bar.network_message = "该网络使用 OWE 加密，暂不支持在此连接".to_owned();
            self.top_bar_network_relayout();
            return;
        }
        if crate::top_bar::network::needs_password(&net) {
            self.top_bar.network_password_mode = true;
            self.top_bar.network_password_ssid = net.ssid.clone();
            self.top_bar.network_password_auth = net.auth_alg;
            self.top_bar.network_password_cipher = net.cipher_alg;
            self.top_bar.network_password_text.clear();
            self.top_bar.network_message.clear();
            self.top_bar.network_hover = None;
            self.top_bar_network_relayout();
            let hwnd = self.top_bar.network_hwnd;
            if window_valid(hwnd) {
                // SAFETY: focuses the flyout for keyboard password entry.
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd);
                }
            }
            return;
        }
        let ssid = net.ssid.clone();
        let result = crate::top_bar::network::connect_network(&net);
        self.top_bar_network_begin_connect(&ssid, result);
    }

    fn top_bar_network_submit_password(&mut self) {
        let password = self.top_bar.network_password_text.clone();
        if password.chars().count() < 8 {
            self.top_bar.network_message = "密码至少需要 8 位".to_owned();
            let _ = self.render_top_bar_network_frame();
            return;
        }
        let ssid = self.top_bar.network_password_ssid.clone();
        let auth = self.top_bar.network_password_auth;
        let cipher = self.top_bar.network_password_cipher;
        let result = crate::top_bar::network::connect_with_password(&ssid, auth, cipher, &password);
        match result {
            Ok(()) => {
                self.top_bar.network_password_mode = false;
                self.top_bar.network_password_text.clear();
                self.top_bar.network_message.clear();
                self.top_bar_network_begin_connect(&ssid, Ok(()));
            }
            Err(error) => {
                self.top_bar.network_message = format!("连接失败：{error}");
                let _ = self.render_top_bar_network_frame();
            }
        }
    }

    fn top_bar_network_cancel_password(&mut self) {
        self.top_bar.network_password_mode = false;
        self.top_bar.network_password_text.clear();
        self.top_bar.network_message.clear();
        self.top_bar.network_hover = None;
        self.top_bar_network_relayout();
    }

    fn top_bar_network_click(&mut self, point: POINT) {
        let width = self.top_bar.network_surface_width.max(1) as i32;
        let height = self.top_bar.network_surface_height.max(1) as i32;
        let dpi = self.top_bar.network_dpi.max(96);
        let layout = layout_network(
            width,
            height,
            dpi,
            self.network_row_count(),
            self.top_bar.network_password_mode,
            self.network_footer_visible(),
        );
        if self.top_bar.network_password_mode {
            if point_in_rect(&layout.back_rect, point)
                || point_in_rect(&layout.cancel_rect, point)
            {
                self.top_bar_network_cancel_password();
            } else if point_in_rect(&layout.connect_rect, point) {
                self.top_bar_network_submit_password();
            }
            return;
        }
        if point_in_rect(&layout.refresh_rect, point) {
            self.top_bar.network_message.clear();
            self.top_bar.network_snapshot = crate::top_bar::network::snapshot(true);
            self.top_bar_network_start_scan();
            self.top_bar_network_relayout();
            return;
        }
        let can_disconnect = self.top_bar.network_snapshot.connected
            && self.top_bar.network_pending_ssid.is_empty();
        if can_disconnect && point_in_rect(&layout.disconnect_rect, point) {
            self.top_bar.network_message.clear();
            match crate::top_bar::network::disconnect() {
                Ok(()) => {
                    self.top_bar.network_snapshot = crate::top_bar::network::snapshot(true);
                }
                Err(error) => {
                    self.top_bar.network_message = format!("断开失败：{error}");
                }
            }
            self.top_bar_network_relayout();
            return;
        }
        if let Some(index) = layout.rows.iter().position(|row| point_in_rect(row, point)) {
            self.top_bar_network_click_row(index);
        }
    }

    fn top_bar_network_hover_at(&mut self, point: POINT) {
        let width = self.top_bar.network_surface_width.max(1) as i32;
        let height = self.top_bar.network_surface_height.max(1) as i32;
        let dpi = self.top_bar.network_dpi.max(96);
        let layout = layout_network(
            width,
            height,
            dpi,
            self.network_row_count(),
            self.top_bar.network_password_mode,
            self.network_footer_visible(),
        );
        let mut hover = None;
        if self.top_bar.network_password_mode {
            if point_in_rect(&layout.back_rect, point) {
                hover = Some(NetworkHover::Back);
            } else if point_in_rect(&layout.input_rect, point) {
                hover = Some(NetworkHover::Input);
            } else if point_in_rect(&layout.connect_rect, point) {
                hover = Some(NetworkHover::Connect);
            } else if point_in_rect(&layout.cancel_rect, point) {
                hover = Some(NetworkHover::Cancel);
            }
        } else if point_in_rect(&layout.refresh_rect, point) {
            hover = Some(NetworkHover::Refresh);
        } else if self.top_bar.network_snapshot.connected
            && self.top_bar.network_pending_ssid.is_empty()
            && point_in_rect(&layout.disconnect_rect, point)
        {
            hover = Some(NetworkHover::Disconnect);
        } else if let Some(index) = layout.rows.iter().position(|row| point_in_rect(row, point)) {
            if index < self.top_bar.network_snapshot.networks.len() {
                hover = Some(NetworkHover::Row(index));
            }
        }
        if hover != self.top_bar.network_hover {
            self.top_bar.network_hover = hover;
            let _ = self.render_top_bar_network_frame();
        }
    }

    unsafe fn handle_top_bar_network_message(
        &mut self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            WM_NCHITTEST => LRESULT(HTCLIENT as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                // SAFETY: standard paint cycle; composition surface draws the content.
                unsafe {
                    let _ = BeginPaint(hwnd, &mut paint);
                    let _ = EndPaint(hwnd, &paint);
                }
                if self.top_bar.network_visible {
                    let _ = self.render_top_bar_network_frame();
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                if self.top_bar.network_visible {
                    let mut tracking = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: registers a leave notification for the flyout.
                    unsafe {
                        let _ = TrackMouseEvent(&mut tracking);
                    }
                    let point = client_point_from_lparam(lparam);
                    self.top_bar_network_hover_at(point);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                if self.top_bar.network_hover.take().is_some() && self.top_bar.network_visible {
                    let _ = self.render_top_bar_network_frame();
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let point = client_point_from_lparam(lparam);
                self.top_bar_network_click(point);
                LRESULT(0)
            }
            WM_CHAR => {
                if self.top_bar.network_visible {
                    let code = wparam.0 as u32;
                    if self.top_bar.network_password_mode {
                        match code {
                            0x08 => {
                                self.top_bar.network_password_text.pop();
                                let _ = self.render_top_bar_network_frame();
                            }
                            0x0D => self.top_bar_network_submit_password(),
                            0x1B => self.top_bar_network_cancel_password(),
                            0x20..=0x7E => {
                                if self.top_bar.network_password_text.chars().count() < 63 {
                                    self.top_bar.network_password_text.push(code as u8 as char);
                                    let _ = self.render_top_bar_network_frame();
                                }
                            }
                            _ => {}
                        }
                    } else if code == 0x1B {
                        self.top_bar_network_hide();
                    }
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                if self.top_bar.network_hwnd == hwnd {
                    self.top_bar.network_hwnd = HWND::default();
                    self.top_bar.network_visible = false;
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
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

    fn restart_top_bar_telemetry(&mut self) {
        if let Some(mut hub) = self.top_bar.hub.take() {
            hub.stop_all();
        }
        let notify_target = self.top_bar_hotkey_target();
        let on_dirty = notify_callback(notify_target, TOP_BAR_REFRESH_MESSAGE);
        let config = telemetry_config_from(&self.top_bar.settings.providers);
        self.top_bar.hub = Some(TelemetryHub::start(config, on_dirty));
    }

    /// Applies `NeatPane.topbar.json` changes from the settings window live:
    /// toggles the bar, repositions/resizes it, restarts providers, refreshes
    /// theme/hotkey and invalidates without recreating the window.
    pub(crate) fn top_bar_reload_settings(&mut self) {
        let mut new = crate::top_bar::settings::TopBarSettings::load();
        new.normalize();
        // Enabling the bar while it is in "restore" mode switches back to the
        // safe reserve mode, matching the tray toggle behaviour.
        if new.enabled && new.taskbar_mode == TASKBAR_MODE_RESTORE {
            new.taskbar_mode = TASKBAR_MODE_RESERVE.to_owned();
            new.save();
        }
        let old = self.top_bar.settings.clone();
        if new == old {
            return;
        }
        let running = window_valid(self.top_bar.hwnd);
        if !new.enabled || new.taskbar_mode == TASKBAR_MODE_RESTORE {
            if running || self.top_bar.settings.enabled {
                self.top_bar.settings = new;
                if self.top_bar.settings.taskbar_mode == TASKBAR_MODE_RESTORE {
                    self.top_bar.settings.enabled = false;
                }
                self.top_bar.settings.save();
                self.top_bar_shutdown();
                write_diagnostic_log_entry("TopBar disabled via settings", DiagnosticLogLevel::Info);
            }
            return;
        }
        if !running {
            self.top_bar.settings = new;
            self.top_bar_start();
            write_diagnostic_log_entry("TopBar enabled via settings", DiagnosticLogLevel::Info);
            return;
        }
        let taskbar_changed = new.taskbar_mode != old.taskbar_mode;
        let monitor_changed = new.monitor != old.monitor;
        let height_changed = new.height_dip != old.height_dip;
        let hotkey_changed = new.emergency_hotkey != old.emergency_hotkey;
        let providers_changed = new.providers != old.providers;
        let theme_changed = new.theme != old.theme;
        let layout_changed = new.show_pinned_apps != old.show_pinned_apps
            || new.item_order != old.item_order;
        self.top_bar.settings = new;
        if hotkey_changed {
            if self.top_bar.settings.emergency_hotkey {
                self.top_bar_register_hotkey();
            } else {
                self.top_bar_unregister_hotkey();
            }
        }
        if taskbar_changed {
            self.top_bar_apply_taskbar_mode();
        }
        if providers_changed {
            self.restart_top_bar_telemetry();
        }
        if theme_changed {
            let _ = self.top_bar_refresh_theme(true);
        }
        if monitor_changed || height_changed || taskbar_changed {
            let _ = self.top_bar_reposition();
        }
        if layout_changed {
            self.refresh_top_bar_hit_rects();
        }
        self.top_bar.last_signature.clear();
        self.top_bar_invalidate();
        write_diagnostic_log_entry("TopBar settings reloaded", DiagnosticLogLevel::Info);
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
        self.top_bar_load_pinned_apps();
        self.top_bar_refresh_tasks();
        self.refresh_top_bar_hit_rects();

        let notify_target = self.top_bar_hotkey_target();
        let on_dirty = notify_callback(notify_target, TOP_BAR_REFRESH_MESSAGE);
        let config = telemetry_config_from(&self.top_bar.settings.providers);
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
        // 3. Drop composition/backdrop resources and destroy the windows.
        self.top_bar_calendar_shutdown();
        self.top_bar_volume_shutdown();
        self.top_bar_tray_shutdown();
        self.top_bar_network_shutdown();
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
        self.top_bar.pinned_apps.clear();
        self.top_bar.app_rects.clear();
        self.top_bar.task_groups.clear();
        self.top_bar.task_icons.clear();
        self.top_bar.tray_items.clear();
        self.top_bar.tray_last_refresh_ms = 0;
        self.top_bar.last_task_signature.clear();
        self.top_bar.task_poll_counter = 0;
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
            let calendar_hwnd = self.top_bar.calendar_hwnd;
            if window_valid(calendar_hwnd) {
                apply_material_attributes(calendar_hwnd, tokens.light);
            }
            let volume_hwnd = self.top_bar.volume_hwnd;
            if window_valid(volume_hwnd) {
                apply_material_attributes(volume_hwnd, tokens.light);
            }
            let tray_hwnd = self.top_bar.tray_hwnd;
            if window_valid(tray_hwnd) {
                apply_material_attributes(tray_hwnd, tokens.light);
            }
            let network_hwnd = self.top_bar.network_hwnd;
            if window_valid(network_hwnd) {
                apply_material_attributes(network_hwnd, tokens.light);
            }
            self.top_bar.last_material_light = Some(tokens.light);
        }
        if changed && self.top_bar.calendar_visible {
            let _ = self.render_top_bar_calendar_frame();
        }
        if changed && self.top_bar.volume_visible {
            let _ = self.render_top_bar_volume_frame();
        }
        if changed && self.top_bar.tray_visible {
            let _ = self.render_top_bar_tray_frame();
        }
        if changed && self.top_bar.network_visible {
            let _ = self.render_top_bar_network_frame();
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
        let layout = self.top_bar_layout();
        self.top_bar.brand_rect = layout.launcher_rect;
        self.top_bar.app_rects = layout.app_rects;
        // Unified interactive rects (launcher, pinned, overflow, telemetry,
        // system status icons, clock) used by NCHITTEST and hover mapping.
        self.top_bar.cell_rects = layout.interactive_rects;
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
        if self.top_bar.calendar_visible {
            let _ = self.top_bar_calendar_position();
            let _ = self.render_top_bar_calendar_frame();
        }
        if self.top_bar.volume_visible {
            let _ = self.top_bar_volume_position();
            let _ = self.render_top_bar_volume_frame();
        }
        if self.top_bar.tray_visible {
            let _ = self.top_bar_tray_position();
            let _ = self.render_top_bar_tray_frame();
        }
        if self.top_bar.network_visible {
            let _ = self.top_bar_network_position();
            let _ = self.render_top_bar_network_frame();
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

        // Full-width square tint (zero radius) over the composition blur.
        let mut surface = tokens.surface_rgba;
        if !self.top_bar.backdrop.is_available() {
            let boost = if tokens.light { 0.24 } else { 0.18 };
            surface[3] = (surface[3] + boost).min(0.96);
        }
        self.draw_d2d_filled_rectangle(target, bar, color(surface, 1.0), transparent);
        // 1 px bottom divider flush with the bar's bottom edge.
        let divider = RECT {
            left: bar.left,
            top: (bar.bottom - 1).max(bar.top),
            right: bar.right,
            bottom: bar.bottom,
        };
        self.draw_d2d_filled_rectangle(target, divider, color(tokens.divider_rgba, 1.0), transparent);

        let layout = self.top_bar_layout();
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
            .map(|sample| format_memory_compact_bytes(sample.used_bytes))
            .unwrap_or_else(|| PLACEHOLDER.to_owned());
        let gpu_text = snapshot
            .gpu
            .map(|sample| format_percent(sample.usage_percent))
            .unwrap_or_else(|| PLACEHOLDER.to_owned());
        let (network_up_text, network_down_text) = match snapshot.network.as_ref() {
            Some(sample) if sample.connected => (
                format!("↑{}", format_rate_compact(sample.upload_bytes_per_sec)),
                format!("↓{}", format_rate_compact(sample.download_bytes_per_sec)),
            ),
            Some(_) => ("↑—".to_owned(), "↓—".to_owned()),
            None => (
                format!("↑{PLACEHOLDER}"),
                format!("↓{PLACEHOLDER}"),
            ),
        };
        let battery_text = snapshot
            .battery
            .map(|sample| {
                if sample.available {
                    format_percent(sample.percent)
                } else {
                    "AC".to_owned()
                }
            })
            .unwrap_or_else(|| PLACEHOLDER.to_owned());
        let ime_text = snapshot
            .ime
            .as_ref()
            .map(|sample| sample.label.clone())
            .unwrap_or_else(|| PLACEHOLDER.to_owned());
        let (time_text, date_text, center_text) = match snapshot.clock.as_ref() {
            Some(clock) => (
                clock.time_text.clone(),
                clock.date_text.clone(),
                clock.center_text.clone(),
            ),
            None => (
                PLACEHOLDER.to_owned(),
                PLACEHOLDER.to_owned(),
                String::new(),
            ),
        };

        let cpu_placeholder = snapshot.cpu.is_none();
        let memory_placeholder = snapshot.memory.is_none();
        let gpu_placeholder = snapshot.gpu.is_none();
        let network_placeholder = snapshot.network.is_none();
        let battery_placeholder = snapshot.battery.is_none();
        let clock_placeholder = snapshot.clock.is_none();

        let text_color = color(tokens.text_rgba, 1.0);
        let muted_color = color(tokens.muted_rgba, 1.0);
        let icon_color = color(tokens.icon_rgba, 0.92);

        // Hover micro-tint: 4 DIP radius, 140 ms fade, no outline.
        if let Some(hover_index) = self.top_bar.hover_cell {
            if self.top_bar.hover_progress > 0.01 {
                if let Some(rect) = self.top_bar.cell_rects.get(hover_index).copied() {
                    let progress = self.top_bar.hover_progress;
                    self.draw_d2d_rounded_rectangle_stroke_impl(
                        target,
                        rect,
                        dip_to_px(4, dpi) as f32,
                        color(tokens.hover_tint_rgba, progress),
                        transparent,
                        0.0,
                    );
                }
            }
        }

        // Left: 24x24 launcher button with a 16x16 icon (opens NeatPane settings).
        let launch_icon = layout.launcher_icon_rect;
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            launch_icon,
            dip_to_px(4, dpi) as f32,
            color(tokens.accent_rgba, 0.96),
            transparent,
            0.0,
        );
        let dot = dip_to_px(3, dpi).max(2);
        let gap = dip_to_px(2, dpi).max(1);
        let center_x = launch_icon.left + (launch_icon.right - launch_icon.left - (dot * 2 + gap)) / 2;
        let center_y = launch_icon.top + (launch_icon.bottom - launch_icon.top - (dot * 2 + gap)) / 2;
        let dot_color = D2D1_COLOR_F {
            r: 0.98,
            g: 0.99,
            b: 1.0,
            a: 0.96,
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

        // Left: 1x14 vertical divider (8 DIP gaps each side).
        self.draw_d2d_filled_rectangle(
            target,
            layout.left_divider_rect,
            color(tokens.divider_rgba, 1.0),
            transparent,
        );

        // Left: running app groups first, then pinned apps that are not
        // running. 22x22 slots with 16 DIP icons and a 2 DIP active indicator.
        let icon_size = dip_to_px(16, dpi).max(8);
        let indicator_h = dip_to_px(2, dpi).max(2);
        let indicator_w = dip_to_px(10, dpi).max(6);
        let slots = self.top_bar_app_slots();
        for (slot, rect) in slots.iter().zip(layout.app_rects.iter()) {
            let (bitmap, active) = match slot {
                TopBarAppSlot::Pinned(index) => (
                    self.top_bar
                        .pinned_apps
                        .get(*index)
                        .and_then(|app| app.icon.as_ref()),
                    false,
                ),
                TopBarAppSlot::Running(index) => (
                    self.top_bar
                        .task_groups
                        .get(*index)
                        .and_then(|group| self.top_bar.task_icons.get(&group.key))
                        .and_then(|icon| icon.as_ref()),
                    self.top_bar
                        .task_groups
                        .get(*index)
                        .is_some_and(|group| group.active),
                ),
            };
            let left = rect.left + (rect.right - rect.left - icon_size) / 2;
            let top = rect.top + (rect.bottom - rect.top - icon_size) / 2;
            if let Some(bitmap) = bitmap {
                let dest = D2D_RECT_F {
                    left: left as f32,
                    top: top as f32,
                    right: (left + icon_size) as f32,
                    bottom: (top + icon_size) as f32,
                };
                // SAFETY: bitmap belongs to the active D2D device context.
                unsafe {
                    let _ = target.DrawBitmap(
                        bitmap,
                        Some(&dest),
                        0.96,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                }
            } else {
                // Icon unavailable: draw a restrained placeholder square.
                let pad = dip_to_px(4, dpi);
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    RECT {
                        left: rect.left + pad,
                        top: rect.top + pad,
                        right: rect.right - pad,
                        bottom: rect.bottom - pad,
                    },
                    dip_to_px(3, dpi) as f32,
                    color(tokens.hover_tint_rgba, 0.9),
                    transparent,
                    0.0,
                );
            }
            if active {
                let x = rect.left + (rect.right - rect.left - indicator_w) / 2;
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    RECT {
                        left: x,
                        top: rect.bottom - indicator_h,
                        right: x + indicator_w,
                        bottom: rect.bottom,
                    },
                    indicator_h as f32 / 2.0,
                    color(tokens.accent_rgba, 0.92),
                    transparent,
                    0.0,
                );
            }
        }
        if let Some(overflow) = layout.overflow_rect {
            self.draw_d2d_text_ellipsis(
                target,
                "⋯",
                overflow,
                Some(&formats.value),
                icon_color,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
        }

        // Center: single-line weekday/date/time only (no window/media title).
        if let Some(center_rect) = layout.center_text_rect {
            if !center_text.is_empty() {
                self.draw_d2d_text_ellipsis(
                    target,
                    &center_text,
                    center_rect,
                    Some(&formats.center),
                    color(tokens.text_rgba, 0.88),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    false,
                );
            }
        }

        // Right: hardware telemetry cells (11 px weak label + 4 px + 12 px value).
        for cell in &layout.cells {
            let (label, value, placeholder) = match cell.kind {
                TopBarCellKind::Cpu => ("CPU", cpu_text.as_str(), cpu_placeholder),
                TopBarCellKind::Memory => ("MEM", memory_text.as_str(), memory_placeholder),
                TopBarCellKind::Gpu => ("GPU", gpu_text.as_str(), gpu_placeholder),
                TopBarCellKind::Battery => ("BAT", battery_text.as_str(), battery_placeholder),
                TopBarCellKind::Network => ("NET", network_up_text.as_str(), network_placeholder),
            };
            self.draw_d2d_text_ellipsis(
                target,
                label,
                cell.label_rect,
                Some(&formats.label),
                muted_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
            let value_color = if placeholder { muted_color } else { text_color };
            self.draw_d2d_text_ellipsis(
                target,
                value,
                cell.value_rect,
                Some(&formats.value),
                value_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
            if cell.kind == TopBarCellKind::Network {
                self.draw_d2d_text_ellipsis(
                    target,
                    &network_down_text,
                    cell.value_rect2,
                    Some(&formats.value),
                    value_color,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    false,
                );
            }
        }

        // Right: divider between telemetry and system status (1x14, 10 DIP gaps).
        if let Some(divider) = layout.divider_after_telemetry {
            self.draw_d2d_filled_rectangle(target, divider, color(tokens.divider_rgba, 1.0), transparent);
        }

        // Right: system status group (tray / volume / network 18x18, IME 22x18).
        let volume_muted = self.top_bar.volume_display.muted;
        let network_connected = snapshot.network.map(|sample| sample.connected).unwrap_or(true);
        for icon in &layout.system_icons {
            match icon.kind {
                SystemIconKind::Tray => {
                    self.draw_d2d_text_ellipsis(
                        target,
                        "\u{E70E}",
                        icon.rect,
                        Some(&formats.glyph),
                        icon_color,
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        false,
                    );
                }
                SystemIconKind::Volume => {
                    let glyph = if volume_muted { "\u{E74F}" } else { "\u{E767}" };
                    self.draw_d2d_text_ellipsis(
                        target,
                        glyph,
                        icon.rect,
                        Some(&formats.glyph),
                        icon_color,
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        false,
                    );
                }
                SystemIconKind::Network => {
                    let glyph = if network_connected { "\u{E701}" } else { "\u{E774}" };
                    self.draw_d2d_text_ellipsis(
                        target,
                        glyph,
                        icon.rect,
                        Some(&formats.glyph),
                        icon_color,
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        false,
                    );
                }
                SystemIconKind::Ime => {
                    self.draw_d2d_rounded_rectangle_stroke_impl(
                        target,
                        icon.rect,
                        dip_to_px(4, dpi) as f32,
                        color(tokens.hover_tint_rgba, 0.85),
                        transparent,
                        0.0,
                    );
                    self.draw_d2d_text_ellipsis(
                        target,
                        &ime_text,
                        icon.rect,
                        Some(&formats.ime_badge),
                        text_color,
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        false,
                    );
                }
            }
        }

        // Right: divider before the clock group (1x14, 10 DIP gaps).
        if let Some(divider) = layout.divider_after_status {
            self.draw_d2d_filled_rectangle(target, divider, color(tokens.divider_rgba, 1.0), transparent);
        }

        // Right: clock group — 12 px SemiBold time, 6 DIP gap, 11 px date.
        if layout.clock_rect.is_some() {
            let value_color = if clock_placeholder { muted_color } else { text_color };
            self.draw_d2d_text_ellipsis(
                target,
                &time_text,
                layout.clock_time_rect,
                Some(&formats.time),
                value_color,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
            self.draw_d2d_text_ellipsis(
                target,
                &date_text,
                layout.clock_date_rect,
                Some(&formats.date),
                muted_color,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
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
        self.top_bar_calendar_tick();
        self.top_bar_volume_tick();
        self.top_bar_tray_tick();
        self.top_bar_network_tick();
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
        self.top_bar.task_poll_counter = self.top_bar.task_poll_counter.wrapping_add(1);
        if self.top_bar.task_poll_counter % 4 == 0 {
            self.top_bar_refresh_tasks();
        }
        let snapshot = self
            .top_bar
            .hub
            .as_ref()
            .map(TelemetryHub::snapshot)
            .unwrap_or_default();
        // Sync the displayed volume from the polled provider unless a recent
        // UI interaction (slider/wheel/mute) is authoritative.
        let now_ms = unsafe { GetTickCount64() };
        if now_ms >= self.top_bar.volume_ui_until_ms {
            if let Some(volume) = snapshot.volume {
                if volume != self.top_bar.volume_display {
                    self.top_bar.volume_display = volume;
                    dirty = true;
                }
            }
        }
        let signature = top_bar_signature(&snapshot, self.top_bar.tokens.light);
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
            self.top_bar_calendar_hide();
            self.top_bar_volume_hide();
            self.top_bar_tray_hide();
            self.top_bar_network_hide();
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
            self.top_bar_calendar_hide();
            self.top_bar_volume_hide();
            self.top_bar_tray_hide();
            self.top_bar_network_hide();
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

    /// Enumerates the Windows 11 tray overflow island off-screen, resolves
    /// icons by matching tray names against running processes/windows/pinned
    /// apps, and caches the items for the tray dropdown panel.
    fn top_bar_refresh_tray_items(&mut self) -> bool {
        let mut items = match crate::top_bar::tray::enumerate_tray_items() {
            Ok(items) => items,
            Err(error) => {
                write_diagnostic_log_entry(
                    &format!("TopBar tray enumeration failed: {error}"),
                    DiagnosticLogLevel::Warning,
                );
                return false;
            }
        };
        if items.is_empty() {
            write_diagnostic_log_entry(
                "TopBar tray enumeration returned no items",
                DiagnosticLogLevel::Warning,
            );
            return false;
        }
        let mut candidates = crate::top_bar::tray::process_icon_candidates();
        // Running window groups and pinned apps are strong name matches too.
        for group in &self.top_bar.task_groups {
            let mut keys = vec![group.key.to_lowercase()];
            if !group.title.is_empty() {
                keys.push(group.title.to_lowercase());
            }
            candidates.push((group.exe_path.clone(), keys));
        }
        for app in &self.top_bar.pinned_apps {
            if let Some(target) = app.target_path.as_ref() {
                candidates.push((target.clone(), vec![app.name.to_lowercase()]));
            }
        }
        if let Ok(current) = std::env::current_exe() {
            candidates.push((
                current.to_string_lossy().into_owned(),
                vec!["neatpane".to_owned(), "neatpane-next".to_owned()],
            ));
        }
        for item in &mut items {
            if let Some(path) = crate::top_bar::tray::known_icon_path(&item.name) {
                item.icon = self.top_bar_load_icon_bitmap(&path);
                continue;
            }
            if let Some(path) = crate::top_bar::tray::resolve_icon_path(&item.name, &candidates) {
                item.icon = self.top_bar_load_icon_bitmap(&path);
            }
        }
        // SAFETY: plain tick-count query.
        self.top_bar.tray_last_refresh_ms = unsafe { GetTickCount64() };
        self.top_bar.tray_items = items;
        true
    }

    fn top_bar_show_overflow_menu(
        &mut self,
        screen_point: POINT,
        slots: &[TopBarAppSlot],
        shown: usize,
    ) {
        let extras: Vec<TopBarAppSlot> = slots.iter().copied().skip(shown).collect();
        if extras.is_empty() {
            return;
        }
        // SAFETY: creates and destroys a temporary popup menu.
        let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
            return;
        };
        for (index, slot) in extras.iter().enumerate() {
            let label = match slot {
                TopBarAppSlot::Pinned(app_index) => self
                    .top_bar
                    .pinned_apps
                    .get(*app_index)
                    .map(|app| app.name.clone())
                    .unwrap_or_default(),
                TopBarAppSlot::Running(group_index) => self
                    .top_bar
                    .task_groups
                    .get(*group_index)
                    .map(|group| {
                        let title = if group.title.is_empty() {
                            group.key.clone()
                        } else {
                            group.title.clone()
                        };
                        if title.chars().count() > 36 {
                            format!("{}…", title.chars().take(35).collect::<String>())
                        } else {
                            title
                        }
                    })
                    .unwrap_or_default(),
            };
            if label.is_empty() {
                continue;
            }
            let wide = wide_z(&label);
            // SAFETY: appends a string item to the temporary menu.
            unsafe {
                let _ = AppendMenuW(
                    menu,
                    MF_STRING,
                    index + 1,
                    PCWSTR(wide.as_ptr()),
                );
            }
        }
        let hwnd = self.top_bar.hwnd;
        // SAFETY: displays the menu at the click point and returns the command.
        let command = unsafe {
            TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                screen_point.x,
                screen_point.y,
                Some(0),
                hwnd,
                None,
            )
        };
        // SAFETY: frees the temporary menu.
        unsafe {
            let _ = DestroyMenu(menu);
        }
        let command = command.0 as usize;
        if command == 0 {
            return;
        }
        if let Some(slot) = extras.get(command - 1).copied() {
            match slot {
                TopBarAppSlot::Pinned(app_index) => {
                    if let Some(app) = self.top_bar.pinned_apps.get(app_index) {
                        let path = app.path.clone();
                        let _ = crate::shell_launch::open_shell_path(hwnd, &path);
                    }
                }
                TopBarAppSlot::Running(group_index) => {
                    if let Some(group) = self.top_bar.task_groups.get(group_index) {
                        tasks::toggle_task_group(group);
                        self.top_bar_refresh_tasks();
                    }
                }
            }
        }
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
                        .app_rects
                        .iter()
                        .any(|rect| point_in_rect(rect, point))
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
                let layout = self.top_bar_layout();
                let slots = self.top_bar_app_slots();
                // Any click outside the tray chevron closes the dropdown.
                let on_tray_chevron = layout
                    .system_icons
                    .iter()
                    .find(|icon| icon.kind == SystemIconKind::Tray)
                    .is_some_and(|icon| point_in_rect(&icon.rect, point));
                if self.top_bar.tray_visible && !on_tray_chevron {
                    self.top_bar_tray_hide();
                }
                let on_network_icon = layout
                    .system_icons
                    .iter()
                    .find(|icon| icon.kind == SystemIconKind::Network)
                    .is_some_and(|icon| point_in_rect(&icon.rect, point));
                if self.top_bar.network_visible && !on_network_icon {
                    self.top_bar_network_hide();
                }
                if let Some(index) = layout
                    .app_rects
                    .iter()
                    .position(|rect| point_in_rect(rect, point))
                {
                    self.top_bar_calendar_hide();
                    self.top_bar_volume_hide();
                    if let Some(slot) = slots.get(index).copied() {
                        match slot {
                            TopBarAppSlot::Pinned(app_index) => {
                                if let Some(app) = self.top_bar.pinned_apps.get(app_index) {
                                    let path = app.path.clone();
                                    let _ = crate::shell_launch::open_shell_path(hwnd, &path);
                                }
                            }
                            TopBarAppSlot::Running(group_index) => {
                                if let Some(group) = self.top_bar.task_groups.get(group_index) {
                                    tasks::toggle_task_group(group);
                                    self.top_bar_refresh_tasks();
                                }
                            }
                        }
                    }
                    return LRESULT(0);
                }
                if layout
                    .overflow_rect
                    .is_some_and(|rect| point_in_rect(&rect, point))
                {
                    self.top_bar_calendar_hide();
                    self.top_bar_volume_hide();
                    let mut screen = point;
                    // SAFETY: converts the client click point to screen coords.
                    let _ = unsafe { ClientToScreen(hwnd, &mut screen) };
                    self.top_bar_show_overflow_menu(screen, &slots, layout.app_rects.len());
                    return LRESULT(0);
                }
                if point_in_rect(&layout.launcher_rect, point) {
                    self.top_bar_calendar_hide();
                    self.top_bar_volume_hide();
                    self.show_settings_window();
                    return LRESULT(0);
                }
                if let Some(icon) = layout
                    .system_icons
                    .iter()
                    .find(|icon| point_in_rect(&icon.rect, point))
                {
                    match icon.kind {
                        SystemIconKind::Volume => {
                            self.top_bar_calendar_hide();
                            self.top_bar_tray_hide();
                            self.top_bar_volume_toggle();
                        }
                        SystemIconKind::Tray => {
                            self.top_bar_tray_toggle();
                        }
                        SystemIconKind::Network => {
                            self.top_bar_calendar_hide();
                            self.top_bar_volume_hide();
                            self.top_bar_tray_hide();
                            self.top_bar_network_toggle();
                        }
                        SystemIconKind::Ime => {
                            self.top_bar_calendar_hide();
                            self.top_bar_volume_hide();
                            match crate::top_bar::ime::cycle_foreground_keyboard_layout() {
                                Ok(layout_id) => {
                                    self.top_bar.last_signature.clear();
                                    self.top_bar_invalidate();
                                    write_diagnostic_log_entry(
                                        &format!("TopBar keyboard layout -> {layout_id}"),
                                        DiagnosticLogLevel::Info,
                                    );
                                }
                                Err(error) => {
                                    write_diagnostic_log_entry(
                                        &format!("TopBar keyboard layout switch failed: {error}"),
                                        DiagnosticLogLevel::Warning,
                                    );
                                }
                            }
                        }
                    }
                    return LRESULT(0);
                }
                if layout
                    .cells
                    .iter()
                    .any(|cell| point_in_rect(&cell.rect, point))
                {
                    // Telemetry cells open NeatPane's own settings instead of
                    // jumping to taskmgr.exe or ms-settings pages.
                    self.top_bar_calendar_hide();
                    self.top_bar_volume_hide();
                    self.show_settings_window();
                    return LRESULT(0);
                }
                if layout
                    .clock_rect
                    .is_some_and(|rect| point_in_rect(&rect, point))
                {
                    self.top_bar_volume_hide();
                    self.top_bar_tray_hide();
                    self.top_bar_calendar_toggle();
                    return LRESULT(0);
                }
                LRESULT(0)
            }
            WM_MBUTTONUP => {
                let point = client_point_from_lparam(lparam);
                let layout = self.top_bar_layout();
                let slots = self.top_bar_app_slots();
                if let Some(index) = layout
                    .app_rects
                    .iter()
                    .position(|rect| point_in_rect(rect, point))
                {
                    if let Some(TopBarAppSlot::Running(group_index)) = slots.get(index).copied() {
                        if let Some(group) = self.top_bar.task_groups.get(group_index) {
                            let window = group.primary_window();
                            if tasks::close_task_window(window) {
                                self.top_bar_refresh_tasks();
                            }
                        }
                    }
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let point = client_point_from_lparam(lparam);
                let layout = self.top_bar_layout();
                let slots = self.top_bar_app_slots();
                if let Some(index) = layout
                    .app_rects
                    .iter()
                    .position(|rect| point_in_rect(rect, point))
                {
                    if let Some(TopBarAppSlot::Running(group_index)) = slots.get(index).copied() {
                        if let Some(group) = self.top_bar.task_groups.get(group_index) {
                            let window = group.primary_window();
                            let mut screen = point;
                            // SAFETY: converts the client click point to screen coords.
                            let _ = unsafe { ClientToScreen(hwnd, &mut screen) };
                            tasks::show_task_window_menu(window, screen);
                            self.top_bar_refresh_tasks();
                        }
                    }
                    return LRESULT(0);
                }
                if let Some(icon) = layout
                    .system_icons
                    .iter()
                    .find(|icon| point_in_rect(&icon.rect, point))
                {
                    if icon.kind == SystemIconKind::Volume {
                        // System sound settings are explicitly allowed on
                        // right-click for the volume entry.
                        let _ = crate::shell_launch::open_shell_path(hwnd, "ms-settings:sound");
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                // Wheel over the volume icon (or its flyout) adjusts volume.
                let mut point = screen_point_from_lparam(lparam);
                // SAFETY: converts screen to client coordinates.
                let _ = unsafe { ScreenToClient(hwnd, &mut point) };
                let layout = self.top_bar_layout();
                let over_volume = layout
                    .system_icons
                    .iter()
                    .find(|icon| icon.kind == SystemIconKind::Volume)
                    .is_some_and(|icon| point_in_rect(&icon.rect, point));
                if over_volume {
                    let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    let volume = stepped_volume(self.top_bar.volume_display.volume, delta);
                    self.top_bar_apply_volume(volume, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN => LRESULT(0),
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

fn top_bar_signature(snapshot: &TelemetrySnapshot, light: bool) -> String {
    let cpu = snapshot
        .cpu
        .map(|sample| format_percent(sample.usage_percent))
        .unwrap_or_else(|| PLACEHOLDER.to_owned());
    let memory = snapshot
        .memory
        .map(|sample| format_memory_compact_bytes(sample.used_bytes))
        .unwrap_or_else(|| PLACEHOLDER.to_owned());
    let gpu = snapshot
        .gpu
        .map(|sample| format_percent(sample.usage_percent))
        .unwrap_or_default();
    let network = snapshot
        .network
        .map(|sample| {
            format!(
                "{}|{}|{}",
                sample.connected, sample.upload_bytes_per_sec, sample.download_bytes_per_sec
            )
        })
        .unwrap_or_default();
    let volume = snapshot
        .volume
        .map(|sample| format!("{}", sample.muted))
        .unwrap_or_default();
    let battery = snapshot
        .battery
        .map(|sample| format!("{:.0}/{}", sample.percent, sample.available))
        .unwrap_or_default();
    let ime = snapshot
        .ime
        .as_ref()
        .map(|sample| sample.label.clone())
        .unwrap_or_default();
    let (time, date, center) = match snapshot.clock.as_ref() {
        Some(clock) => (
            clock.time_text.as_str(),
            clock.date_text.as_str(),
            clock.center_text.as_str(),
        ),
        None => (PLACEHOLDER, PLACEHOLDER, ""),
    };
    format!("{cpu}|{memory}|{gpu}|{network}|{volume}|{battery}|{ime}|{time}|{date}|{center}|{light}")
}

/// Compact memory label for the bar value slot, e.g. `8.92G`.
fn format_memory_compact_bytes(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    let value = bytes as f64;
    if value >= GIB {
        format!("{:.2}G", value / GIB)
    } else {
        format!("{:.0}M", value / MIB)
    }
}
