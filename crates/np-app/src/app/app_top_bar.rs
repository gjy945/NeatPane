//! DesktopApp integration for the independent top status bar.
//!
//! Owns the top bar window procedure, DirectComposition surface, rendering,
//! hover animation, multi-monitor placement and lifecycle cleanup.

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_UNIT_MODE_PIXELS,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, ScreenToClient, PAINTSTRUCT};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW, IsWindow,
    KillTimer, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    GWLP_USERDATA, HTCLIENT, HTTRANSPARENT, HWND_TOPMOST, MA_NOACTIVATE, SWP_NOACTIVATE,
    SW_SHOWNOACTIVATE, WM_DESTROY, WM_DPICHANGED, WM_DISPLAYCHANGE,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCCREATE,
    WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::Matrix3x2;

use crate::ui_animation_scheduler::UiAnimationScheduler;

use crate::app::desktop_app::DesktopApp;
use crate::constants::{
    TOP_BAR_REFRESH_INTERVAL_MS, TOP_BAR_REFRESH_MESSAGE, TOP_BAR_TIMER_ID, TOP_BAR_WINDOW_CLASS_NAME,
};
use crate::telemetry::format::{format_bytes_compact, format_percent, PLACEHOLDER};
use crate::telemetry::hub::{TelemetryConfig, TelemetryHub, TelemetrySnapshot};
use crate::top_bar::geometry::{
    dip_to_px, floating_capsule_rect, inflate_rect, point_in_rect, query_target_monitor,
};
use crate::top_bar::layout::{layout_top_bar, TopBarCellKind};
use crate::top_bar::theme::resolve_theme;
use crate::top_bar::{color, notify_callback, TopBar, TopBarTextFormats};
use crate::ui_animation_scheduler::UiAnimationSurface;
use crate::utils::{write_diagnostic_log_entry, DiagnosticLogLevel};

const SHADOW_PAD_DIP: i32 = 10;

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

fn rounded_rect(rect: RECT, radius: f32) -> windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT {
    windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: rect.left as f32,
            top: rect.top as f32,
            right: rect.right as f32,
            bottom: rect.bottom as f32,
        },
        radiusX: radius.max(0.0),
        radiusY: radius.max(0.0),
    }
}


impl DesktopApp {
    /// Legacy-style static window procedure for the top bar host window.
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

