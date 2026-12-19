//! DesktopApp integration for the docked full-width Top Shell Bar.
//!
//! Owns the AppBar registration, full-width composition surface, rendering,
//! hit testing, fullscreen avoidance, emergency hotkey and cleanup.

use std::mem::ManuallyDrop;
use std::time::Instant;

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1Geometry, ID2D1Layer, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_LAYER_OPTIONS1, D2D1_LAYER_PARAMETERS1,
    D2D1_ROUNDED_RECT, D2D1_UNIT_MODE_PIXELS,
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
use windows::Win32::UI::Shell::{
    SHGetFileInfoW, SHGetImageList, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SYSICONINDEX,
    SHIL_EXTRALARGE, SHIL_JUMBO, SHIL_LARGE,
};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetTickCount64};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ};
use windows::Win32::UI::Controls::{
    IImageList, ILD_PRESERVEALPHA, ILD_TRANSPARENT, TOOLTIPS_CLASSW, TTF_ABSOLUTE, TTF_TRACK,
    TTM_ADDTOOLW, TTM_SETMAXTIPWIDTH, TTM_TRACKACTIVATE, TTM_TRACKPOSITION, TTM_UPDATETIPTEXTW,
    TTTOOLINFOW, WM_MOUSELEAVE,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, RegisterHotKey, ReleaseCapture, SetCapture, TrackMouseEvent,
    UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_SHIFT, TME_LEAVE, TRACKMOUSEEVENT, VK_CONTROL, VK_LBUTTON, VK_RBUTTON, VK_T,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, GetClassNameW, GetClientRect,
    SendMessageW,
    GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
    IsWindow, IsWindowVisible, IsZoomed, KillTimer, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, GWLP_USERDATA, HTCLIENT, HTTRANSPARENT, HWND_NOTOPMOST, HWND_TOPMOST,
    MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE,
    SW_SHOWNOACTIVATE, WM_DESTROY, WM_DPICHANGED, WM_DISPLAYCHANGE, WM_ERASEBKGND,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_LBUTTONDBLCLK, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCCREATE, WM_NCHITTEST,
    WM_CHAR, WM_KEYDOWN, WM_KILLFOCUS, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::Matrix3x2;

use crate::app::desktop_app::DesktopApp;
use crate::constants::{
    TOP_BAR_APPBAR_MESSAGE, TOP_BAR_CALENDAR_CLASS_NAME, TOP_BAR_HOTKEY_ID,
    TOP_BAR_LAUNCHER_CLASS_NAME, TOP_BAR_NETWORK_CLASS_NAME, TOP_BAR_REFRESH_INTERVAL_MS, TOP_BAR_REFRESH_MESSAGE,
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
use crate::top_bar::layout::{
    layout_top_bar, SystemIconKind, TopBarCenterKind, TopBarCellKind, TopBarLayout,
};
use crate::top_bar::menu::{show_bar_menu, BarMenuEntry};
use crate::top_bar::network::{layout_network, NetworkHover, NETWORK_MAX_ROWS};
use crate::top_bar::tasks;
use crate::top_bar::volume::{
    layout_volume, layout_volume_panel, stepped_volume, volume_from_track_x,
    volume_panel_height_dip, VOLUME_HEIGHT_DIP, VOLUME_MAX_DEVICES, VOLUME_WIDTH_DIP,
};
use crate::top_bar::pinned::PinnedApp;
use crate::top_bar::backdrop::apply_material_attributes;
use crate::top_bar::settings::{
    TopBarProviders, TASKBAR_MODE_RESERVE, TASKBAR_MODE_RESTORE, TASKBAR_MODE_TAKEOVER,
};
use crate::top_bar::theme::resolve_theme;
use crate::top_bar::wallpaper::{light_theme_for_luminance, sample_top_wallpaper_tone};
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
    fn top_bar_icon_to_bitmap(
        &self,
        hicon: windows::Win32::UI::WindowsAndMessaging::HICON,
        target_px: i32,
    ) -> Option<ID2D1Bitmap> {
        crate::utils::create_alpha_bitmap_from_icon(Some(hicon), target_px, target_px).and_then(
            |(hbitmap, _)| {
                let bitmap = self.create_d2d_bitmap_from_hbitmap(hbitmap, false);
                // SAFETY: the temporary alpha bitmap is owned here.
                unsafe {
                    let _ = DeleteObject(hbitmap.into());
                }
                bitmap.and_then(|bitmap| {
                    windows::core::Interface::cast::<ID2D1Bitmap>(&bitmap).ok()
                })
            },
        )
    }

    /// Loads an app/shell icon at the exact physical pixel size needed for
    /// the current DPI (24 DIP) from the shell image list, avoiding the old
    /// 32px → 16px double downscale.
    fn top_bar_load_icon_bitmap(&self, path: &str) -> Option<ID2D1Bitmap> {
        let wide = wide_z(path);
        let target_px = crate::top_bar::layout::pinned_icon_size_px(self.top_bar.dpi).max(16);
        let mut info = SHFILEINFOW::default();
        // SAFETY: path is NUL-terminated and `info` is writable.
        let indexed = unsafe {
            SHGetFileInfoW(
                PCWSTR(wide.as_ptr()),
                FILE_FLAGS_AND_ATTRIBUTES(0),
                Some(&mut info),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_SYSICONINDEX,
            )
        };
        if indexed != 0 && info.iIcon >= 0 {
            let flags = ILD_TRANSPARENT.0 | ILD_PRESERVEALPHA.0;
            for size in [SHIL_JUMBO, SHIL_EXTRALARGE, SHIL_LARGE] {
                // SAFETY: shell image list query; the COM interface is owned here.
                let Ok(image_list) = (unsafe { SHGetImageList::<IImageList>(size as i32) }) else {
                    continue;
                };
                // SAFETY: COM call on a live image list; the icon is owned here.
                let Ok(hicon) = (unsafe { image_list.GetIcon(info.iIcon, flags) }) else {
                    continue;
                };
                if hicon.0.is_null() {
                    continue;
                }
                let created = self.top_bar_icon_to_bitmap(hicon, target_px);
                // SAFETY: icon returned by GetIcon is owned here.
                unsafe {
                    let _ = DestroyIcon(hicon);
                }
                if created.is_some() {
                    return created;
                }
            }
        }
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
        if info.hIcon.0.is_null() {
            return None;
        }
        let created = self.top_bar_icon_to_bitmap(info.hIcon, target_px);
        // SAFETY: icon returned by SHGetFileInfoW is owned here.
        unsafe {
            let _ = DestroyIcon(info.hIcon);
        }
        created
    }

    fn top_bar_load_pinned_apps(&mut self) {
        let hidden = &self.top_bar.settings.hidden_pinned;
        let mut specs: Vec<(String, String)> = crate::top_bar::pinned::load_pinned_shortcuts()
            .into_iter()
            .filter(|(_, path)| {
                if hidden.iter().any(|item| item.eq_ignore_ascii_case(path)) {
                    return false;
                }
                !crate::top_bar::pinned::resolve_shortcut_target(path).is_some_and(|target| {
                    hidden.iter().any(|item| item.eq_ignore_ascii_case(&target))
                })
            })
            .collect();
        for exe in &self.top_bar.settings.extra_pinned {
            let already = specs.iter().any(|(_, path)| {
                path.eq_ignore_ascii_case(exe)
                    || crate::top_bar::pinned::resolve_shortcut_target(path)
                        .is_some_and(|target| target.eq_ignore_ascii_case(exe))
            });
            if already || exe.trim().is_empty() {
                continue;
            }
            let name = std::path::Path::new(exe)
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| exe.clone());
            specs.push((name, exe.clone()));
        }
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
            crate::top_bar::layout::TopBarCenterKind::from_setting(
                &self.top_bar.settings.center_mode,
            ),
            self.top_bar.settings.clock_show_seconds,
        )
    }

    fn top_bar_island_rect(&self) -> Option<RECT> {
        if !self.top_bar.island.is_active()
            || self.top_bar.fullscreen_hidden
            || self.top_bar.emergency_hidden
        {
            return None;
        }
        let layout = self.top_bar_layout();
        crate::top_bar::island::island_rect(
            layout.center_slot_rect,
            self.top_bar.dpi,
            &self.top_bar.island.title,
            &self.top_bar.island.detail,
            self.top_bar.island.progress,
        )
    }

    fn top_bar_island_show(
        &mut self,
        kind: crate::top_bar::island::IslandKind,
        title: impl Into<String>,
        detail: impl Into<String>,
        progress: Option<f32>,
        duration_ms: u64,
    ) {
        if self.top_bar.fullscreen_hidden || self.top_bar.emergency_hidden {
            return;
        }
        // SAFETY: plain tick-count query.
        let now_ms = unsafe { GetTickCount64() };
        if self
            .top_bar
            .island
            .show(kind, title, detail, progress, now_ms, duration_ms)
        {
            self.refresh_top_bar_hit_rects();
            self.top_bar_invalidate();
        }
    }

    fn top_bar_island_dismiss(&mut self) {
        if self.top_bar.island.dismiss() {
            self.refresh_top_bar_hit_rects();
            self.top_bar_invalidate();
        }
    }

    fn top_bar_island_copy_notice(&mut self, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let compact: String = trimmed.chars().take(30).collect();
        let detail = if trimmed.chars().count() > 30 {
            format!("{compact}…")
        } else {
            compact
        };
        self.top_bar_island_show(
            crate::top_bar::island::IslandKind::Clipboard,
            "已复制到剪贴板",
            detail,
            None,
            crate::top_bar::island::ISLAND_DURATION_MS,
        );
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
        let tokens = self.top_bar.popup_tokens();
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
        let mut surface = tokens.popup_surface_rgba;
        if !self.top_bar.calendar_backdrop.is_available() {
            let boost = if tokens.light { 0.06 } else { 0.05 };
            surface[3] = (surface[3] + boost).min(0.98);
        }
        // Shared PopupTheme: 8 px radius, opaque frosted fill, 1 px border.
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            full,
            dip_to_px(8, dpi) as f32,
            color(surface, 1.0),
            color(tokens.popup_border_rgba, 1.0),
            dip_to_px(1, dpi).max(1) as f32,
        );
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
        let y = bar_rect.bottom + dip_to_px(6, dpi);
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
            let ex_style = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP;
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
            apply_material_attributes(created_hwnd, self.top_bar.popup_tokens().light);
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
        let calendar_hwnd = self.top_bar.calendar_hwnd;
        if window_valid(calendar_hwnd) {
            // SAFETY: focuses the flyout so Esc and focus-loss dismissal work.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(calendar_hwnd);
            }
        }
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

    /// Closes every flyout immediately when the foreground window changes to
    /// an unrelated window (Alt+Tab, clicking another app, desktop, etc.).
    fn top_bar_foreground_tick(&mut self) {
        // SAFETY: plain foreground window query.
        let foreground = unsafe { GetForegroundWindow() };
        if foreground.0 == self.top_bar.last_foreground_hwnd.0 {
            return;
        }
        let previous = self.top_bar.last_foreground_hwnd;
        self.top_bar.last_foreground_hwnd = foreground;
        let _ = previous;
        let ours = foreground.0.is_null()
            || foreground == self.top_bar.hwnd
            || foreground == self.top_bar.calendar_hwnd
            || foreground == self.top_bar.volume_hwnd
            || foreground == self.top_bar.tray_hwnd
            || foreground == self.top_bar.network_hwnd
            || foreground == self.top_bar.launcher_hwnd;
        if ours || self.top_bar.launcher_menu_open || self.top_bar.tray_menu_open {
            return;
        }
        self.top_bar_calendar_hide();
        self.top_bar_volume_hide();
        self.top_bar_tray_hide();
        self.top_bar_network_hide();
        self.top_bar_launcher_hide();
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
            WM_KEYDOWN => {
                if wparam.0 as u32 == 0x1B {
                    self.top_bar_calendar_hide();
                }
                LRESULT(0)
            }
            WM_KILLFOCUS => {
                if self.top_bar.calendar_visible {
                    self.top_bar_calendar_hide();
                }
                LRESULT(0)
            }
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
        let tokens = self.top_bar.popup_tokens();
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
        let mut surface = tokens.popup_surface_rgba;
        if !self.top_bar.volume_backdrop.is_available() {
            let boost = if tokens.light { 0.06 } else { 0.05 };
            surface[3] = (surface[3] + boost).min(0.98);
        }
        let radius = dip_to_px(8, dpi) as f32;
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            full,
            radius,
            color(surface, 1.0),
            color(tokens.popup_border_rgba, 1.0),
            dip_to_px(1, dpi).max(1) as f32,
        );
        let panel = layout_volume_panel(
            width,
            height,
            dpi,
            self.top_bar.volume_display.volume,
            self.top_bar.volume_display.muted,
            self.top_bar.volume_devices.len(),
        );
        let layout = panel.slider;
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
            color(tokens.popup_surface_rgba, 0.95),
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
        // Output device list.
        self.draw_d2d_filled_rectangle(
            target,
            panel.divider_rect,
            color(tokens.vertical_divider_rgba, 1.0),
            transparent,
        );
        let row_pad = dip_to_px(10, dpi);
        if self.top_bar.volume_devices.is_empty() {
            if let Some(row) = panel.device_rects.first() {
                self.draw_d2d_text_ellipsis(
                    target,
                    "未检测到输出设备",
                    *row,
                    Some(&formats.title),
                    muted_color,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    true,
                );
            }
        }
        for (row, device) in panel
            .device_rects
            .iter()
            .take(VOLUME_MAX_DEVICES)
            .zip(self.top_bar.volume_devices.iter())
        {
            let is_default = !self.top_bar.volume_default_id.is_empty()
                && device.id.eq_ignore_ascii_case(&self.top_bar.volume_default_id);
            if is_default {
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    *row,
                    dip_to_px(4, dpi) as f32,
                    color(tokens.hover_tint_rgba, 1.0),
                    transparent,
                    0.0,
                );
            }
            let mut text_rect = RECT {
                left: row.left + row_pad,
                right: row.right - row_pad,
                top: row.top,
                bottom: row.bottom,
            };
            if is_default {
                let check_w = dip_to_px(18, dpi);
                let check_rect = RECT {
                    left: row.right - row_pad - check_w,
                    right: row.right - row_pad,
                    top: row.top,
                    bottom: row.bottom,
                };
                self.draw_d2d_text_ellipsis(
                    target,
                    "\u{E73E}",
                    check_rect,
                    Some(&formats.glyph),
                    color(tokens.accent_rgba, 0.95),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    false,
                );
                text_rect.right = check_rect.left - dip_to_px(4, dpi);
            }
            self.draw_d2d_text_ellipsis(
                target,
                &device.name,
                text_rect,
                Some(&formats.value),
                if is_default { text_color } else { color(tokens.muted_rgba, 0.95) },
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
        }
        // Footer: system sound settings link.
        self.draw_d2d_text_ellipsis(
            target,
            "声音设置 ›",
            panel.footer_rect,
            Some(&formats.title),
            muted_color,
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
        let height = dip_to_px(
            volume_panel_height_dip(self.top_bar.volume_devices.len()),
            dpi,
        );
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
            apply_material_attributes(created_hwnd, self.top_bar.popup_tokens().light);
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
        self.top_bar.volume_devices = crate::top_bar::audio::list_output_devices();
        self.top_bar.volume_default_id = crate::top_bar::audio::default_output_device_id();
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
        let title = if muted { "已静音" } else { "已取消静音" };
        self.top_bar_island_show(
            crate::top_bar::island::IslandKind::Status,
            title,
            "",
            None,
            crate::top_bar::island::ISLAND_DURATION_MS,
        );
    }

    fn top_bar_volume_apply_point(&mut self, point: POINT) {
        let width = self.top_bar.volume_surface_width.max(1) as i32;
        let dpi = self.top_bar.volume_dpi.max(96);
        let panel = layout_volume_panel(
            width,
            dip_to_px(VOLUME_HEIGHT_DIP, dpi),
            dpi,
            self.top_bar.volume_display.volume,
            self.top_bar.volume_display.muted,
            self.top_bar.volume_devices.len(),
        );
        let volume = volume_from_track_x(panel.slider.track_rect, point.x);
        self.top_bar_apply_volume(volume, false);
    }

    fn top_bar_volume_click(&mut self, point: POINT) {
        let width = self.top_bar.volume_surface_width.max(1) as i32;
        let height = self.top_bar.volume_surface_height.max(1) as i32;
        let dpi = self.top_bar.volume_dpi.max(96);
        let panel = layout_volume_panel(
            width,
            height,
            dpi,
            self.top_bar.volume_display.volume,
            self.top_bar.volume_display.muted,
            self.top_bar.volume_devices.len(),
        );
        let layout = panel.slider;
        if point_in_rect(&layout.mute_rect, point) {
            self.top_bar_volume_toggle_mute();
        } else if point_in_rect(&layout.track_rect, point)
            || point_in_rect(&layout.knob_rect, point)
        {
            self.top_bar_volume_apply_point(point);
        } else if point_in_rect(&panel.footer_rect, point) {
            let hwnd = self.top_bar.hwnd;
            let _ = crate::shell_launch::open_shell_path(hwnd, "ms-settings:sound");
            self.top_bar_volume_hide();
        } else if let Some(index) = panel
            .device_rects
            .iter()
            .position(|row| point_in_rect(row, point))
        {
            if let Some(device) = self.top_bar.volume_devices.get(index).cloned() {
                if let Err(error) =
                    crate::top_bar::audio::set_default_output_device(&device.id)
                {
                    write_diagnostic_log_entry(
                        &format!("TopBar switch output device failed: {error}"),
                        DiagnosticLogLevel::Warning,
                    );
                } else {
                    self.top_bar.volume_default_id = device.id.clone();
                    self.top_bar.volume_display =
                        crate::telemetry::providers::volume::read_default_volume()
                            .unwrap_or(self.top_bar.volume_display);
                    self.top_bar.volume_ui_until_ms = unsafe { GetTickCount64() } + 1500;
                    let _ = self.render_top_bar_volume_frame();
                }
            }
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
            WM_KEYDOWN => {
                if wparam.0 as u32 == 0x1B {
                    self.top_bar_volume_hide();
                }
                LRESULT(0)
            }
            WM_KILLFOCUS => {
                if self.top_bar.volume_visible && !self.top_bar.volume_dragging {
                    self.top_bar_volume_hide();
                }
                LRESULT(0)
            }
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
                let dpi = self.top_bar.volume_dpi.max(96);
                let layout = layout_volume(
                    width,
                    dip_to_px(VOLUME_HEIGHT_DIP, dpi),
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
        let tokens = self.top_bar.popup_tokens();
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
        let mut surface = tokens.popup_surface_rgba;
        if !self.top_bar.tray_backdrop.is_available() {
            let boost = if tokens.light { 0.06 } else { 0.05 };
            surface[3] = (surface[3] + boost).min(0.98);
        }
        let radius = dip_to_px(8, dpi) as f32;
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            full,
            radius,
            color(surface, 1.0),
            color(tokens.popup_border_rgba, 1.0),
            dip_to_px(1, dpi).max(1) as f32,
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
        let icon_pad = dip_to_px(11, dpi);
        let label_gap = dip_to_px(4, dpi);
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
                left: tile.left + dip_to_px(4, dpi),
                top: icon_rect.bottom + label_gap,
                right: tile.right - dip_to_px(4, dpi),
                bottom: tile.bottom - dip_to_px(5, dpi),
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
            let ex_style = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP;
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
            apply_material_attributes(created_hwnd, self.top_bar.popup_tokens().light);
        }
        self.top_bar_calendar_hide();
        self.top_bar_volume_hide();
        self.top_bar.tray_visible = true;
        self.top_bar.tray_hover = None;
        self.top_bar_tray_tooltip_ensure();
        if !self.top_bar_tray_position() {
            self.top_bar_tray_hide();
            return;
        }
        let _ = self.render_top_bar_tray_frame();
        let tray_hwnd = self.top_bar.tray_hwnd;
        if window_valid(tray_hwnd) {
            // SAFETY: focuses the dropdown so Esc and focus-loss dismissal work.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(tray_hwnd);
            }
        }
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
        self.top_bar.tray_tooltip_tile = None;
        self.top_bar_tray_tooltip_deactivate();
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
        let tooltip = self.top_bar.tray_tooltip_hwnd;
        self.top_bar.tray_tooltip_hwnd = HWND::default();
        self.top_bar.tray_tooltip_registered = false;
        self.top_bar.tray_tooltip_tile = None;
        if window_valid(tooltip) {
            // SAFETY: destroys the tooltip window owned by this app.
            unsafe {
                let _ = DestroyWindow(tooltip);
            }
        }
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

    fn top_bar_tray_tooltip_ensure(&mut self) {
        if window_valid(self.top_bar.tray_tooltip_hwnd) {
            return;
        }
        // SAFETY: creates a manually-tracked native tooltip window.
        let created = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST,
                TOOLTIPS_CLASSW,
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(self.instance),
                None,
            )
        };
        let Ok(tooltip) = created else {
            return;
        };
        self.top_bar.tray_tooltip_hwnd = tooltip;
        self.top_bar.tray_tooltip_registered = false;
        let max_width = dip_to_px(340, self.top_bar.dpi);
        // SAFETY: plain tooltip configuration message.
        unsafe {
            let _ = SendMessageW(
                tooltip,
                TTM_SETMAXTIPWIDTH,
                Some(WPARAM(0),),
                Some(LPARAM(max_width as isize),),
            );
        }
    }

    fn tray_tooltip_info(&self, text: *mut u16) -> TTTOOLINFOW {
        TTTOOLINFOW {
            cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
            uFlags: TTF_TRACK | TTF_ABSOLUTE,
            hwnd: self.top_bar.tray_hwnd,
            uId: 1,
            lpszText: windows::core::PWSTR(text),
            ..Default::default()
        }
    }

    fn top_bar_tray_tooltip_deactivate(&mut self) {
        let tooltip = self.top_bar.tray_tooltip_hwnd;
        if !window_valid(tooltip) || !self.top_bar.tray_tooltip_registered {
            return;
        }
        let mut info = self.tray_tooltip_info(std::ptr::null_mut());
        // SAFETY: hides the manual tracking tooltip for the tray window tool.
        unsafe {
            let _ = SendMessageW(
                tooltip,
                TTM_TRACKACTIVATE,
                Some(WPARAM(0),),
                Some(LPARAM((&mut info as *mut TTTOOLINFOW) as isize),),
            );
        }
    }

    fn top_bar_tray_tooltip_update(&mut self, hovered: Option<usize>) {
        if hovered == self.top_bar.tray_tooltip_tile {
            return;
        }
        self.top_bar.tray_tooltip_tile = hovered;
        self.top_bar_tray_tooltip_ensure();
        let tooltip = self.top_bar.tray_tooltip_hwnd;
        if !window_valid(tooltip) {
            return;
        }
        let Some(index) = hovered else {
            self.top_bar_tray_tooltip_deactivate();
            return;
        };
        let Some(item) = self.top_bar.tray_items.get(index) else {
            self.top_bar_tray_tooltip_deactivate();
            return;
        };
        let text = item
            .name
            .trim()
            .trim_start_matches('\u{200b}')
            .trim()
            .to_string();
        if text.is_empty() {
            self.top_bar_tray_tooltip_deactivate();
            return;
        }
        let mut wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let mut info = self.tray_tooltip_info(wide.as_mut_ptr());
        // SAFETY: the tooltip copies the string synchronously during the call.
        unsafe {
            if !self.top_bar.tray_tooltip_registered {
                let _ = SendMessageW(
                    tooltip,
                    TTM_ADDTOOLW,
                    Some(WPARAM(0),),
                    Some(LPARAM((&mut info as *mut TTTOOLINFOW) as isize),),
                );
                self.top_bar.tray_tooltip_registered = true;
            }
            let _ = SendMessageW(
                tooltip,
                TTM_UPDATETIPTEXTW,
                Some(WPARAM(0),),
                Some(LPARAM((&mut info as *mut TTTOOLINFOW) as isize),),
            );
        }
        let width = self.top_bar.tray_surface_width.max(1) as i32;
        let height = self.top_bar.tray_surface_height.max(1) as i32;
        let dpi = self.top_bar.tray_dpi.max(96);
        let tiles = crate::top_bar::tray::layout_tray_tiles(
            width,
            height,
            dpi,
            self.top_bar.tray_items.len(),
        );
        let Some(tile) = tiles.get(index).copied() else {
            return;
        };
        let mut anchor = POINT {
            x: tile.left,
            y: tile.bottom + dip_to_px(4, dpi),
        };
        let tray_hwnd = self.top_bar.tray_hwnd;
        if window_valid(tray_hwnd) {
            // SAFETY: converts the tile anchor to screen coordinates.
            let _ = unsafe { ClientToScreen(tray_hwnd, &mut anchor) };
        }
        let lparam = (((anchor.y as u32) & 0xFFFF) << 16) | ((anchor.x as u32) & 0xFFFF);
        // SAFETY: positions and activates the manual tracking tooltip.
        unsafe {
            let _ = SendMessageW(
                tooltip,
                TTM_TRACKPOSITION,
                Some(WPARAM(0),),
                Some(LPARAM(lparam as isize),),
            );
            let _ = SendMessageW(
                tooltip,
                TTM_TRACKACTIVATE,
                Some(WPARAM(1),),
                Some(LPARAM((&mut info as *mut TTTOOLINFOW) as isize),),
            );
        }
    }

    fn top_bar_tray_invoke_index(&mut self, index: usize) {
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
                if let Some(item) = fresh
                    .iter()
                    .find(|item| crate::top_bar::tray::normalize_tray_name(&item.name)
                        == crate::top_bar::tray::normalize_tray_name(&name))
                {
                    invoked = crate::top_bar::tray::invoke_element(&item.element).is_ok();
                }
            }
        }
        if !invoked {
            write_diagnostic_log_entry("TopBar tray invoke failed", DiagnosticLogLevel::Warning);
        }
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
        self.top_bar_tray_invoke_index(index);
    }

    fn top_bar_tray_show_menu(&mut self, screen_point: POINT, tile: Option<usize>) {
        let dark_locked = self.top_bar.settings.popup_dark_material;
        let mut entries = Vec::new();
        if let Some(index) = tile {
            if let Some(item) = self.top_bar.tray_items.get(index) {
                let label = crate::top_bar::tray::tray_display_label(&item.name);
                entries.push(BarMenuEntry::info(label));
                entries.push(BarMenuEntry::item(1, "打开"));
                entries.push(BarMenuEntry::separator());
            }
        }
        entries.push(BarMenuEntry::item(10, "刷新托盘"));
        entries.push(BarMenuEntry::item(11, "托盘设置"));
        entries.push(BarMenuEntry::separator());
        entries.push(BarMenuEntry::checked(12, "弹层深色磨砂", dark_locked));
        let hwnd = self.top_bar.tray_hwnd;
        self.top_bar.tray_menu_open = true;
        let command = show_bar_menu(hwnd, screen_point, &entries);
        self.top_bar.tray_menu_open = false;
        match command {
            1 => {
                if let Some(index) = tile {
                    self.top_bar_tray_hide();
                    self.top_bar_tray_invoke_index(index);
                }
            }
            10 => {
                self.top_bar.tray_last_refresh_ms = 0;
                let _ = self.top_bar_refresh_tray_items();
                if self.top_bar.tray_visible {
                    let _ = self.top_bar_tray_position();
                    let _ = self.render_top_bar_tray_frame();
                }
            }
            11 => {
                let bar_hwnd = self.top_bar.hwnd;
                let _ = crate::shell_launch::open_shell_path(bar_hwnd, "ms-settings:taskbar");
            }
            12 => {
                self.top_bar_mutate_settings(|settings| {
                    settings.popup_dark_material = !settings.popup_dark_material;
                });
                if self.top_bar.tray_visible {
                    let _ = self.render_top_bar_tray_frame();
                }
            }
            _ => {}
        }
        if let Some(hwnd_tray) = Some(self.top_bar.tray_hwnd) {
            if self.top_bar.tray_visible && window_valid(hwnd_tray) {
                // SAFETY: restores focus so Esc dismissal keeps working.
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd_tray);
                }
            }
        }
    }

    fn top_bar_tray_right_click(&mut self, point: POINT) {
        let width = self.top_bar.tray_surface_width.max(1) as i32;
        let height = self.top_bar.tray_surface_height.max(1) as i32;
        let dpi = self.top_bar.tray_dpi.max(96);
        let tiles = crate::top_bar::tray::layout_tray_tiles(
            width,
            height,
            dpi,
            self.top_bar.tray_items.len(),
        );
        let tile = tiles.iter().position(|rect| point_in_rect(rect, point));
        let mut screen = point;
        let hwnd = self.top_bar.tray_hwnd;
        // SAFETY: converts the client click point to screen coordinates.
        let _ = unsafe { ClientToScreen(hwnd, &mut screen) };
        self.top_bar_tray_show_menu(screen, tile);
    }

    unsafe fn handle_top_bar_tray_message(
        &mut self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            WM_KEYDOWN => {
                if wparam.0 as u32 == 0x1B {
                    self.top_bar_tray_hide();
                }
                LRESULT(0)
            }
            WM_KILLFOCUS => {
                if self.top_bar.tray_visible && !self.top_bar.tray_menu_open {
                    self.top_bar_tray_hide();
                }
                LRESULT(0)
            }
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
                    self.top_bar_tray_tooltip_update(hovered);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                self.top_bar.tray_tooltip_tile = None;
                self.top_bar_tray_tooltip_deactivate();
                if self.top_bar.tray_hover.take().is_some() && self.top_bar.tray_visible {
                    let _ = self.render_top_bar_tray_frame();
                }
                LRESULT(0)
            }
            WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                let point = client_point_from_lparam(lparam);
                self.top_bar_tray_click(point);
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let point = client_point_from_lparam(lparam);
                self.top_bar_tray_right_click(point);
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
        let tokens = self.top_bar.popup_tokens();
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
        let mut surface = tokens.popup_surface_rgba;
        if !self.top_bar.network_backdrop.is_available() {
            let boost = if tokens.light { 0.06 } else { 0.05 };
            surface[3] = (surface[3] + boost).min(0.98);
        }
        let radius = dip_to_px(8, dpi) as f32;
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            full,
            radius,
            color(surface, 1.0),
            color(tokens.popup_border_rgba, 1.0),
            dip_to_px(1, dpi).max(1) as f32,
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
            apply_material_attributes(created_hwnd, self.top_bar.popup_tokens().light);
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
            WM_KEYDOWN => {
                if wparam.0 as u32 == 0x1B && self.top_bar.network_visible {
                    if self.top_bar.network_password_mode {
                        self.top_bar_network_cancel_password();
                    } else {
                        self.top_bar_network_hide();
                    }
                }
                LRESULT(0)
            }
            WM_KILLFOCUS => {
                if self.top_bar.network_visible {
                    self.top_bar_network_hide();
                }
                LRESULT(0)
            }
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
        self.apply_top_bar_settings(new);
    }

    /// Persists and applies a settings change made from bar context menus.
    fn top_bar_mutate_settings(&mut self, mutate: impl FnOnce(&mut crate::top_bar::settings::TopBarSettings)) {
        let mut next = self.top_bar.settings.clone();
        mutate(&mut next);
        next.normalize();
        if next.enabled && next.taskbar_mode == TASKBAR_MODE_RESTORE {
            next.taskbar_mode = TASKBAR_MODE_RESERVE.to_owned();
        }
        if next.taskbar_mode == TASKBAR_MODE_RESTORE {
            next.enabled = false;
        }
        next.save();
        self.apply_top_bar_settings(next);
    }

    fn apply_top_bar_settings(&mut self, new: crate::top_bar::settings::TopBarSettings) {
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
        let material_changed = new.popup_dark_material != old.popup_dark_material;
        let theme_changed = new.theme != old.theme;
        let layout_changed = new.show_pinned_apps != old.show_pinned_apps
            || new.item_order != old.item_order
            || new.center_mode != old.center_mode
            || new.clock_show_seconds != old.clock_show_seconds;
        let pinned_changed =
            new.extra_pinned != old.extra_pinned || new.hidden_pinned != old.hidden_pinned;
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
        if theme_changed || material_changed {
            let _ = self.top_bar_refresh_theme(true);
        }
        if monitor_changed || height_changed || taskbar_changed {
            let _ = self.top_bar_reposition();
        }
        if pinned_changed {
            self.top_bar_load_pinned_apps();
            self.refresh_top_bar_hit_rects();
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
                VK_T.0 as u32,
            )
        };
        if result.is_ok() {
            self.top_bar.hotkey_registered = true;
            write_diagnostic_log_entry(
                "TopBar emergency hotkey registered (Ctrl+Alt+Shift+T)",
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
        self.top_bar_launcher_shutdown();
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
        let stale = self
            .top_bar
            .last_wallpaper_probe
            .map(|probe| probe.elapsed().as_secs() >= 20)
            .unwrap_or(true);
        if force_wallpaper_probe || stale {
            self.top_bar.last_wallpaper_probe = Some(Instant::now());
            let tone = sample_top_wallpaper_tone();
            self.top_bar.wallpaper_luma = tone.map(|tone| tone.luminance);
            self.top_bar.wallpaper_busy = tone.map(|tone| tone.busyness()).unwrap_or(0.0);
            self.top_bar.wallpaper_light = self.top_bar.wallpaper_luma.map(light_theme_for_luminance);
        }
        let follow_light = self.is_light_content_theme();
        let system_light = crate::app::app_context_commands::is_windows_app_light_theme_enabled();
        let tokens = resolve_theme(
            &mode,
            follow_light,
            system_light,
            self.top_bar.wallpaper_light,
        );
        let old_popup = if self.top_bar.settings.popup_dark_material {
            crate::top_bar::theme::ThemeTokens::dark()
        } else {
            self.top_bar.tokens
        };
        let changed = tokens != self.top_bar.tokens;
        let popup_tokens = if self.top_bar.settings.popup_dark_material {
            crate::top_bar::theme::ThemeTokens::dark()
        } else {
            tokens
        };
        let popup_changed = popup_tokens != old_popup;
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
        if window_valid(hwnd) && self.top_bar.last_popup_material_light != Some(popup_tokens.light) {
            for popup in [
                self.top_bar.calendar_hwnd,
                self.top_bar.volume_hwnd,
                self.top_bar.tray_hwnd,
                self.top_bar.network_hwnd,
                self.top_bar.launcher_hwnd,
            ] {
                if window_valid(popup) {
                    apply_material_attributes(popup, popup_tokens.light);
                }
            }
            self.top_bar.last_popup_material_light = Some(popup_tokens.light);
        }
        let refresh_popups = changed || popup_changed;
        if refresh_popups && self.top_bar.calendar_visible {
            let _ = self.render_top_bar_calendar_frame();
        }
        if refresh_popups && self.top_bar.volume_visible {
            let _ = self.render_top_bar_volume_frame();
        }
        if refresh_popups && self.top_bar.tray_visible {
            let _ = self.render_top_bar_tray_frame();
        }
        if refresh_popups && self.top_bar.network_visible {
            let _ = self.render_top_bar_network_frame();
        }
        if refresh_popups && self.top_bar.launcher_visible {
            let _ = self.render_top_bar_launcher_frame();
        }
        changed || popup_changed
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
        if let Some(island) = self.top_bar_island_rect() {
            self.top_bar.cell_rects.push(island);
        }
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
            // Icons are extracted at exact physical pixels for the DPI.
            self.top_bar.task_icons.clear();
            self.top_bar_load_pinned_apps();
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
        if self.top_bar.launcher_visible {
            let _ = self.top_bar_launcher_position();
            let _ = self.render_top_bar_launcher_frame();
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

    fn draw_top_bar_rounded_bitmap(
        &self,
        target: &ID2D1RenderTarget,
        bitmap: &ID2D1Bitmap,
        dest: D2D_RECT_F,
        radius: f32,
        opacity: f32,
    ) {
        let Some(factory) = self.d2d_factory.as_ref() else {
            // SAFETY: bitmap belongs to the active D2D device context.
            let _ = unsafe {
                target.DrawBitmap(
                    bitmap,
                    Some(&dest),
                    opacity,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                )
            };
            return;
        };
        let rounded = D2D1_ROUNDED_RECT {
            rect: dest,
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: plain factory geometry creation.
        let Ok(geometry) = (unsafe { factory.CreateRoundedRectangleGeometry(&rounded) }) else {
            // SAFETY: bitmap belongs to the active D2D device context.
            let _ = unsafe {
                target.DrawBitmap(
                    bitmap,
                    Some(&dest),
                    opacity,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                )
            };
            return;
        };
        let parameters = D2D1_LAYER_PARAMETERS1 {
            contentBounds: dest,
            geometricMask: ManuallyDrop::new(geometry.cast::<ID2D1Geometry>().ok()),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: 1.0,
            layerOptions: D2D1_LAYER_OPTIONS1::default(),
            ..Default::default()
        };
        let Ok(context) = target.cast::<windows::Win32::Graphics::Direct2D::ID2D1DeviceContext>() else {
            // SAFETY: bitmap belongs to the active D2D device context.
            let _ = unsafe {
                target.DrawBitmap(
                    bitmap,
                    Some(&dest),
                    opacity,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                )
            };
            return;
        };
        // SAFETY: the layer parameters reference `geometry`, which outlives
        // the paired PushLayer/PopLayer calls.
        unsafe {
            context.PushLayer(&parameters, None::<&ID2D1Layer>);
            let _ = target.DrawBitmap(
                bitmap,
                Some(&dest),
                opacity,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
            context.PopLayer();
        }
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
        let layout = self.top_bar_layout();
        let Some(formats) = self.top_bar.formats.as_ref() else {
            return;
        };
        let backdrop_available = self.top_bar.backdrop.is_available();
        let busy = self.top_bar.wallpaper_busy.clamp(0.0, 1.0);

        // Full-width frosted tint over the composition blur. Busy or very
        // bright wallpaper areas raise local opacity and receive a faint scrim
        // so icons and text never fight the background. When blur is
        // unavailable, fall back to a clean near-opaque surface while keeping
        // capsules/borders defined.
        let mut surface = if backdrop_available {
            tokens.surface_rgba
        } else {
            tokens.fallback_surface_rgba
        };
        if backdrop_available && busy > 0.01 {
            surface[3] = (surface[3] + 0.16 * busy).min(0.84);
        }
        self.draw_d2d_filled_rectangle(target, bar, color(surface, 1.0), transparent);
        if backdrop_available && busy > 0.01 {
            let mut scrim = tokens.scrim_rgba;
            scrim[3] *= 0.35 + 0.65 * busy;
            self.draw_d2d_filled_rectangle(target, bar, color(scrim, 1.0), transparent);
        }
        // 1 px bottom hairline flush with the bar's bottom edge.
        let divider = RECT {
            left: bar.left,
            top: (bar.bottom - 1).max(bar.top),
            right: bar.right,
            bottom: bar.bottom,
        };
        self.draw_d2d_filled_rectangle(target, divider, color(tokens.divider_rgba, 1.0), transparent);

        let snapshot = self
            .top_bar
            .hub
            .as_ref()
            .map(TelemetryHub::snapshot)
            .unwrap_or_default();

        let cpu_text = snapshot
            .cpu
            .map(|sample| format_percent(sample.usage_percent))
            .unwrap_or_else(|| PLACEHOLDER.to_string());
        let memory_text = snapshot
            .memory
            .map(|sample| format_memory_compact_bytes(sample.used_bytes))
            .unwrap_or_else(|| PLACEHOLDER.to_string());
        let gpu_text = snapshot
            .gpu
            .map(|sample| format_percent(sample.usage_percent))
            .unwrap_or_else(|| PLACEHOLDER.to_string());
        let (network_up_text, network_down_text) = match snapshot.network.as_ref() {
            Some(sample) if sample.connected => (
                format!("↑{}", format_rate_compact(sample.upload_bytes_per_sec)),
                format!("↓{}", format_rate_compact(sample.download_bytes_per_sec)),
            ),
            Some(_) => ("↑—".to_string(), "↓—".to_string()),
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
                    "AC".to_string()
                }
            })
            .unwrap_or_else(|| PLACEHOLDER.to_string());
        let ime_text = snapshot
            .ime
            .as_ref()
            .map(|sample| sample.label.clone())
            .unwrap_or_else(|| PLACEHOLDER.to_string());
        let (time_text, date_text, center_text) = match snapshot.clock.as_ref() {
            Some(clock) => (
                clock.time_text.clone(),
                clock.date_text.clone(),
                clock.center_text.clone(),
            ),
            None => (
                PLACEHOLDER.to_string(),
                PLACEHOLDER.to_string(),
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
        let label_color = color(tokens.muted_rgba, 0.74);
        let icon_color = color(tokens.icon_rgba, 0.80);
        let launcher_ink = color(tokens.icon_rgba, 0.74);

        let hairline = dip_to_px(1, dpi) as f32;
        let capsule_border = color(tokens.capsule_border_rgba, 1.0);

        // ── Left anchor: 28x28 target with a 24 DIP line glyph, no plate ──
        let slot_radius = dip_to_px(8, dpi) as f32;
        if self.top_bar.launcher_visible {
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                layout.launcher_rect,
                slot_radius,
                color(tokens.active_tint_rgba, 0.65),
                transparent,
                0.0,
            );
        }

        // Hover micro-tint: 8 DIP radius, 140 ms fade, no outline, drawn above
        // capsule backgrounds and below icons/text.
        if let Some(hover_index) = self.top_bar.hover_cell {
            if self.top_bar.hover_progress > 0.01 {
                if let Some(rect) = self.top_bar.cell_rects.get(hover_index).copied() {
                    let progress = self.top_bar.hover_progress;
                    self.draw_d2d_rounded_rectangle_stroke_impl(
                        target,
                        rect,
                        slot_radius,
                        color(tokens.hover_tint_rgba, progress),
                        transparent,
                        0.0,
                    );
                }
            }
        }

        // Monochrome line-work launcher glyph: stroke icon, no debug frame.
        let launch_icon = layout.launcher_icon_rect;
        let stroke_w = (dip_to_px(2, dpi) as f32) * 0.62;
        let cell_gap = dip_to_px(3, dpi).max(1);
        let pane_w = (launch_icon.right - launch_icon.left - cell_gap) / 2;
        let pane_h = (launch_icon.bottom - launch_icon.top - cell_gap) / 2;
        let pane_radius = dip_to_px(2, dpi) as f32;
        for row in 0..2 {
            for col in 0..2 {
                let left = launch_icon.left + col * (pane_w + cell_gap);
                let top = launch_icon.top + row * (pane_h + cell_gap);
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    RECT {
                        left,
                        top,
                        right: left + pane_w,
                        bottom: top + pane_h,
                    },
                    pane_radius,
                    transparent,
                    launcher_ink,
                    stroke_w,
                );
            }
        }

        // ── Left app strip: 24 DIP icons directly on the frosted bar ─────
        let icon_size = dip_to_px(24, dpi).max(8);
        let icon_radius = dip_to_px(5, dpi) as f32;
        let indicator_h = dip_to_px(2, dpi).max(2);
        let active_w = dip_to_px(12, dpi).max(8);
        let dot_w = dip_to_px(4, dpi).max(2);
        let slots = self.top_bar_app_slots();
        for (slot, rect) in slots.iter().zip(layout.app_rects.iter()) {
            let (bitmap, running, active) = match slot {
                TopBarAppSlot::Pinned(index) => (
                    self.top_bar
                        .pinned_apps
                        .get(*index)
                        .and_then(|app| app.icon.as_ref()),
                    false,
                    false,
                ),
                TopBarAppSlot::Running(index) => (
                    self.top_bar
                        .task_groups
                        .get(*index)
                        .and_then(|group| self.top_bar.task_icons.get(&group.key))
                        .and_then(|icon| icon.as_ref()),
                    true,
                    self.top_bar
                        .task_groups
                        .get(*index)
                        .is_some_and(|group| group.active),
                ),
            };
            let window_count = match slot {
                TopBarAppSlot::Running(index) => self
                    .top_bar
                    .task_groups
                    .get(*index)
                    .map(|group| group.windows.len())
                    .unwrap_or(1),
                TopBarAppSlot::Pinned(_) => 1,
            };
            if active {
                // Active slot gets only a very faint highlight, no plate.
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    *rect,
                    slot_radius,
                    color(tokens.active_tint_rgba, 0.55),
                    transparent,
                    0.0,
                );
            }
            let left = rect.left + (rect.right - rect.left - icon_size) / 2;
            let top = rect.top + (rect.bottom - rect.top - icon_size) / 2;
            if let Some(bitmap) = bitmap {
                let dest = D2D_RECT_F {
                    left: left as f32,
                    top: top as f32,
                    right: (left + icon_size) as f32,
                    bottom: (top + icon_size) as f32,
                };
                self.draw_top_bar_rounded_bitmap(target, bitmap, dest, icon_radius, 1.0);
            } else {
                let pad = dip_to_px(4, dpi);
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    RECT {
                        left: rect.left + pad,
                        top: rect.top + pad,
                        right: rect.right - pad,
                        bottom: rect.bottom - pad,
                    },
                    dip_to_px(5, dpi) as f32,
                    color(tokens.hover_tint_rgba, 0.9),
                    transparent,
                    0.0,
                );
            }
            if active {
                let x = rect.left + (rect.right - rect.left - active_w) / 2;
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    RECT {
                        left: x,
                        top: rect.bottom - indicator_h,
                        right: x + active_w,
                        bottom: rect.bottom,
                    },
                    indicator_h as f32 / 2.0,
                    color(tokens.accent_rgba, 0.92),
                    transparent,
                    0.0,
                );
            } else if running {
                let x = rect.left + (rect.right - rect.left - dot_w) / 2;
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    RECT {
                        left: x,
                        top: rect.bottom - indicator_h,
                        right: x + dot_w,
                        bottom: rect.bottom,
                    },
                    indicator_h as f32 / 2.0,
                    color(tokens.muted_rgba, 0.85),
                    transparent,
                    0.0,
                );
            }
            if window_count > 1 {
                // Minimal multi-window badge in the top-right corner.
                let badge = dip_to_px(12, dpi).max(10);
                let inset = dip_to_px(1, dpi);
                let badge_rect = RECT {
                    left: rect.right - badge - inset,
                    top: rect.top + inset,
                    right: rect.right - inset,
                    bottom: rect.top + inset + badge,
                };
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    badge_rect,
                    badge as f32 / 2.0,
                    color(tokens.accent_rgba, 0.88),
                    transparent,
                    0.0,
                );
                let label = if window_count > 9 {
                    "9+".to_string()
                } else {
                    window_count.to_string()
                };
                self.draw_d2d_text_ellipsis(
                    target,
                    &label,
                    badge_rect,
                    Some(&formats.ime_badge),
                    D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 1.0,
                    },
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    false,
                );
            }
        }
        // Standard expand chevron glyph replaces the old text/dot overflow.
        if let Some(overflow) = layout.overflow_rect {
            self.draw_d2d_text_ellipsis(
                target,
                "\u{E70D}",
                overflow,
                Some(&formats.expand),
                icon_color,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
        }

        // ── Center: elastic dynamic island (hidden by default) ───────────
        let island_rect = self.top_bar_island_rect();
        if let (Some(rect), Some(kind)) = (island_rect, self.top_bar.island.kind) {
            let mut fill = tokens.island_surface_rgba;
            if !backdrop_available {
                fill[3] = (fill[3] + 0.20).min(0.92);
            }
            let island_radius = dip_to_px(crate::top_bar::island::ISLAND_RADIUS_DIP, dpi) as f32;
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                rect,
                island_radius,
                color(fill, 1.0),
                capsule_border,
                hairline,
            );
            let pad_x = dip_to_px(crate::top_bar::island::ISLAND_PAD_X_DIP, dpi);
            let icon_px = dip_to_px(16, dpi);
            let icon_rect = RECT {
                left: rect.left + pad_x,
                top: rect.top + (rect.bottom - rect.top - icon_px) / 2,
                right: rect.left + pad_x + icon_px,
                bottom: rect.top + (rect.bottom - rect.top - icon_px) / 2 + icon_px,
            };
            self.draw_d2d_text_ellipsis(
                target,
                kind.glyph(),
                icon_rect,
                Some(&formats.glyph),
                color(tokens.icon_rgba, 0.86),
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
            let text_left = icon_rect.right + dip_to_px(8, dpi);
            let text_right = (rect.right - pad_x).max(text_left);
            let title_w = ((self.top_bar.island.title.chars().count() as i32)
                * 8
                * dpi as i32
                / 96)
                .clamp(dip_to_px(32, dpi), dip_to_px(180, dpi));
            let detail = self.top_bar.island.detail.trim();
            let title_right = if detail.is_empty() {
                text_right
            } else {
                (text_left + title_w).min(text_right)
            };
            let title_rect = RECT {
                left: text_left,
                right: title_right,
                top: rect.top,
                bottom: rect.bottom,
            };
            self.draw_d2d_text_ellipsis(
                target,
                &self.top_bar.island.title,
                title_rect,
                Some(&formats.value),
                text_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
            if !detail.is_empty() {
                let detail_left = title_right + dip_to_px(8, dpi);
                if detail_left + dip_to_px(24, dpi) <= text_right {
                    let detail_rect = RECT {
                        left: detail_left,
                        right: text_right,
                        top: rect.top,
                        bottom: rect.bottom,
                    };
                    self.draw_d2d_text_ellipsis(
                        target,
                        detail,
                        detail_rect,
                        Some(&formats.title),
                        color(tokens.muted_rgba, 0.82),
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        true,
                    );
                }
            }
            if let Some(progress) = self.top_bar.island.progress {
                let pad = dip_to_px(12, dpi);
                let thickness = dip_to_px(2, dpi).max(2);
                let track = RECT {
                    left: rect.left + pad,
                    right: (rect.right - pad).max(rect.left + pad),
                    top: rect.bottom - thickness - dip_to_px(2, dpi),
                    bottom: rect.bottom - dip_to_px(2, dpi),
                };
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    track,
                    thickness as f32 / 2.0,
                    color(tokens.divider_rgba, 0.9),
                    transparent,
                    0.0,
                );
                let width = track.right - track.left;
                let fill_w = (width as f32 * progress.clamp(0.0, 1.0)).round() as i32;
                if fill_w > 0 {
                    self.draw_d2d_rounded_rectangle_stroke_impl(
                        target,
                        RECT {
                            right: track.left + fill_w,
                            ..track
                        },
                        thickness as f32 / 2.0,
                        color(tokens.accent_rgba, 0.92),
                        transparent,
                        0.0,
                    );
                }
            }
        } else if let Some(center_rect) = layout.center_text_rect {
            let center_kind = TopBarCenterKind::from_setting(&self.top_bar.settings.center_mode);
            let clock_text = match snapshot.clock.as_ref() {
                Some(clock) => {
                    let time = if self.top_bar.settings.clock_show_seconds {
                        clock.time_seconds_text.as_str()
                    } else {
                        clock.time_text.as_str()
                    };
                    if clock.center_text.is_empty() {
                        time.to_string()
                    } else {
                        format!("{}  {}", clock.center_text, time)
                    }
                }
                None => format!("{center_text}  {time_text}"),
            };
            let text = match center_kind {
                TopBarCenterKind::None => String::new(),
                TopBarCenterKind::Clock => clock_text,
                TopBarCenterKind::ActiveWindow => snapshot
                    .active_window
                    .as_ref()
                    .map(|sample| sample.title.trim().to_string())
                    .unwrap_or_default(),
            };
            if !text.is_empty() {
                self.draw_d2d_text_ellipsis(
                    target,
                    &text,
                    center_rect,
                    Some(&formats.center),
                    color(tokens.text_rgba, 0.82),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    false,
                );
            }
        }

        // ── Right: hardware telemetry, directly on the bar glass ──────────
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
                label_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
            let value_color = if placeholder { label_color } else { text_color };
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

        // ── Right: system status, plain glyphs on glass (no white block) ──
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
                    // Plain text 中 / EN, no background frame; same weight and
                    // baseline as the surrounding status items.
                    self.draw_d2d_text_ellipsis(
                        target,
                        &ime_text,
                        icon.rect,
                        Some(&formats.value),
                        color(tokens.text_rgba, 0.88),
                        DWRITE_TEXT_ALIGNMENT_CENTER,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        false,
                    );
                }
            }
        }

        // ── Right: clock, fixed right margin, aligned time + date ─────────
        if layout.clock_rect.is_some() {
            let value_color = if clock_placeholder { label_color } else { color(tokens.text_rgba, 0.94) };
            let time_display = snapshot
                .clock
                .as_ref()
                .map(|clock| {
                    if self.top_bar.settings.clock_show_seconds {
                        clock.time_seconds_text.as_str()
                    } else {
                        clock.time_text.as_str()
                    }
                })
                .unwrap_or(time_text.as_str());
            self.draw_d2d_text_ellipsis(
                target,
                time_display,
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
                color(tokens.text_rgba, 0.60),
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
        self.top_bar_foreground_tick();
        self.top_bar_calendar_tick();
        self.top_bar_volume_tick();
        self.top_bar_tray_tick();
        self.top_bar_network_tick();
        self.top_bar_launcher_tick();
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
        if self.top_bar.island.expire_if_due(now_ms) {
            self.refresh_top_bar_hit_rects();
            dirty = true;
        }
        let media_key = snapshot
            .media
            .as_ref()
            .filter(|media| media.has_session && !media.title.trim().is_empty())
            .map(|media| format!("{}|{}|{}", media.title, media.artist, media.playing))
            .unwrap_or_default();
        if media_key != self.top_bar.last_media_key {
            self.top_bar.last_media_key = media_key;
            if let Some(media) = snapshot.media.as_ref() {
                if media.has_session
                    && !media.title.trim().is_empty()
                    && !self.top_bar.fullscreen_hidden
                    && !self.top_bar.emergency_hidden
                {
                    let detail = if !media.artist.trim().is_empty() {
                        media.artist.clone()
                    } else if media.playing {
                        "正在播放".to_string()
                    } else {
                        "已暂停".to_string()
                    };
                    self.top_bar_island_show(
                        crate::top_bar::island::IslandKind::Media,
                        media.title.clone(),
                        detail,
                        None,
                        crate::top_bar::island::ISLAND_DURATION_MS,
                    );
                    dirty = true;
                }
            }
        }
        let signature = top_bar_signature(&snapshot, self.top_bar.tokens.light, self.top_bar.settings.clock_show_seconds);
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
            self.top_bar.island.dismiss();
            self.refresh_top_bar_hit_rects();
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
            self.top_bar.island.dismiss();
            self.refresh_top_bar_hit_rects();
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
            let mut resolved_path: Option<String> = None;
            if let Some(path) = crate::top_bar::tray::known_icon_path(&item.name) {
                resolved_path = Some(path);
            } else if let Some(path) =
                crate::top_bar::tray::resolve_icon_path(&item.name, &candidates)
            {
                resolved_path = Some(path);
            }
            if let Some(path) = resolved_path {
                item.icon = self.top_bar_load_icon_bitmap(&path);
                item.owner_key = path.to_lowercase();
            } else {
                item.owner_key = crate::top_bar::tray::normalize_tray_name(&item.name);
            }
        }
        // Strict dedup: key is (owner exe path / normalized owner, icon uid).
        // When the icon uid is missing, fall back to the owner + display label
        // so duplicate "微信" rows from stale XAML elements never appear.
        let mut seen_keys: std::collections::HashSet<String> = std::collections::HashSet::new();
        items.retain(|item| {
            let owner = item.owner_key.to_lowercase();
            let label = crate::top_bar::tray::tray_display_label(&item.name).to_lowercase();
            let uid = if item.icon_uid.is_empty() {
                format!("label:{label}")
            } else {
                format!("uid:{}", item.icon_uid)
            };
            let key = format!("{owner}|{uid}");
            let label_key = format!("{owner}|name:{label}");
            seen_keys.insert(key) && seen_keys.insert(label_key)
        });
        // SAFETY: plain tick-count query.
        self.top_bar.tray_last_refresh_ms = unsafe { GetTickCount64() };
        self.top_bar.tray_items = items;
        true
    }

    fn top_bar_slot_label(&self, slot: TopBarAppSlot) -> String {
        match slot {
            TopBarAppSlot::Pinned(index) => self
                .top_bar
                .pinned_apps
                .get(index)
                .map(|app| app.name.clone())
                .unwrap_or_default(),
            TopBarAppSlot::Running(index) => self
                .top_bar
                .task_groups
                .get(index)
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
        }
    }

    fn top_bar_is_pinned_path(&self, path: &str) -> bool {
        self.top_bar.settings.extra_pinned.iter().any(|item| item.eq_ignore_ascii_case(path))
            || self.top_bar.pinned_apps.iter().any(|app| {
                app.path.eq_ignore_ascii_case(path)
                    || app
                        .target_path
                        .as_ref()
                        .is_some_and(|target| target.eq_ignore_ascii_case(path))
            })
    }

    fn top_bar_open_new_instance(&mut self, slot: TopBarAppSlot) {
        let hwnd = self.top_bar.hwnd;
        let path = match slot {
            TopBarAppSlot::Pinned(index) => self
                .top_bar
                .pinned_apps
                .get(index)
                .map(|app| app.path.clone())
                .unwrap_or_default(),
            TopBarAppSlot::Running(index) => self
                .top_bar
                .task_groups
                .get(index)
                .map(|group| group.exe_path.clone())
                .unwrap_or_default(),
        };
        if !path.is_empty() {
            let _ = crate::shell_launch::open_shell_path(hwnd, &path);
        }
    }

    fn top_bar_pin_slot(&mut self, slot: TopBarAppSlot) {
        if let TopBarAppSlot::Running(index) = slot {
            if let Some(group) = self.top_bar.task_groups.get(index) {
                let path = group.exe_path.clone();
                if !path.is_empty() {
                    self.top_bar_mutate_settings(|settings| {
                        if !settings
                            .extra_pinned
                            .iter()
                            .any(|item| item.eq_ignore_ascii_case(&path))
                        {
                            settings.extra_pinned.push(path);
                        }
                    });
                }
            }
        }
    }

    fn top_bar_unpin_slot(&mut self, slot: TopBarAppSlot) {
        match slot {
            TopBarAppSlot::Pinned(index) => {
                let Some(app) = self.top_bar.pinned_apps.get(index) else {
                    return;
                };
                let path = app.path.clone();
                let target = app.target_path.clone().unwrap_or_default();
                self.top_bar_mutate_settings(|settings| {
                    settings
                        .extra_pinned
                        .retain(|item| !item.eq_ignore_ascii_case(&path));
                    if !settings.extra_pinned.iter().any(|item| item.eq_ignore_ascii_case(&target)) {
                        settings.extra_pinned.retain(|item| {
                            !(!target.is_empty() && item.eq_ignore_ascii_case(&target))
                        });
                    }
                    if !settings.hidden_pinned.iter().any(|item| item.eq_ignore_ascii_case(&path)) {
                        settings.hidden_pinned.push(path.clone());
                    }
                });
            }
            TopBarAppSlot::Running(index) => {
                if let Some(group) = self.top_bar.task_groups.get(index) {
                    let path = group.exe_path.clone();
                    self.top_bar_mutate_settings(|settings| {
                        settings.extra_pinned.retain(|item| !item.eq_ignore_ascii_case(&path));
                        settings.hidden_pinned.push(path);
                    });
                }
            }
        }
    }

    /// Right-click menu on an app strip slot (and the overflow list).
    fn top_bar_show_app_menu(&mut self, screen_point: POINT, slot: TopBarAppSlot) {
        let running = matches!(slot, TopBarAppSlot::Running(_));
        let pinned = self.top_bar_is_pinned_path(&match slot {
            TopBarAppSlot::Pinned(index) => self
                .top_bar
                .pinned_apps
                .get(index)
                .map(|app| app.path.clone())
                .unwrap_or_default(),
            TopBarAppSlot::Running(index) => self
                .top_bar
                .task_groups
                .get(index)
                .map(|group| group.exe_path.clone())
                .unwrap_or_default(),
        });
        let mut entries = Vec::new();
        if running {
            entries.push(BarMenuEntry::item(1, "切换 / 还原"));
        } else {
            entries.push(BarMenuEntry::item(8, "打开"));
        }
        entries.push(BarMenuEntry::item(2, "新建窗口"));
        entries.push(BarMenuEntry::separator());
        if pinned {
            entries.push(BarMenuEntry::item(4, "取消固定"));
        } else if running {
            entries.push(BarMenuEntry::item(3, "固定到顶栏"));
        }
        if running {
            entries.push(BarMenuEntry::separator());
            entries.push(BarMenuEntry::item(5, "最小化全部"));
            entries.push(BarMenuEntry::item(6, "关闭窗口"));
            entries.push(BarMenuEntry::item(7, "关闭所有窗口"));
        }
        let hwnd = self.top_bar.hwnd;
        let command = show_bar_menu(hwnd, screen_point, &entries);
        match command {
            1 => {
                if let TopBarAppSlot::Running(index) = slot {
                    if let Some(group) = self.top_bar.task_groups.get(index) {
                        tasks::activate_task_window(group.primary_window());
                        self.top_bar_refresh_tasks();
                    }
                }
            }
            2 => self.top_bar_open_new_instance(slot),
            3 => self.top_bar_pin_slot(slot),
            4 => self.top_bar_unpin_slot(slot),
            5 => {
                if let TopBarAppSlot::Running(index) = slot {
                    let windows = self
                        .top_bar
                        .task_groups
                        .get(index)
                        .map(|group| group.windows.clone())
                        .unwrap_or_default();
                    for window in windows {
                        let _ = crate::app::dock_platform_helpers::request_dock_window_minimize(window);
                    }
                    self.top_bar_refresh_tasks();
                }
            }
            6 => {
                if let TopBarAppSlot::Running(index) = slot {
                    if let Some(group) = self.top_bar.task_groups.get(index) {
                        let _ = tasks::close_task_window(group.primary_window());
                        self.top_bar_refresh_tasks();
                    }
                }
            }
            7 => {
                if let TopBarAppSlot::Running(index) = slot {
                    let windows = self
                        .top_bar
                        .task_groups
                        .get(index)
                        .map(|group| group.windows.clone())
                        .unwrap_or_default();
                    for window in windows {
                        let _ = tasks::close_task_window(window);
                    }
                    self.top_bar_refresh_tasks();
                }
            }
            8 => {
                if let TopBarAppSlot::Pinned(index) = slot {
                    if let Some(app) = self.top_bar.pinned_apps.get(index) {
                        let path = app.path.clone();
                        let _ = crate::shell_launch::open_shell_path(hwnd, &path);
                    }
                }
            }
            _ => {}
        }
    }

    pub(crate) unsafe extern "system" fn top_bar_launcher_wnd_proc(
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
            return unsafe { app.handle_top_bar_launcher_message(hwnd, message, wparam, lparam) };
        }
        // SAFETY: default handling before the app pointer exists.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    fn top_bar_launcher_visible_headers(&self) -> Vec<Option<crate::top_bar::launcher::LauncherGroup>> {
        crate::top_bar::launcher::launcher_visible_headers(
            &self.top_bar.launcher_entries,
            &self.top_bar.launcher_results,
            self.top_bar.launcher_scroll,
            crate::top_bar::launcher::LAUNCHER_MAX_HEIGHT_DIP,
        )
    }

    fn top_bar_launcher_visible_count(&self) -> usize {
        self.top_bar_launcher_visible_headers().len()
    }

    fn top_bar_launcher_layout(
        &self,
        width: i32,
        height: i32,
        dpi: u32,
    ) -> crate::top_bar::launcher::LauncherLayout {
        let headers = self.top_bar_launcher_visible_headers();
        crate::top_bar::launcher::layout_launcher_grouped(width, height, dpi, &headers)
    }

    fn top_bar_launcher_apply_filter(&mut self) {
        let results = crate::top_bar::launcher::filter_launcher_entries(
            &self.top_bar.launcher_entries,
            &self.top_bar.launcher_query,
            &self.top_bar.launcher_usage,
        );
        self.top_bar.launcher_results = results;
        self.top_bar.launcher_selected = 0;
        self.top_bar.launcher_scroll = 0;
    }

    fn top_bar_launcher_scan_start_menu() -> Vec<(String, String, String)> {
        use crate::top_bar::launcher::{is_noise_path, is_noise_shortcut_name};
        fn visit(
            dir: &std::path::Path,
            depth: u32,
            seen_titles: &mut std::collections::HashSet<String>,
            out: &mut Vec<(String, String, String)>,
        ) {
            if depth > 3 || out.len() >= 240 {
                return;
            }
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    visit(&path, depth + 1, seen_titles, out);
                } else if path
                    .extension()
                    .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("lnk"))
                {
                    let Some(name) = path
                        .file_stem()
                        .map(|stem| stem.to_string_lossy().into_owned())
                    else {
                        continue;
                    };
                    let shortcut = path.to_string_lossy().into_owned();
                    if is_noise_shortcut_name(&name) || is_noise_path(&shortcut) {
                        continue;
                    }
                    let title_key = name.to_lowercase();
                    let title_key = title_key.trim();
                    if title_key.is_empty() || !seen_titles.insert(title_key.to_string()) {
                        continue;
                    }
                    // Resolve .lnk targets so debug/temp leftovers and broken
                    // shortcuts can be dropped; UWP entries resolve to None.
                    let target = crate::top_bar::pinned::resolve_shortcut_target(&shortcut);
                    if let Some(target_path) = target.as_ref() {
                        if target_path.eq_ignore_ascii_case(&shortcut) {
                            continue;
                        }
                        if is_noise_path(target_path) {
                            continue;
                        }
                        if !std::path::Path::new(target_path).exists() {
                            continue;
                        }
                    }
                    let subtitle = target.unwrap_or_else(|| shortcut.clone());
                    out.push((name, shortcut, subtitle));
                }
            }
        }
        let mut out = Vec::new();
        let mut seen_titles = std::collections::HashSet::new();
        if let Some(appdata) = std::env::var_os("APPDATA") {
            visit(
                &std::path::Path::new(&appdata)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
                0,
                &mut seen_titles,
                &mut out,
            );
        }
        if let Some(programdata) = std::env::var_os("PROGRAMDATA") {
            visit(
                &std::path::Path::new(&programdata)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
                0,
                &mut seen_titles,
                &mut out,
            );
        }
        out.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        out.truncate(240);
        out
    }

    fn top_bar_launcher_build_entries(&mut self) {
        use crate::top_bar::launcher::{
            command_entries, is_noise_path, is_noise_shortcut_name, LauncherAction, LauncherEntry,
            LauncherKind,
        };
        let mut entries: Vec<LauncherEntry> = Vec::new();
        let mut seen_keys: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut push = |entry: LauncherEntry, entries: &mut Vec<LauncherEntry>| {
            let key = entry.icon_key();
            if seen_keys.insert(key) {
                entries.push(entry);
            }
        };
        // Recent launches first.
        for path in self.top_bar.launcher_recent.clone() {
            if !std::path::Path::new(&path).exists() || is_noise_path(&path) {
                continue;
            }
            let name = std::path::Path::new(&path)
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone());
            if is_noise_shortcut_name(&name) {
                continue;
            }
            let subtitle = crate::top_bar::pinned::resolve_shortcut_target(&path)
                .unwrap_or_else(|| path.clone());
            push(
                LauncherEntry {
                    title: name,
                    subtitle,
                    kind: LauncherKind::Recent,
                    action: LauncherAction::Launch(path),
                },
                &mut entries,
            );
        }
        // Pinned apps.
        for app in &self.top_bar.pinned_apps {
            if is_noise_path(&app.path) {
                continue;
            }
            push(
                LauncherEntry {
                    title: app.name.clone(),
                    subtitle: app
                        .target_path
                        .clone()
                        .unwrap_or_else(|| app.path.clone()),
                    kind: LauncherKind::App,
                    action: LauncherAction::Launch(app.path.clone()),
                },
                &mut entries,
            );
        }
        // Running window groups come next.
        for group in &self.top_bar.task_groups {
            if group.exe_path.is_empty() || is_noise_path(&group.exe_path) {
                continue;
            }
            let title = if group.title.is_empty() {
                group.key.clone()
            } else {
                group.title.clone()
            };
            push(
                LauncherEntry {
                    title,
                    subtitle: group.exe_path.clone(),
                    kind: LauncherKind::App,
                    action: LauncherAction::Activate {
                        exe_path: group.exe_path.clone(),
                        title: group.title.clone(),
                    },
                },
                &mut entries,
            );
        }
        // Quick commands & power actions shown right after the pinned/running apps.
        for entry in command_entries() {
            push(entry, &mut entries);
        }
        // Installed Start Menu shortcuts & UWP app entries.
        for (name, path, subtitle) in Self::top_bar_launcher_scan_start_menu() {
            push(
                LauncherEntry {
                    title: name,
                    subtitle,
                    kind: LauncherKind::App,
                    action: LauncherAction::Launch(path),
                },
                &mut entries,
            );
        }
        // Preload a bounded set of icons so opening stays snappy.
        let mut icons: std::collections::HashMap<String, Option<ID2D1Bitmap>> =
            std::collections::HashMap::new();
        for entry in entries.iter().take(64) {
            let key = entry.icon_key();
            if icons.contains_key(&key) {
                continue;
            }
            let icon = match &entry.action {
                LauncherAction::Launch(path) => {
                    let from_pinned = self
                        .top_bar
                        .pinned_apps
                        .iter()
                        .find(|app| app.path.eq_ignore_ascii_case(path))
                        .and_then(|app| app.icon.clone());
                    from_pinned.or_else(|| {
                        let target = crate::top_bar::pinned::resolve_shortcut_target(path)
                            .unwrap_or_else(|| path.clone());
                        self.top_bar_load_icon_bitmap(&target)
                    })
                }
                LauncherAction::Activate { exe_path, .. } => self
                    .top_bar
                    .task_groups
                    .iter()
                    .find(|group| group.exe_path.eq_ignore_ascii_case(exe_path))
                    .and_then(|group| self.top_bar.task_icons.get(&group.key).cloned())
                    .flatten(),
                _ => None,
            };
            icons.insert(key, icon);
        }
        self.top_bar.launcher_icons = icons;
        self.top_bar.launcher_entries = entries;
        self.top_bar_launcher_apply_filter();
    }

    fn top_bar_launcher_icon_for(&self, entry: &crate::top_bar::launcher::LauncherEntry) -> Option<ID2D1Bitmap> {
        self.top_bar
            .launcher_icons
            .get(&entry.icon_key())
            .cloned()
            .flatten()
    }

    fn top_bar_launcher_ensure_surface(&mut self) -> bool {
        let hwnd = self.top_bar.launcher_hwnd;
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
        if self.top_bar.launcher_surface.is_some()
            && self.top_bar.launcher_surface_width == width
            && self.top_bar.launcher_surface_height == height
        {
            return true;
        }
        let Some(device) = self.dcomp_device.clone() else {
            return false;
        };
        if self.top_bar.launcher_target.is_none() {
            // SAFETY: creates the composition target for the launcher.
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
            self.top_bar.launcher_target = Some(target);
            self.top_bar.launcher_visual = Some(visual);
        }
        // SAFETY: creates the premultiplied composition surface.
        let Ok(surface) = (unsafe {
            device.CreateSurface(
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )
        }) else {
            return false;
        };
        let Some(visual) = self.top_bar.launcher_visual.as_ref() else {
            return false;
        };
        // SAFETY: binds the surface to the launcher visual.
        if unsafe { visual.SetContent(&surface) }.is_err() {
            return false;
        }
        self.top_bar.launcher_surface = Some(surface);
        self.top_bar.launcher_surface_width = width;
        self.top_bar.launcher_surface_height = height;
        // SAFETY: commits the live composition device.
        let _ = unsafe { self.commit_composition_frame() };
        true
    }

    fn render_top_bar_launcher_frame(&mut self) -> bool {
        let _ = self.ensure_top_bar_formats();
        if !self.top_bar_launcher_ensure_surface() {
            return false;
        }
        let Some(surface) = self.top_bar.launcher_surface.clone() else {
            return false;
        };
        let width = self.top_bar.launcher_surface_width as i32;
        let height = self.top_bar.launcher_surface_height as i32;
        let dpi = self.top_bar.launcher_dpi.max(96);
        if self.top_bar.launcher_backdrop.is_available() {
            let blur = (self.top_bar.tokens.blur_radius * dpi as f32 / 96.0).clamp(8.0, 48.0);
            let frame = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            let backdrop = &mut self.top_bar.launcher_backdrop;
            backdrop.begin_frame(true);
            backdrop.add_panel(frame, dip_to_px(10, dpi) as f32, blur);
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
            self.draw_top_bar_launcher_content(&target, width, height, dpi);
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

    fn draw_top_bar_launcher_content(
        &self,
        target: &ID2D1RenderTarget,
        width: i32,
        height: i32,
        dpi: u32,
    ) {
        use crate::top_bar::launcher::LauncherKind;
        let tokens = self.top_bar.popup_tokens();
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
        let mut surface = tokens.popup_surface_rgba;
        if !self.top_bar.launcher_backdrop.is_available() {
            let boost = if tokens.light { 0.04 } else { 0.04 };
            surface[3] = (surface[3] + boost).min(0.96);
        }
        let radius = dip_to_px(10, dpi) as f32;
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            full,
            radius,
            color(surface, 1.0),
            color(tokens.popup_border_rgba, 0.9),
            dip_to_px(1, dpi).max(1) as f32,
        );
        let Some(formats) = self.top_bar.formats.as_ref() else {
            return;
        };
        let text_color = color(tokens.text_rgba, 1.0);
        let layout = self.top_bar_launcher_layout(width, height, dpi);
        let row_count = layout.row_count;
        let hairline = dip_to_px(1, dpi).max(1) as f32;

        // Search field: borderless, integrated into the frosted panel; only a
        // faint bottom hairline separates it from the results.
        self.draw_d2d_text_ellipsis(
            target,
            "\u{E721}",
            layout.search_icon_rect,
            Some(&formats.glyph),
            color(tokens.icon_rgba, 0.72),
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        );
        if self.top_bar.launcher_query.is_empty() {
            self.draw_d2d_text_ellipsis(
                target,
                "搜索应用、窗口与命令…",
                layout.search_text_rect,
                Some(&formats.value),
                color(tokens.muted_rgba, 0.82),
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
        } else {
            let query_text = format!("{}|", self.top_bar.launcher_query);
            self.draw_d2d_text_ellipsis(
                target,
                &query_text,
                layout.search_text_rect,
                Some(&formats.value),
                text_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
            self.draw_d2d_text_ellipsis(
                target,
                "\u{E711}",
                layout.clear_rect,
                Some(&formats.glyph),
                color(tokens.icon_rgba, 0.66),
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
        }
        let sep_y = layout.search_rect.bottom;
        self.draw_d2d_filled_rectangle(
            target,
            RECT {
                left: layout.search_rect.left,
                right: layout.search_rect.right,
                top: sep_y,
                bottom: sep_y + hairline as i32,
            },
            color(tokens.divider_rgba, 0.72),
            transparent,
        );

        if self.top_bar.launcher_results.is_empty() {
            self.draw_d2d_text_ellipsis(
                target,
                "没有匹配的结果",
                layout.list_rect,
                Some(&formats.value),
                color(tokens.muted_rgba, 0.76),
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
        }
        let icon_px = dip_to_px(crate::top_bar::launcher::LAUNCHER_ICON_DIP, dpi).max(8);
        let row_pad = dip_to_px(12, dpi);
        let tag_h = dip_to_px(20, dpi);
        let tag_w = dip_to_px(40, dpi);
        for visible_index in 0..row_count {
            if let (Some(header_rect), Some(group)) = (
                layout.headers[visible_index],
                layout.header_kinds[visible_index],
            ) {
                let header_text_rect = RECT {
                    left: header_rect.left + row_pad,
                    right: header_rect.right - row_pad,
                    top: header_rect.top,
                    bottom: header_rect.bottom,
                };
                self.draw_d2d_text_ellipsis(
                    target,
                    group.label(),
                    header_text_rect,
                    Some(&formats.label),
                    color(tokens.muted_rgba, 0.72),
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    false,
                );
            }
            let result_index = self.top_bar.launcher_scroll + visible_index;
            let Some(entry_index) = self.top_bar.launcher_results.get(result_index).copied() else {
                break;
            };
            let Some(entry) = self.top_bar.launcher_entries.get(entry_index) else {
                break;
            };
            let row = layout.rows[visible_index];
            let selected = result_index == self.top_bar.launcher_selected;
            if selected {
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    row,
                    dip_to_px(6, dpi) as f32,
                    color(tokens.hover_tint_rgba, 0.62),
                    transparent,
                    0.0,
                );
            }
            let icon_rect = RECT {
                left: row.left + row_pad,
                top: row.top + (row.bottom - row.top - icon_px) / 2,
                right: row.left + row_pad + icon_px,
                bottom: row.top + (row.bottom - row.top - icon_px) / 2 + icon_px,
            };
            if let Some(bitmap) = self.top_bar_launcher_icon_for(entry) {
                let dest = D2D_RECT_F {
                    left: icon_rect.left as f32,
                    top: icon_rect.top as f32,
                    right: icon_rect.right as f32,
                    bottom: icon_rect.bottom as f32,
                };
                // SAFETY: bitmap belongs to the active D2D device context.
                unsafe {
                    let _ = target.DrawBitmap(
                        &bitmap,
                        Some(&dest),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                }
            } else {
                let badge = match entry.kind {
                    LauncherKind::Power => "\u{E7E8}",
                    LauncherKind::Command => "\u{E756}",
                    _ => "\u{E756}",
                };
                self.draw_d2d_text_ellipsis(
                    target,
                    badge,
                    icon_rect,
                    Some(&formats.glyph),
                    color(tokens.icon_rgba, 0.72),
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    false,
                );
            }
            // Compact source tag at the row tail (应用 / 窗口 / 远程 / 命令 / 电源).
            let tag_rect = RECT {
                left: row.right - row_pad - tag_w,
                right: row.right - row_pad,
                top: row.top + (row.bottom - row.top - tag_h) / 2,
                bottom: row.top + (row.bottom - row.top - tag_h) / 2 + tag_h,
            };
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                tag_rect,
                dip_to_px(5, dpi) as f32,
                color(tokens.hover_tint_rgba, 0.78),
                transparent,
                0.0,
            );
            self.draw_d2d_text_ellipsis(
                target,
                entry.source_tag(),
                tag_rect,
                Some(&formats.label),
                color(tokens.muted_rgba, 0.86),
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
            let text_left = icon_rect.right + dip_to_px(10, dpi);
            let text_right = (tag_rect.left - dip_to_px(8, dpi)).max(text_left);
            let mid = row.top + (row.bottom - row.top) / 2;
            if selected {
                if let Some(path) = entry.hover_path() {
                    let title_rect = RECT {
                        left: text_left,
                        right: text_right,
                        top: row.top + dip_to_px(4, dpi),
                        bottom: mid + dip_to_px(1, dpi),
                    };
                    self.draw_d2d_text_ellipsis(
                        target,
                        &entry.title,
                        title_rect,
                        Some(&formats.value),
                        text_color,
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        true,
                    );
                    let path_rect = RECT {
                        left: text_left,
                        right: text_right,
                        top: mid - dip_to_px(1, dpi),
                        bottom: row.bottom - dip_to_px(4, dpi),
                    };
                    self.draw_d2d_text_ellipsis(
                        target,
                        path,
                        path_rect,
                        Some(&formats.title),
                        color(tokens.muted_rgba, 0.58),
                        DWRITE_TEXT_ALIGNMENT_LEADING,
                        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        true,
                    );
                    continue;
                }
            }
            let title_rect = RECT {
                left: text_left,
                right: text_right,
                top: row.top,
                bottom: row.bottom,
            };
            self.draw_d2d_text_ellipsis(
                target,
                &entry.title,
                title_rect,
                Some(&formats.value),
                text_color,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                true,
            );
        }
        // Footer hint: only shown once the user navigates with the keyboard.
        if self.top_bar.launcher_keyboard_hint {
            self.draw_d2d_text_ellipsis(
                target,
                "↑↓ 选择   Enter 打开   Ctrl+Enter 管理员   Esc 关闭",
                layout.footer_rect,
                Some(&formats.title),
                color(tokens.muted_rgba, 0.62),
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                false,
            );
        }
    }

    fn top_bar_launcher_position(&mut self) -> bool {
        let hwnd = self.top_bar.launcher_hwnd;
        if !window_valid(hwnd) {
            return false;
        }
        let dpi = self.top_bar.dpi.max(96);
        let width = dip_to_px(crate::top_bar::launcher::LAUNCHER_WIDTH_DIP, dpi);
        let headers = self.top_bar_launcher_visible_headers();
        let height = dip_to_px(
            crate::top_bar::launcher::launcher_panel_height_for_headers_dip(&headers),
            dpi,
        );
        let layout = self.top_bar_layout();
        let anchor = layout.launcher_rect;
        let mut bar_point = POINT {
            x: anchor.left,
            y: self.top_bar.bar_client_rect.bottom,
        };
        let bar_hwnd = self.top_bar.hwnd;
        if window_valid(bar_hwnd) {
            // SAFETY: converts client anchor to screen coordinates.
            let _ = unsafe { ClientToScreen(bar_hwnd, &mut bar_point) };
        }
        let bar_rect = self.top_bar.window_rect;
        let mut x = bar_point.x;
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
        self.top_bar.launcher_rect = rect;
        let dpi_changed = self.top_bar.launcher_dpi != dpi;
        self.top_bar.launcher_dpi = dpi;
        if dpi_changed {
            self.top_bar.launcher_surface = None;
            self.top_bar.launcher_surface_width = 0;
            self.top_bar.launcher_surface_height = 0;
        }
        // SAFETY: positions the popup below the bar.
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
        if self.top_bar.launcher_surface_width != width as u32
            || self.top_bar.launcher_surface_height != height as u32
        {
            self.top_bar.launcher_surface = None;
            self.top_bar.launcher_surface_width = 0;
            self.top_bar.launcher_surface_height = 0;
        }
        self.top_bar.launcher_backdrop.set_popup_topmost(true);
        self.top_bar.launcher_backdrop.reattach(hwnd);
        true
    }

    fn top_bar_launcher_relayout(&mut self) {
        if !self.top_bar.launcher_visible {
            return;
        }
        let _ = self.top_bar_launcher_position();
        let _ = self.render_top_bar_launcher_frame();
    }

    fn top_bar_launcher_toggle(&mut self) {
        if self.top_bar.launcher_visible {
            self.top_bar_launcher_hide();
            return;
        }
        let hwnd = self.top_bar.launcher_hwnd;
        if !window_valid(hwnd) {
            let class = wide_z(TOP_BAR_LAUNCHER_CLASS_NAME);
            let title = wide_z("NeatPane Launcher");
            // Activatable so the search box receives keyboard input.
            let ex_style = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP;
            let dpi = self.top_bar.dpi.max(96);
            let width = dip_to_px(crate::top_bar::launcher::LAUNCHER_WIDTH_DIP, dpi);
            let height = dip_to_px(
                crate::top_bar::launcher::launcher_panel_height_dip(1),
                dpi,
            );
            // SAFETY: creates the launcher popup owned by this app.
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
                    "TopBar launcher CreateWindowExW failed",
                    DiagnosticLogLevel::Warning,
                );
                return;
            };
            self.top_bar.launcher_hwnd = created_hwnd;
            self.top_bar.launcher_dpi = dpi;
            self.top_bar.launcher_surface = None;
            self.top_bar.launcher_target = None;
            self.top_bar.launcher_visual = None;
            self.top_bar.launcher_backdrop =
                crate::app::desktop_backdrop_compositor::DesktopBackdropCompositor::new();
            let _ = self
                .top_bar
                .launcher_backdrop
                .initialize_popup(created_hwnd, true, true);
            apply_material_attributes(created_hwnd, self.top_bar.popup_tokens().light);
        }
        self.top_bar_calendar_hide();
        self.top_bar_volume_hide();
        self.top_bar_tray_hide();
        self.top_bar_network_hide();
        self.top_bar.launcher_query.clear();
        self.top_bar.launcher_selected = 0;
        self.top_bar.launcher_scroll = 0;
        self.top_bar.launcher_keyboard_hint = false;
        self.top_bar_launcher_build_entries();
        self.top_bar.launcher_visible = true;
        if !self.top_bar_launcher_position() {
            self.top_bar_launcher_hide();
            return;
        }
        let _ = self.render_top_bar_launcher_frame();
        let launcher_hwnd = self.top_bar.launcher_hwnd;
        if window_valid(launcher_hwnd) {
            // SAFETY: focuses the launcher so search keystrokes arrive.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(launcher_hwnd);
            }
        }
        self.top_bar.launcher_lbutton_was_down = true;
    }

    fn top_bar_launcher_hide(&mut self) {
        if !self.top_bar.launcher_visible && !window_valid(self.top_bar.launcher_hwnd) {
            return;
        }
        self.top_bar.launcher_visible = false;
        self.top_bar.launcher_lbutton_was_down = false;
        self.top_bar.launcher_backdrop.set_visible(false);
        let hwnd = self.top_bar.launcher_hwnd;
        if window_valid(hwnd) {
            // SAFETY: hides the popup.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    fn top_bar_launcher_shutdown(&mut self) {
        self.top_bar.launcher_visible = false;
        self.top_bar.launcher_backdrop.reset();
        self.top_bar.launcher_target = None;
        self.top_bar.launcher_visual = None;
        self.top_bar.launcher_surface = None;
        self.top_bar.launcher_surface_width = 0;
        self.top_bar.launcher_surface_height = 0;
        self.top_bar.launcher_dpi = 0;
        self.top_bar.launcher_lbutton_was_down = false;
        self.top_bar.launcher_entries.clear();
        self.top_bar.launcher_results.clear();
        self.top_bar.launcher_icons.clear();
        let hwnd = self.top_bar.launcher_hwnd;
        self.top_bar.launcher_hwnd = HWND::default();
        if window_valid(hwnd) {
            // SAFETY: destroys the popup window owned by this app.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    fn top_bar_launcher_tick(&mut self) {
        if !self.top_bar.launcher_visible {
            self.top_bar.launcher_lbutton_was_down = false;
            return;
        }
        // SAFETY: plain async key/cursor queries.
        let down = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
        let was_down = self.top_bar.launcher_lbutton_was_down;
        if down && !was_down {
            let mut point = POINT::default();
            if unsafe { GetCursorPos(&mut point) }.is_ok() {
                let in_popup = point_in_rect(&self.top_bar.launcher_rect, point);
                let in_bar = point_in_rect(&self.top_bar.window_rect, point);
                if !in_popup && !in_bar {
                    self.top_bar_launcher_hide();
                    return;
                }
            }
        }
        self.top_bar.launcher_lbutton_was_down = down;
    }

    fn top_bar_launcher_move_selection(&mut self, delta: i32) {
        let total = self.top_bar.launcher_results.len();
        if total == 0 {
            return;
        }
        let current = self.top_bar.launcher_selected.min(total - 1) as i32;
        let next = (current + delta).clamp(0, total as i32 - 1) as usize;
        self.top_bar.launcher_selected = next;
        let visible_rows = self.top_bar_launcher_visible_count().max(1);
        let mut scroll = self.top_bar.launcher_scroll;
        if next < scroll {
            scroll = next;
        } else if next >= scroll + visible_rows {
            scroll = next + 1 - visible_rows;
        }
        let max_scroll = total.saturating_sub(visible_rows);
        self.top_bar.launcher_scroll = scroll.min(max_scroll);
        self.top_bar_launcher_relayout();
    }

    fn top_bar_launcher_save_state(&self) {
        let path = crate::data_paths::get_data_file_path(
            crate::top_bar::launcher::LAUNCHER_STATE_FILE_NAME,
        );
        crate::top_bar::launcher::save_launcher_state(
            &path,
            &self.top_bar.launcher_usage,
            &self.top_bar.launcher_recent,
        );
    }

    fn top_bar_launcher_bump_usage(&mut self, key: &str) {
        *self.top_bar.launcher_usage.entry(key.to_string()).or_insert(0) += 1;
    }

    fn top_bar_launcher_execute(&mut self, result_index: usize) {
        self.top_bar_launcher_activate(result_index, false);
    }

    fn top_bar_launcher_activate(&mut self, result_index: usize, as_admin: bool) {
        let Some(entry_index) = self.top_bar.launcher_results.get(result_index).copied() else {
            return;
        };
        let Some(entry) = self.top_bar.launcher_entries.get(entry_index).cloned() else {
            return;
        };
        use crate::top_bar::launcher::LauncherAction;
        let bar_hwnd = self.top_bar.hwnd;
        let key = entry.icon_key();
        match entry.action.clone() {
            LauncherAction::Launch(path) => {
                if as_admin {
                    let _ = crate::shell_launch::open_shell_path_as_admin(bar_hwnd, &path);
                } else {
                    let _ = crate::shell_launch::open_shell_path(bar_hwnd, &path);
                }
                self.top_bar.launcher_recent.retain(|item| !item.eq_ignore_ascii_case(&path));
                self.top_bar.launcher_recent.insert(0, path);
                self.top_bar.launcher_recent.truncate(8);
            }
            LauncherAction::Activate { exe_path, title } => {
                if as_admin && !exe_path.is_empty() {
                    let _ = crate::shell_launch::open_shell_path_as_admin(bar_hwnd, &exe_path);
                } else {
                    let target = self
                        .top_bar
                        .task_groups
                        .iter()
                        .find(|group| {
                            group.exe_path.eq_ignore_ascii_case(&exe_path)
                                && (title.is_empty() || group.title == title)
                        })
                        .or_else(|| {
                            self.top_bar
                                .task_groups
                                .iter()
                                .find(|group| group.exe_path.eq_ignore_ascii_case(&exe_path))
                        });
                    if let Some(group) = target {
                        tasks::activate_task_window(group.primary_window());
                        self.top_bar_refresh_tasks();
                    } else if !exe_path.is_empty() {
                        let _ = crate::shell_launch::open_shell_path(bar_hwnd, &exe_path);
                    }
                }
            }
            LauncherAction::Settings => self.show_settings_window(),
            LauncherAction::Reload => self.top_bar_reload_settings(),
            LauncherAction::TaskManager => {
                let _ = crate::shell_launch::open_shell_path(bar_hwnd, "taskmgr.exe");
            }
            LauncherAction::Lock => {
                // SAFETY: standard workstation lock API.
                let _ = unsafe { windows::Win32::System::Shutdown::LockWorkStation() };
            }
            LauncherAction::Logoff => {
                let _ = std::process::Command::new("shutdown").args(["/l"]).spawn();
            }
            LauncherAction::Restart => {
                use std::os::windows::process::CommandExt;
                let _ = std::process::Command::new("shutdown")
                    .args(["/r", "/t", "0"])
                    .creation_flags(0x08000000)
                    .spawn();
            }
            LauncherAction::Shutdown => {
                use std::os::windows::process::CommandExt;
                let _ = std::process::Command::new("shutdown")
                    .args(["/s", "/t", "0"])
                    .creation_flags(0x08000000)
                    .spawn();
            }
        }
        self.top_bar_launcher_bump_usage(&key);
        self.top_bar_launcher_save_state();
        self.top_bar_launcher_hide();
    }

    fn top_bar_launcher_show_context_menu(
        &mut self,
        screen_point: POINT,
        result_index: usize,
    ) {
        let Some(entry_index) = self.top_bar.launcher_results.get(result_index).copied() else {
            return;
        };
        let Some(entry) = self.top_bar.launcher_entries.get(entry_index).cloned() else {
            return;
        };
        let path = entry.target_path();
        let mut entries = vec![BarMenuEntry::item(1, "打开")];
        if path.is_some() {
            entries.push(BarMenuEntry::item(2, "以管理员运行"));
            entries.push(BarMenuEntry::item(3, "打开文件所在位置"));
            entries.push(BarMenuEntry::separator());
            entries.push(BarMenuEntry::item(4, "固定到顶栏"));
            entries.push(BarMenuEntry::item(5, "复制路径"));
        }
        let launcher_hwnd = self.top_bar.launcher_hwnd;
        self.top_bar.launcher_menu_open = true;
        let command = show_bar_menu(launcher_hwnd, screen_point, &entries);
        self.top_bar.launcher_menu_open = false;
        match command {
            1 => self.top_bar_launcher_activate(result_index, false),
            2 => self.top_bar_launcher_activate(result_index, true),
            3 => {
                if let Some(raw) = path {
                    let resolved = crate::top_bar::pinned::resolve_shortcut_target(&raw)
                        .filter(|target| std::path::Path::new(target).exists())
                        .unwrap_or(raw);
                    let _ = std::process::Command::new("explorer.exe")
                        .arg(format!("/select,{}", resolved))
                        .spawn();
                }
            }
            4 => {
                if let Some(raw) = path {
                    let mut target_path = crate::top_bar::pinned::resolve_shortcut_target(&raw);
                    if target_path.is_none() && raw.to_lowercase().ends_with(".exe") {
                        target_path = Some(raw.clone());
                    }
                    if !self.top_bar_is_pinned_path(&raw)
                        && !target_path
                            .as_deref()
                            .is_some_and(|target| self.top_bar_is_pinned_path(target))
                    {
                        self.top_bar_mutate_settings(|settings| {
                            settings.extra_pinned.push(raw);
                        });
                    }
                }
            }
            5 => {
                if let Some(raw) = path {
                    let resolved = crate::top_bar::pinned::resolve_shortcut_target(&raw)
                        .filter(|target| std::path::Path::new(target).exists())
                        .unwrap_or(raw);
                    let total_hwnd = self.top_bar.hwnd;
                    crate::app::app_context_commands::copy_paths_to_clipboard(
                        total_hwnd,
                        &[resolved.clone()],
                    );
                    self.top_bar_island_copy_notice(&resolved);
                }
            }
            _ => {}
        }
        if matches!(command, 4 | 5) && self.top_bar.launcher_visible {
            let launcher_hwnd = self.top_bar.launcher_hwnd;
            if window_valid(launcher_hwnd) {
                // SAFETY: restores focus so Esc/typing keep working after the menu.
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(
                        launcher_hwnd,
                    );
                }
            }
        }
    }

    fn top_bar_launcher_click(&mut self, point: POINT) {
        let width = self.top_bar.launcher_surface_width.max(1) as i32;
        let height = self.top_bar.launcher_surface_height.max(1) as i32;
        let dpi = self.top_bar.launcher_dpi.max(96);
        let layout = self.top_bar_launcher_layout(width, height, dpi);
        if !self.top_bar.launcher_query.is_empty() && point_in_rect(&layout.clear_rect, point) {
            self.top_bar.launcher_query.clear();
            self.top_bar_launcher_apply_filter();
            self.top_bar_launcher_relayout();
            return;
        }
        if let Some(row) = crate::top_bar::launcher::launcher_row_at(&layout, point.y) {
            let result_index = self.top_bar.launcher_scroll + row;
            self.top_bar.launcher_selected = result_index;
            self.top_bar_launcher_execute(result_index);
        }
    }

    fn top_bar_launcher_hover_at(&mut self, point: POINT) {
        let width = self.top_bar.launcher_surface_width.max(1) as i32;
        let height = self.top_bar.launcher_surface_height.max(1) as i32;
        let dpi = self.top_bar.launcher_dpi.max(96);
        let layout = self.top_bar_launcher_layout(width, height, dpi);
        if let Some(row) = crate::top_bar::launcher::launcher_row_at(&layout, point.y) {
            let result_index = self.top_bar.launcher_scroll + row;
            if self.top_bar.launcher_selected != result_index {
                self.top_bar.launcher_selected = result_index;
                let _ = self.render_top_bar_launcher_frame();
            }
        }
    }

    fn top_bar_launcher_right_click(&mut self, point: POINT) {
        let width = self.top_bar.launcher_surface_width.max(1) as i32;
        let height = self.top_bar.launcher_surface_height.max(1) as i32;
        let dpi = self.top_bar.launcher_dpi.max(96);
        let layout = self.top_bar_launcher_layout(width, height, dpi);
        let Some(row) = crate::top_bar::launcher::launcher_row_at(&layout, point.y) else {
            return;
        };
        let result_index = self.top_bar.launcher_scroll + row;
        self.top_bar.launcher_selected = result_index;
        let _ = self.render_top_bar_launcher_frame();
        let mut screen = point;
        let hwnd = self.top_bar.launcher_hwnd;
        // SAFETY: converts the client click point to screen coordinates.
        let _ = unsafe { ClientToScreen(hwnd, &mut screen) };
        self.top_bar_launcher_show_context_menu(screen, result_index);
    }

    unsafe fn handle_top_bar_launcher_message(
        &mut self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            WM_KILLFOCUS => {
                if self.top_bar.launcher_visible && !self.top_bar.launcher_menu_open {
                    self.top_bar_launcher_hide();
                }
                LRESULT(0)
            }
            WM_PAINT => LRESULT(0),
            WM_KEYDOWN => {
                match wparam.0 as u32 {
                    0x26 => {
                        self.top_bar.launcher_keyboard_hint = true;
                        self.top_bar_launcher_move_selection(-1);
                    }
                    0x28 => {
                        self.top_bar.launcher_keyboard_hint = true;
                        self.top_bar_launcher_move_selection(1);
                    }
                    0x21 => {
                        self.top_bar.launcher_keyboard_hint = true;
                        self.top_bar_launcher_move_selection(-5);
                    }
                    0x22 => {
                        self.top_bar.launcher_keyboard_hint = true;
                        self.top_bar_launcher_move_selection(5);
                    }
                    0x0D => {
                        let index = self.top_bar.launcher_selected;
                        let ctrl_down =
                            ((unsafe { GetKeyState(VK_CONTROL.0 as i32) }) as u16 & 0x8000) != 0;
                        self.top_bar_launcher_activate(index, ctrl_down);
                    }
                    0x1B => self.top_bar_launcher_hide(),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_CHAR => {
                let ch = wparam.0 as u32;
                let mut changed = false;
                if ch == 0x08 {
                    if self.top_bar.launcher_query.pop().is_some() {
                        changed = true;
                    }
                } else if ch >= 0x20 && ch != 0x7F {
                    if let Some(c) = char::from_u32(ch) {
                        if self.top_bar.launcher_query.chars().count() < 80 {
                            self.top_bar.launcher_query.push(c);
                            changed = true;
                        }
                    }
                }
                if changed {
                    self.top_bar_launcher_apply_filter();
                    self.top_bar_launcher_relayout();
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                self.top_bar_launcher_hover_at(client_point_from_lparam(lparam));
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                self.top_bar_launcher_click(client_point_from_lparam(lparam));
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                self.top_bar_launcher_right_click(client_point_from_lparam(lparam));
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
                self.top_bar_launcher_move_selection(if delta > 0 { -1 } else { 1 });
                LRESULT(0)
            }
            WM_DESTROY => {
                if self.top_bar.launcher_hwnd == hwnd {
                    self.top_bar.launcher_hwnd = HWND::default();
                    self.top_bar.launcher_visible = false;
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }

    fn top_bar_show_launcher_menu(&mut self, screen_point: POINT) {
        let theme = self.top_bar.settings.theme.clone();
        let mode = self.top_bar.settings.taskbar_mode.clone();
        let entries = vec![
            BarMenuEntry::item(1, "打开 NeatPane 设置"),
            BarMenuEntry::submenu(
                "主题切换",
                vec![
                    BarMenuEntry::checked(10, "跟随系统", theme == "system"),
                    BarMenuEntry::checked(11, "浅色", theme == "light"),
                    BarMenuEntry::checked(12, "深色", theme == "dark"),
                    BarMenuEntry::checked(13, "随壁纸", theme == "auto"),
                ],
            ),
            BarMenuEntry::submenu(
                "任务栏模式",
                vec![
                    BarMenuEntry::checked(20, "接管原生任务栏", mode == TASKBAR_MODE_TAKEOVER),
                    BarMenuEntry::checked(21, "仅顶栏避让", mode == TASKBAR_MODE_RESERVE),
                    BarMenuEntry::item(22, "恢复默认"),
                ],
            ),
            BarMenuEntry::separator(),
            BarMenuEntry::item(2, "重新加载配置"),
            BarMenuEntry::item(3, "打开任务管理器"),
            BarMenuEntry::separator(),
            BarMenuEntry::item(4, "退出 NeatPane"),
        ];
        let hwnd = self.top_bar.hwnd;
        match show_bar_menu(hwnd, screen_point, &entries) {
            1 => self.show_settings_window(),
            10 => self.top_bar_mutate_settings(|s| s.theme = "system".to_string()),
            11 => self.top_bar_mutate_settings(|s| s.theme = "light".to_string()),
            12 => self.top_bar_mutate_settings(|s| s.theme = "dark".to_string()),
            13 => self.top_bar_mutate_settings(|s| s.theme = "auto".to_string()),
            20 => self.top_bar_mutate_settings(|s| s.taskbar_mode = TASKBAR_MODE_TAKEOVER.to_string()),
            21 => self.top_bar_mutate_settings(|s| s.taskbar_mode = TASKBAR_MODE_RESERVE.to_string()),
            22 => self.top_bar_mutate_settings(|s| {
                s.taskbar_mode = TASKBAR_MODE_RESTORE.to_string();
                s.enabled = false;
            }),
            2 => self.top_bar_reload_settings(),
            3 => {
                let _ = crate::shell_launch::open_shell_path(hwnd, "taskmgr.exe");
            }
            4 => self.request_exit(),
            _ => {}
        }
    }

    fn top_bar_show_blank_menu(&mut self, screen_point: POINT) {
        let order = self.top_bar.settings.item_order.clone();
        let has = |name: &str| order.iter().any(|item| item == name);
        let center = self.top_bar.settings.center_mode.clone();
        let entries = vec![
            BarMenuEntry::submenu(
                "顶栏布局",
                vec![
                    BarMenuEntry::checked(10, "CPU", has("cpu")),
                    BarMenuEntry::checked(11, "内存 MEM", has("memory")),
                    BarMenuEntry::checked(12, "网络 NET", has("network")),
                    BarMenuEntry::checked(13, "显卡 GPU", has("gpu")),
                    BarMenuEntry::checked(14, "电池 BAT", has("battery")),
                    BarMenuEntry::separator(),
                    BarMenuEntry::checked(20, "中区留白", center == "none"),
                    BarMenuEntry::checked(21, "中区显示当前窗口标题", center == "activeWindow"),
                    BarMenuEntry::checked(22, "中区显示居中时间日期", center == "clock"),
                ],
            ),
            BarMenuEntry::item(1, "打开 NeatPane 设置"),
            BarMenuEntry::separator(),
            BarMenuEntry::item(2, "显示桌面"),
            BarMenuEntry::item(3, "任务管理器"),
            BarMenuEntry::separator(),
            BarMenuEntry::item(4, "恢复原生任务栏"),
        ];
        let hwnd = self.top_bar.hwnd;
        let toggle_item = |order: &mut Vec<String>, name: &str, add: bool| {
            if add {
                if !order.iter().any(|item| item == name) {
                    order.push(name.to_string());
                }
            } else {
                order.retain(|item| item != name);
            }
        };
        match show_bar_menu(hwnd, screen_point, &entries) {
            10 => {
                let add = !has("cpu");
                self.top_bar_mutate_settings(|s| toggle_item(&mut s.item_order, "cpu", add));
            }
            11 => {
                let add = !has("memory");
                self.top_bar_mutate_settings(|s| toggle_item(&mut s.item_order, "memory", add));
            }
            12 => {
                let add = !has("network");
                self.top_bar_mutate_settings(|s| toggle_item(&mut s.item_order, "network", add));
            }
            13 => {
                let add = !has("gpu");
                self.top_bar_mutate_settings(|s| toggle_item(&mut s.item_order, "gpu", add));
            }
            14 => {
                let add = !has("battery");
                self.top_bar_mutate_settings(|s| toggle_item(&mut s.item_order, "battery", add));
            }
            20 => self.top_bar_mutate_settings(|s| s.center_mode = "none".to_string()),
            21 => self.top_bar_mutate_settings(|s| s.center_mode = "activeWindow".to_string()),
            22 => self.top_bar_mutate_settings(|s| s.center_mode = "clock".to_string()),
            1 => self.show_settings_window(),
            2 => {
                // SAFETY: standard desktop toggle through the Shell COM object.
                unsafe {
                    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
                    use windows::Win32::UI::Shell::IShellDispatch4;
                    let clsid: windows::core::GUID =
                        windows::core::GUID::from_u128(0x13709620_c279_11ce_a49e_444553540000);
                    if let Ok(shell) = CoCreateInstance::<_, IShellDispatch4>(&clsid, None, CLSCTX_INPROC_SERVER) {
                        let _ = shell.ToggleDesktop();
                    }
                }
            }
            3 => {
                let _ = crate::shell_launch::open_shell_path(hwnd, "taskmgr.exe");
            }
            4 => self.top_bar_mutate_settings(|s| {
                s.taskbar_mode = TASKBAR_MODE_RESTORE.to_string();
                s.enabled = false;
            }),
            _ => {}
        }
    }

    fn top_bar_cell_interval(&self, kind: TopBarCellKind) -> u64 {
        let providers = &self.top_bar.settings.providers;
        match kind {
            TopBarCellKind::Cpu => providers.cpu.interval_ms,
            TopBarCellKind::Memory => providers.memory.interval_ms,
            TopBarCellKind::Gpu => providers.gpu.interval_ms,
            TopBarCellKind::Network => providers.network.interval_ms,
            TopBarCellKind::Battery => providers.battery.interval_ms,
        }
    }

    fn top_bar_cell_set_interval(&mut self, kind: TopBarCellKind, interval_ms: u64) {
        self.top_bar_mutate_settings(|s| {
            let provider = match kind {
                TopBarCellKind::Cpu => &mut s.providers.cpu,
                TopBarCellKind::Memory => &mut s.providers.memory,
                TopBarCellKind::Gpu => &mut s.providers.gpu,
                TopBarCellKind::Network => &mut s.providers.network,
                TopBarCellKind::Battery => &mut s.providers.battery,
            };
            provider.interval_ms = interval_ms;
        });
    }

    fn top_bar_cell_hide(&mut self, kind: TopBarCellKind) {
        let name = match kind {
            TopBarCellKind::Cpu => "cpu",
            TopBarCellKind::Memory => "memory",
            TopBarCellKind::Gpu => "gpu",
            TopBarCellKind::Network => "network",
            TopBarCellKind::Battery => "battery",
        };
        self.top_bar_mutate_settings(|s| s.item_order.retain(|item| item != name));
    }

    /// Lightweight telemetry popup: current readings, top processes and a
    /// shortcut to Task Manager.
    fn top_bar_show_telemetry_flyout(
        &mut self,
        screen_point: POINT,
        kind: TopBarCellKind,
    ) {
        let snapshot = self
            .top_bar
            .hub
            .as_ref()
            .map(TelemetryHub::snapshot)
            .unwrap_or_default();
        let mut entries = Vec::new();
        let header = match kind {
            TopBarCellKind::Cpu => match snapshot.cpu {
                Some(sample) => format!("CPU 使用率  {}", format_percent(sample.usage_percent)),
                None => "CPU  —".to_string(),
            },
            TopBarCellKind::Memory => match snapshot.memory {
                Some(sample) => format!(
                    "内存  {} / {}",
                    format_memory_compact_bytes(sample.used_bytes),
                    format_memory_compact_bytes(sample.total_bytes)
                ),
                None => "内存  —".to_string(),
            },
            TopBarCellKind::Gpu => match snapshot.gpu {
                Some(sample) => format!("GPU 使用率  {}", format_percent(sample.usage_percent)),
                None => "GPU  —".to_string(),
            },
            TopBarCellKind::Battery => match snapshot.battery {
                Some(sample) if sample.available => format!("电池  {}", format_percent(sample.percent)),
                Some(_) => "电池  接通电源".to_string(),
                None => "电池  —".to_string(),
            },
            TopBarCellKind::Network => match snapshot.network.as_ref() {
                Some(sample) if sample.connected => format!(
                    "网络  ↑{}  ↓{}",
                    format_rate_compact(sample.upload_bytes_per_sec),
                    format_rate_compact(sample.download_bytes_per_sec)
                ),
                _ => "网络  —".to_string(),
            },
        };
        entries.push(BarMenuEntry::info(header));
        entries.push(BarMenuEntry::separator());
        let processes = top_bar_top_processes(5);
        if processes.is_empty() {
            entries.push(BarMenuEntry::info("Top 进程  —"));
        } else {
            entries.push(BarMenuEntry::info("占用最高的进程"));
            for (index, (name, bytes)) in processes.iter().enumerate() {
                entries.push(BarMenuEntry::info(format!(
                    "  {}. {}  {}",
                    index + 1,
                    name,
                    format_memory_compact_bytes(*bytes)
                )));
            }
        }
        entries.push(BarMenuEntry::separator());
        entries.push(BarMenuEntry::item(1, "打开任务管理器"));
        entries.push(BarMenuEntry::item(2, "打开 NeatPane 设置"));
        let hwnd = self.top_bar.hwnd;
        match show_bar_menu(hwnd, screen_point, &entries) {
            1 => {
                let _ = crate::shell_launch::open_shell_path(hwnd, "taskmgr.exe");
            }
            2 => self.show_settings_window(),
            _ => {}
        }
    }

    fn top_bar_show_cell_menu(&mut self, screen_point: POINT, kind: TopBarCellKind) {
        let interval = self.top_bar_cell_interval(kind);
        let entries = vec![
            BarMenuEntry::item(1, "隐藏此项"),
            BarMenuEntry::submenu(
                "调整采样间隔",
                vec![
                    BarMenuEntry::checked(10, "0.5 秒", interval == 500),
                    BarMenuEntry::checked(11, "1 秒", interval == 1000),
                    BarMenuEntry::checked(12, "2 秒", interval == 2000),
                    BarMenuEntry::checked(13, "5 秒", interval == 5000),
                ],
            ),
            BarMenuEntry::separator(),
            BarMenuEntry::item(2, "打开任务管理器"),
        ];
        let hwnd = self.top_bar.hwnd;
        match show_bar_menu(hwnd, screen_point, &entries) {
            1 => self.top_bar_cell_hide(kind),
            2 => {
                let _ = crate::shell_launch::open_shell_path(hwnd, "taskmgr.exe");
            }
            10 => self.top_bar_cell_set_interval(kind, 500),
            11 => self.top_bar_cell_set_interval(kind, 1000),
            12 => self.top_bar_cell_set_interval(kind, 2000),
            13 => self.top_bar_cell_set_interval(kind, 5000),
            _ => {}
        }
    }

    fn top_bar_show_volume_menu(&mut self, screen_point: POINT) {
        let muted = self.top_bar.volume_display.muted;
        let entries = vec![
            BarMenuEntry::item(1, if muted { "取消静音" } else { "静音" }),
            BarMenuEntry::separator(),
            BarMenuEntry::item(2, "打开音量合成器"),
            BarMenuEntry::item(3, "声音设置"),
        ];
        let hwnd = self.top_bar.hwnd;
        match show_bar_menu(hwnd, screen_point, &entries) {
            1 => self.top_bar_volume_toggle_mute(),
            2 => {
                let _ = crate::shell_launch::open_shell_path(hwnd, "sndvol.exe");
            }
            3 => {
                let _ = crate::shell_launch::open_shell_path(hwnd, "ms-settings:sound");
            }
            _ => {}
        }
    }

    fn top_bar_show_tray_menu(&mut self, screen_point: POINT) {
        let entries = vec![
            BarMenuEntry::item(1, "托盘设置"),
            BarMenuEntry::item(2, "刷新托盘缓存"),
        ];
        let hwnd = self.top_bar.hwnd;
        match show_bar_menu(hwnd, screen_point, &entries) {
            1 => {
                let _ = crate::shell_launch::open_shell_path(hwnd, "ms-settings:taskbar");
            }
            2 => {
                self.top_bar.tray_last_refresh_ms = 0;
                if self.top_bar_refresh_tray_items() {
                    if self.top_bar.tray_visible {
                        let _ = self.render_top_bar_tray_frame();
                    }
                }
            }
            _ => {}
        }
    }

    fn top_bar_show_network_menu(&mut self, screen_point: POINT) {
        let entries = vec![
            BarMenuEntry::item(1, "网络和 Internet 设置"),
            BarMenuEntry::item(2, "复制本机 IP"),
            BarMenuEntry::item(3, "打开网络适配器"),
        ];
        let hwnd = self.top_bar.hwnd;
        match show_bar_menu(hwnd, screen_point, &entries) {
            1 => {
                let _ = crate::shell_launch::open_shell_path(hwnd, "ms-settings:network");
            }
            2 => {
                let ip = local_ipv4_text();
                crate::app::app_context_commands::copy_paths_to_clipboard(hwnd, &[ip.clone()]);
                self.top_bar_island_copy_notice(&ip);
            }
            3 => {
                let _ = crate::shell_launch::open_shell_path(hwnd, "ncpa.cpl");
            }
            _ => {}
        }
    }

    fn top_bar_show_ime_menu(&mut self, screen_point: POINT) {
        let layouts = crate::top_bar::ime::installed_keyboard_layouts();
        let mut layout_items = Vec::new();
        for (index, layout) in layouts.iter().enumerate() {
            layout_items.push(BarMenuEntry::checked(
                100 + index as u32,
                layout.label.clone(),
                layout.active,
            ));
        }
        if layout_items.is_empty() {
            layout_items.push(BarMenuEntry::info("未检测到输入法"));
        }
        let entries = vec![
            BarMenuEntry::submenu("已安装输入法", layout_items),
            BarMenuEntry::separator(),
            BarMenuEntry::item(1, "语言和输入法设置"),
        ];
        let hwnd = self.top_bar.hwnd;
        match show_bar_menu(hwnd, screen_point, &entries) {
            command if command >= 100 => {
                if let Some(layout) = layouts.get((command - 100) as usize) {
                    let _ = crate::top_bar::ime::switch_foreground_layout(layout.hkl);
                    self.top_bar.last_signature.clear();
                    self.top_bar_invalidate();
                }
            }
            1 => {
                let _ = crate::shell_launch::open_shell_path(hwnd, "ms-settings:regionlanguage");
            }
            _ => {}
        }
    }

    fn top_bar_show_clock_menu(&mut self, screen_point: POINT) {
        let show_seconds = self.top_bar.settings.clock_show_seconds;
        let entries = vec![
            BarMenuEntry::item(1, "复制当前时间日期"),
            BarMenuEntry::item(2, "调整日期和时间"),
            BarMenuEntry::separator(),
            BarMenuEntry::checked(3, "显示秒数", show_seconds),
        ];
        let hwnd = self.top_bar.hwnd;
        match show_bar_menu(hwnd, screen_point, &entries) {
            1 => {
                // SAFETY: GetLocalTime returns a value struct.
                let now = unsafe { GetLocalTime() };
                let line = format!(
                    "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                    now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
                );
                crate::app::app_context_commands::copy_paths_to_clipboard(hwnd, &[line.clone()]);
                self.top_bar_island_copy_notice(&line);
            }
            2 => {
                let _ = crate::shell_launch::open_shell_path(hwnd, "ms-settings:dateandtime");
            }
            3 => self.top_bar_mutate_settings(|s| s.clock_show_seconds = !show_seconds),
            _ => {}
        }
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
                let right_down = (((unsafe { GetKeyState(VK_RBUTTON.0 as i32) }) as u16) & 0x8000) != 0
                    || (((unsafe { GetAsyncKeyState(VK_RBUTTON.0 as i32) }) as u16) & 0x8000) != 0;
                if interactive || right_down {
                    // Blank areas stay click-through for normal clicks, but a
                    // right-press anywhere on the bar is captured so the blank
                    // area context menu can open.
                    LRESULT(HTCLIENT as isize)
                } else {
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
                if self
                    .top_bar_island_rect()
                    .is_some_and(|island| point_in_rect(&island, point))
                {
                    self.top_bar_island_dismiss();
                    return LRESULT(0);
                }
                let layout = self.top_bar_layout();
                let slots = self.top_bar_app_slots();
                let on_launcher = point_in_rect(&layout.launcher_rect, point);
                if self.top_bar.launcher_visible && !on_launcher {
                    self.top_bar_launcher_hide();
                }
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
                    self.top_bar_tray_hide();
                    self.top_bar_network_hide();
                    self.top_bar_launcher_toggle();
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
                if let Some(cell) = layout
                    .cells
                    .iter()
                    .find(|cell| point_in_rect(&cell.rect, point))
                {
                    self.top_bar_calendar_hide();
                    self.top_bar_volume_hide();
                    self.top_bar_tray_hide();
                    self.top_bar_network_hide();
                    let mut screen = point;
                    // SAFETY: converts the client click point to screen coords.
                    let _ = unsafe { ClientToScreen(hwnd, &mut screen) };
                    self.top_bar_show_telemetry_flyout(screen, cell.kind);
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
                    if let Some(slot) = slots.get(index).copied() {
                        // Middle click launches a new instance for the app.
                        self.top_bar_open_new_instance(slot);
                    }
                } else if layout
                    .system_icons
                    .iter()
                    .find(|icon| icon.kind == SystemIconKind::Volume)
                    .is_some_and(|icon| point_in_rect(&icon.rect, point))
                {
                    self.top_bar_volume_toggle_mute();
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let point = client_point_from_lparam(lparam);
                let layout = self.top_bar_layout();
                let slots = self.top_bar_app_slots();
                let mut screen = point;
                // SAFETY: converts the client click point to screen coords.
                let _ = unsafe { ClientToScreen(hwnd, &mut screen) };
                self.top_bar_calendar_hide();
                self.top_bar_volume_hide();
                self.top_bar_tray_hide();
                self.top_bar_network_hide();
                if let Some(index) = layout
                    .app_rects
                    .iter()
                    .position(|rect| point_in_rect(rect, point))
                {
                    if let Some(slot) = slots.get(index).copied() {
                        self.top_bar_show_app_menu(screen, slot);
                    }
                    return LRESULT(0);
                }
                if layout
                    .overflow_rect
                    .is_some_and(|rect| point_in_rect(&rect, point))
                {
                    if let Some(slot) = slots.get(layout.app_rects.len()).copied() {
                        self.top_bar_show_app_menu(screen, slot);
                    }
                    return LRESULT(0);
                }
                if point_in_rect(&layout.launcher_rect, point) {
                    self.top_bar_show_launcher_menu(screen);
                    return LRESULT(0);
                }
                if let Some(icon) = layout
                    .system_icons
                    .iter()
                    .find(|icon| point_in_rect(&icon.rect, point))
                {
                    match icon.kind {
                        SystemIconKind::Tray => self.top_bar_show_tray_menu(screen),
                        SystemIconKind::Volume => self.top_bar_show_volume_menu(screen),
                        SystemIconKind::Network => self.top_bar_show_network_menu(screen),
                        SystemIconKind::Ime => self.top_bar_show_ime_menu(screen),
                    }
                    return LRESULT(0);
                }
                if let Some(cell) = layout
                    .cells
                    .iter()
                    .find(|cell| point_in_rect(&cell.rect, point))
                {
                    self.top_bar_show_cell_menu(screen, cell.kind);
                    return LRESULT(0);
                }
                if layout
                    .clock_rect
                    .is_some_and(|rect| point_in_rect(&rect, point))
                {
                    self.top_bar_show_clock_menu(screen);
                    return LRESULT(0);
                }
                self.top_bar_show_blank_menu(screen);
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

fn local_ipv4_text() -> String {
    if let Ok(socket) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if socket.connect("8.8.8.8:80").is_ok() {
            if let Ok(address) = socket.local_addr() {
                let ip = address.ip();
                if !ip.is_unspecified() {
                    return ip.to_string();
                }
            }
        }
    }
    "127.0.0.1".to_string()
}

fn top_bar_top_processes(limit: usize) -> Vec<(String, u64)> {
    use std::collections::HashMap;
    let mut totals: HashMap<String, u64> = HashMap::new();
    // SAFETY: snapshot handle is closed before returning.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return Vec::new();
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok() {
        loop {
            let length = entry
                .szExeFile
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..length]);
            let pid = entry.th32ProcessID;
            if pid != 0 && !name.is_empty() {
                // SAFETY: read-only process handle closed immediately after.
                if let Ok(handle) = unsafe {
                    OpenProcess(
                        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
                        false,
                        pid,
                    )
                } {
                    let mut counters = PROCESS_MEMORY_COUNTERS {
                        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                        ..Default::default()
                    };
                    if unsafe {
                        GetProcessMemoryInfo(
                            handle,
                            &mut counters,
                            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                        )
                    }
                    .is_ok()
                    {
                        let key = name.to_lowercase();
                        *totals.entry(key).or_insert(0) += counters.WorkingSetSize as u64;
                    }
                    // SAFETY: matches OpenProcess.
                    unsafe {
                        let _ = CloseHandle(handle);
                    }
                }
            }
            if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
                break;
            }
        }
    }
    // SAFETY: matches CreateToolhelp32Snapshot.
    unsafe {
        let _ = CloseHandle(snapshot);
    }
    let mut ranked: Vec<(String, u64)> = totals.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(limit);
    ranked
}

fn top_bar_signature(snapshot: &TelemetrySnapshot, light: bool, clock_show_seconds: bool) -> String {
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
    let (time, seconds, date, center) = match snapshot.clock.as_ref() {
        Some(clock) => (
            clock.time_text.as_str(),
            clock.time_seconds_text.as_str(),
            clock.date_text.as_str(),
            clock.center_text.as_str(),
        ),
        None => (PLACEHOLDER, PLACEHOLDER, PLACEHOLDER, ""),
    };
    let active_title = snapshot
        .active_window
        .as_ref()
        .map(|sample| sample.title.as_str())
        .unwrap_or_default();
    let seconds_key = if clock_show_seconds { seconds } else { "" };
    format!("{cpu}|{memory}|{gpu}|{network}|{volume}|{battery}|{ime}|{time}|{seconds_key}|{date}|{center}|{active_title}|{light}|{clock_show_seconds}")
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