    /// Loads the persisted top bar settings during startup and starts the bar
    /// when it was enabled in the previous session.
    pub(crate) fn top_bar_init(&mut self) {
        self.top_bar = TopBar::load();
        if self.top_bar.settings.enabled {
            self.top_bar_start();
        }
        write_diagnostic_log_entry(
            &format!(
                "TopBar initialized enabled={} hwnd={:?}",
                self.top_bar.settings.enabled, self.top_bar.hwnd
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
            self.top_bar.settings.enabled = true;
            self.top_bar.settings.normalize();
            self.top_bar.settings.save();
            self.top_bar_start();
            write_diagnostic_log_entry("TopBar toggled ON", DiagnosticLogLevel::Info);
        }
    }

    /// Creates the host window, starts providers and shows the capsule.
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
        // SAFETY: creates the top bar host owned by this app.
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
        let disable_transitions = windows::core::BOOL::from(true);
        // SAFETY: plain DWM attribute update.
        let _ = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&raw const disable_transitions).cast(),
                std::mem::size_of::<windows::core::BOOL>() as u32,
            )
        };

        self.top_bar_refresh_theme();
        self.top_bar_reposition();
        self.ensure_top_bar_formats();

        let notify_target = if !self.control_hwnd.0.is_null() {
            self.control_hwnd
        } else {
            hwnd
        };
        let on_dirty = notify_callback(notify_target, TOP_BAR_REFRESH_MESSAGE);
        let providers = &self.top_bar.settings.providers;
        let config = TelemetryConfig {
            cpu_enabled: providers.cpu.enabled,
            cpu_interval_ms: providers.cpu.interval_ms,
            memory_enabled: providers.memory.enabled,
            memory_interval_ms: providers.memory.interval_ms,
            clock_enabled: providers.clock.enabled,
            clock_interval_ms: providers.clock.interval_ms,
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
                "TopBar started hwnd={hwnd:?} dpi={} rect={:?}",
                self.top_bar.dpi, self.top_bar.window_rect
            ),
            DiagnosticLogLevel::Info,
        );
    }

    /// Stops threads and timers, removes the window and releases composition
    /// resources. Idempotent; safe to call from any shutdown path.
    pub(crate) fn top_bar_shutdown(&mut self) {
        let timer_owner = if !self.control_hwnd.0.is_null() {
            self.control_hwnd
        } else {
            self.top_bar.hwnd
        };
        if !timer_owner.0.is_null() {
            // SAFETY: kills the top bar tick timer if it was set.
            unsafe {
                let _ = KillTimer(Some(timer_owner), TOP_BAR_TIMER_ID);
            }
        }
        if !self.top_bar.hwnd.0.is_null() {
            // SAFETY: kills any timer registered on the top bar window itself.
            unsafe {
                let _ = KillTimer(Some(self.top_bar.hwnd), TOP_BAR_TIMER_ID);
            }
        }
        if self.top_bar.hover_frame_token != 0 {
            self.scheduler.cancel(self.top_bar.hover_frame_token);
            self.top_bar.hover_frame_token = 0;
        }
        // 1. Stop provider threads first so no notification races shutdown.
        if let Some(mut hub) = self.top_bar.hub.take() {
            hub.stop_all();
        }
        // 2. Drop composition resources before destroying the window.
        self.top_bar.surface = None;
        self.top_bar.visual = None;
        self.top_bar.target = None;
        self.top_bar.surface_width = 0;
        self.top_bar.surface_height = 0;
        let hwnd = self.top_bar.hwnd;
        if window_valid(hwnd) {
            // SAFETY: destroys the top bar host window owned by this app.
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
        self.top_bar.formats = None;
        self.top_bar.formats_dpi = 0;
        self.top_bar.render_error_logged = false;
    }

    fn top_bar_refresh_theme(&mut self) -> bool {
        let follow_light = self.is_light_content_theme();
        let system_light = crate::app::app_context_commands::is_windows_app_light_theme_enabled();
        let tokens = resolve_theme(&self.top_bar.settings.theme, follow_light, system_light);
        let changed = tokens != self.top_bar.tokens;
        if changed {
            self.top_bar.tokens = tokens;
            self.top_bar.light_theme = tokens.light;
        }
        changed
    }

    /// Computes the target monitor rect, moves the host window and resets the
    /// composition surface when the pixel size changed. Returns true if the
    /// window geometry changed.
    pub(crate) fn top_bar_reposition(&mut self) -> bool {
        let hwnd = self.top_bar.hwnd;
        if !window_valid(hwnd) {
            return false;
        }
        let policy = self.top_bar.settings.monitor.clone();
        let Some(monitor) = query_target_monitor(&policy, hwnd) else {
            return false;
        };
        let capsule = floating_capsule_rect(
            &monitor,
            self.top_bar.settings.height_dip,
            self.top_bar.settings.capsule_width_dip,
            self.top_bar.settings.top_gap_dip,
        );
        let pad = dip_to_px(SHADOW_PAD_DIP, monitor.dpi);
        let window_rect = inflate_rect(capsule, pad, pad);
        let capsule_client_rect = RECT {
            left: pad,
            top: pad,
            right: pad + (capsule.right - capsule.left),
            bottom: pad + (capsule.bottom - capsule.top),
        };
        let old_rect = self.top_bar.window_rect;
        let old_dpi = self.top_bar.dpi;
        let size_changed = self.top_bar.surface_width
            != (window_rect.right - window_rect.left).max(0) as u32
            || self.top_bar.surface_height
                != (window_rect.bottom - window_rect.top).max(0) as u32;
        self.top_bar.dpi = monitor.dpi;
        self.top_bar.window_rect = window_rect;
        self.top_bar.capsule_client_rect = capsule_client_rect;
        let layout = layout_top_bar(
            capsule_client_rect,
            monitor.dpi,
            &self.top_bar.settings.item_order,
        );
        self.top_bar.cell_rects = layout.cells.iter().map(|cell| cell.rect).collect();
        let rect_changed = !rects_equal(&old_rect, &window_rect);
        let width = (window_rect.right - window_rect.left).max(1);
        let height = (window_rect.bottom - window_rect.top).max(1);
        if rect_changed || old_dpi != monitor.dpi || self.top_bar.surface_width == 0 {
            // SAFETY: plain window placement; never activates the bar.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    window_rect.left,
                    window_rect.top,
                    width,
                    height,
                    SWP_NOACTIVATE,
                );
            }
        }
        if size_changed || old_dpi != monitor.dpi {
            self.top_bar.surface = None;
            self.top_bar.surface_width = 0;
            self.top_bar.surface_height = 0;
            self.top_bar.formats = None;
            self.top_bar.formats_dpi = 0;
        }
        rect_changed || old_dpi != monitor.dpi
    }

    fn top_bar_invalidate(&self) {
        let hwnd = self.top_bar.hwnd;
        if self.top_bar.visible && window_valid(hwnd) {
            // SAFETY: plain invalidation of the top bar host.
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
            // SAFETY: creates the composition target for the top bar host.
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
        // SAFETY: binds the surface to the top bar visual.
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
        // SAFETY: begins and ends the paint cycle for the top bar host.
        let dc = unsafe { BeginPaint(hwnd, &mut paint) };
        if dc.0.is_null() {
            return;
        }
        if self.top_bar.visible {
            let _ = self.render_top_bar_frame();
        }
        // SAFETY: balances `BeginPaint`.
        let _ = unsafe { EndPaint(hwnd, &paint) };
    }

    fn render_top_bar_frame(&mut self) -> bool {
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
        let Some(formats_ref) = self.top_bar.formats.as_ref() else {
            return false;
        };
        // Text formats are rebuilt on DPI changes in `top_bar_tick`; if they
        // are missing here the render is skipped until the next tick.
        let _ = formats_ref;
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
        let scale = dpi.max(96) as f32 / 96.0;
        let capsule = self.top_bar.capsule_client_rect;
        let height = (capsule.bottom - capsule.top).max(1) as f32;
        let radius = height * 0.5;
        let transparent = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };

        // Soft diffuse shadow: a few low-alpha rounded layers behind the glass.
        let pad_px = dip_to_px(SHADOW_PAD_DIP, dpi);
        for layer in 0..4 {
            let expand = (pad_px * (4 - layer)) / 4;
            let layer_rect = inflate_rect(capsule, expand, expand);
            let layer_rect = RECT {
                top: layer_rect.top + dip_to_px(1, dpi),
                bottom: layer_rect.bottom + dip_to_px(1, dpi),
                ..layer_rect
            };
            let alpha = tokens.shadow_rgba[3] * (0.30 + 0.12 * layer as f32);
            let fill = color(tokens.shadow_rgba, alpha / tokens.shadow_rgba[3].max(0.001));
            self.draw_d2d_rounded_rectangle_stroke_impl(
                target,
                layer_rect,
                radius + expand as f32,
                fill,
                transparent,
                0.0,
            );
        }

        // Frosted surface + 1 px soft border.
        self.draw_d2d_rounded_rectangle_stroke_impl(
            target,
            capsule,
            radius,
            color(tokens.surface_rgba, 1.0),
            color(tokens.stroke_rgba, 1.0),
            (1.0 * scale).max(1.0),
        );

        let layout = layout_top_bar(capsule, dpi, &self.top_bar.settings.item_order);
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

        // Hover highlight behind the active cell.
        if let Some(hover_index) = self.top_bar.hover_cell {
            if self.top_bar.hover_progress > 0.01 {
                if let Some(cell) = layout.cells.get(hover_index) {
                    let progress = self.top_bar.hover_progress;
                    self.draw_d2d_rounded_rectangle_stroke_impl(
                        target,
                        cell.rect,
                        dip_to_px(8, dpi) as f32,
                        color(tokens.hover_tint_rgba, progress),
                        color(tokens.hover_stroke_rgba, progress),
                        1.0,
                    );
                }
            }
        }

        // Brand mark: accent rounded square with a minimal 2x2 dot motif.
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
                let dot_rect = RECT {
                    left,
                    top,
                    right: left + dot,
                    bottom: top + dot,
                };
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    target,
                    dot_rect,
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

        // Telemetry cells. Value slots are fixed-width and right aligned so
        // digit changes never shift neighbors.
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
        let _ = layout;
    }

    /// Periodic UI-thread refresh: resolves theme, repositions every ~1 s,
    /// compares the rendered signature and repaints only when it changed.
    pub(crate) fn top_bar_tick(&mut self) {
        if !window_valid(self.top_bar.hwnd) || self.top_bar.hub.is_none() {
            return;
        }
        let mut dirty = self.top_bar_refresh_theme();
        self.top_bar.monitor_check_counter = self.top_bar.monitor_check_counter.wrapping_add(1);
        if self.top_bar.monitor_check_counter % 4 == 0 && self.top_bar_reposition() {
            dirty = true;
        }
        // Ensure text formats exist for the current DPI before comparing.
        if self.ensure_top_bar_formats() {
            dirty = true;
        }
        let snapshot = self
            .top_bar
            .hub
            .as_ref()
            .map(TelemetryHub::snapshot)
            .unwrap_or_default();
        let signature = top_bar_signature(&snapshot, self.top_bar.tokens.light);
        if signature != self.top_bar.last_signature {
            self.top_bar.last_signature = signature;
            dirty = true;
        }
        if dirty {
            self.top_bar_invalidate();
        }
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
                let mut point = screen_point_from_lparam(lparam);
                // SAFETY: converts coordinates for the live top bar host.
                let _ = unsafe { ScreenToClient(hwnd, &mut point) };
                if self.top_bar.visible && point_in_rect(&self.top_bar.capsule_client_rect, point)
                {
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
                // SAFETY: registers a leave notification for the top bar.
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
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP => LRESULT(0),
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                self.top_bar_reposition();
                self.top_bar.formats = None;
                self.top_bar.formats_dpi = 0;
                self.ensure_top_bar_formats();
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
        .map(|sample| format_bytes_compact(sample.used_bytes))
        .unwrap_or_else(|| PLACEHOLDER.to_owned());
    let (time, date) = match snapshot.clock.as_ref() {
        Some(clock) => (clock.time_text.as_str(), clock.date_text.as_str()),
        None => (PLACEHOLDER, PLACEHOLDER),
    };
    format!("{cpu}|{memory}|{time}|{date}|{light}")
}

