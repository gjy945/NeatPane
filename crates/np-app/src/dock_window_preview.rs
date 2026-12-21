//! Port of the legacy `src/dock_window_preview.cpp` / `.h`.
//!
//! Topmost non-activating popup with live DWM thumbnails for one Dock item's
//! windows, including grid layout, close buttons, hover/transition retention
//! and the delayed hover controller used by the Dock.

use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateRoundRectRgn, CreateSolidBrush, DeleteObject,
    DrawTextW, EndPaint, FillRect, GetMonitorInfoW, GetStockObject, LineTo, MonitorFromPoint,
    MoveToEx, RoundRect, SelectObject, SetBkMode, SetTextColor, SetWindowRgn, UpdateWindow,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_END_ELLIPSIS,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_NORMAL, HGDIOBJ, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, NULL_PEN, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW,
    GetWindowRect, IsWindow, IsWindowVisible, KillTimer, LoadCursorW, RegisterClassExW, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, UnregisterClassW, CREATESTRUCTW, CS_DBLCLKS,
    GWLP_HWNDPARENT, GWLP_USERDATA, HWND_TOPMOST, IDC_HAND, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOREDRAW, SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SW_HIDE, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCCREATE,
    WM_NCDESTROY, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_CLIPCHILDREN, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP,
};

use windows::Win32::Foundation::GetLastError;

use crate::dock_settings::DockPosition;

const DOCK_WINDOW_PREVIEW_CLASS: &str = "NeatPaneDockWindowPreview";
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
const HIDE_TIMER_ID: usize = 1;
const TRANSITION_HIDE_DELAY_MS: u32 = 120;

/// One window shown in the preview grid.
#[derive(Debug, Clone)]
pub struct DockWindowPreviewItem {
    /// Previewed window.
    pub window: HWND,
    /// Window title.
    pub title: String,
}

/// Computed grid geometry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DockWindowPreviewGrid {
    /// Columns.
    pub columns: i32,
    /// Rows.
    pub rows: i32,
    /// Card width.
    pub card_width: i32,
    /// Card height.
    pub card_height: i32,
    /// Panel width.
    pub panel_width: i32,
    /// Panel height.
    pub panel_height: i32,
}

/// Z-order policy for the preview window.
#[derive(Debug, Clone, Copy)]
pub struct DockWindowPreviewZOrderPolicy {
    /// Window to insert after (null keeps the current order).
    pub insert_after: HWND,
    /// `SetWindowPos` flags.
    pub flags: windows::Win32::UI::WindowsAndMessaging::SET_WINDOW_POS_FLAGS,
}

/// State transition produced by [`DockPreviewHoverController::update_target`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DockPreviewHoverTransition {
    /// Arm the hover timer.
    pub arm_timer: bool,
    /// Cancel the hover timer.
    pub cancel_timer: bool,
    /// Keep the preview visible.
    pub keep_preview_visible: bool,
    /// Schedule the preview hide.
    pub schedule_preview_hide: bool,
}

fn scale_for_dpi(value: i32, dpi: u32) -> i32 {
    ((i64::from(value) * i64::from(dpi) + 48) / 96) as i32
}

fn mul_div_floor(value: i64, numerator: i64, denominator: i64) -> i32 {
    if denominator == 0 {
        return 0;
    }
    (value * numerator / denominator) as i32
}

fn pt_in_rect(rect: &RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

fn is_rect_empty(rect: &RECT) -> bool {
    rect.left >= rect.right || rect.top >= rect.bottom
}

fn contains_screen_point(rect: &RECT, point: POINT) -> bool {
    pt_in_rect(rect, point)
}

fn get_x_lparam(lparam: LPARAM) -> i32 {
    (lparam.0 & 0xffff) as u16 as i16 as i32
}

fn get_y_lparam(lparam: LPARAM) -> i32 {
    ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32
}

fn rgb(r: u32, g: u32, b: u32) -> COLORREF {
    COLORREF(r | (g << 8) | (b << 16))
}

fn gdi(handle: *mut c_void) -> HGDIOBJ {
    HGDIOBJ(handle)
}

fn is_point_in_triangle(point: POINT, first: POINT, second: POINT, third: POINT) -> bool {
    let cross = |line_start: POINT, line_end: POINT, target: POINT| {
        i64::from(line_end.x - line_start.x) * i64::from(target.y - line_start.y)
            - i64::from(line_end.y - line_start.y) * i64::from(target.x - line_start.x)
    };
    let first_side = cross(first, second, point);
    let second_side = cross(second, third, point);
    let third_side = cross(third, first, point);
    let has_negative = first_side < 0 || second_side < 0 || third_side < 0;
    let has_positive = first_side > 0 || second_side > 0 || third_side > 0;
    !(has_negative && has_positive)
}

fn fit_thumbnail_rect(bounds: RECT, source_size: SIZE) -> RECT {
    let available_width = (bounds.right - bounds.left).max(1);
    let available_height = (bounds.bottom - bounds.top).max(1);
    if source_size.cx <= 0 || source_size.cy <= 0 {
        return bounds;
    }
    let scale = (f64::from(available_width) / f64::from(source_size.cx))
        .min(f64::from(available_height) / f64::from(source_size.cy));
    let width = ((f64::from(source_size.cx) * scale).round() as i32).max(1);
    let height = ((f64::from(source_size.cy) * scale).round() as i32).max(1);
    let left = bounds.left + (available_width - width) / 2;
    let top = bounds.top + (available_height - height) / 2;
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

struct MonitorContext {
    dpi: u32,
    work_area: RECT,
}

fn resolve_monitor_context(anchor_center: POINT) -> MonitorContext {
    // SAFETY: plain monitor queries.
    unsafe {
        let monitor = MonitorFromPoint(anchor_center, MONITOR_DEFAULTTONEAREST);
        let mut monitor_info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut monitor_info).as_bool() {
            monitor_info.rcWork = RECT {
                left: 0,
                top: 0,
                right: windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                    windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN,
                ),
                bottom: windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                    windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN,
                ),
            };
        }
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_err() {
            dpi_x = 96;
        }
        MonitorContext {
            dpi: dpi_x.max(96),
            work_area: monitor_info.rcWork,
        }
    }
}

fn resolve_panel_placement(
    anchor_screen: RECT,
    dock_position: DockPosition,
    panel_size: SIZE,
    work_area: &RECT,
    dpi: u32,
) -> RECT {
    if is_rect_empty(&anchor_screen) || panel_size.cx <= 0 || panel_size.cy <= 0 {
        return RECT::default();
    }
    let panel_width = panel_size.cx.max(1);
    let panel_height = panel_size.cy.max(1);
    let anchor_center = POINT {
        x: (anchor_screen.left + anchor_screen.right) / 2,
        y: (anchor_screen.top + anchor_screen.bottom) / 2,
    };
    let gap = scale_for_dpi(10, dpi);
    let mut left = anchor_center.x - panel_width / 2;
    let mut top = anchor_screen.top - gap - panel_height;
    match dock_position {
        DockPosition::Top => top = anchor_screen.bottom + gap,
        DockPosition::Left => {
            left = anchor_screen.right + gap;
            top = anchor_center.y - panel_height / 2;
        }
        DockPosition::Right => {
            left = anchor_screen.left - gap - panel_width;
            top = anchor_center.y - panel_height / 2;
        }
        DockPosition::Bottom => {}
    }
    left = left.clamp(
        work_area.left,
        work_area.left.max(work_area.right - panel_width),
    );
    top = top.clamp(
        work_area.top,
        work_area.top.max(work_area.bottom - panel_height),
    );
    RECT {
        left,
        top,
        right: left + panel_width,
        bottom: top + panel_height,
    }
}

/// Legacy `ResolveDockWindowPreviewZOrderPolicy`.
#[must_use]
pub fn resolve_dock_window_preview_z_order_policy(
    use_dock_layer: bool,
    was_visible: bool,
) -> DockWindowPreviewZOrderPolicy {
    use windows::Win32::UI::WindowsAndMessaging::SET_WINDOW_POS_FLAGS;
    let mut flags =
        SET_WINDOW_POS_FLAGS(SWP_NOACTIVATE.0 | if was_visible { 0 } else { SWP_NOREDRAW.0 });
    let mut insert_after = if use_dock_layer {
        HWND::default()
    } else {
        HWND_TOPMOST
    };
    if use_dock_layer {
        flags = SET_WINDOW_POS_FLAGS(flags.0 | SWP_NOZORDER.0 | SWP_NOOWNERZORDER.0);
        insert_after = HWND::default();
    }
    DockWindowPreviewZOrderPolicy {
        insert_after,
        flags,
    }
}

/// Legacy `CalculateDockWindowPreviewGrid`.
#[must_use]
pub fn calculate_dock_window_preview_grid(
    item_count: usize,
    maximum_width: i32,
    maximum_height: i32,
    dpi: u32,
) -> DockWindowPreviewGrid {
    let mut result = DockWindowPreviewGrid::default();
    if item_count == 0 || maximum_width <= 0 || maximum_height <= 0 {
        return result;
    }
    let padding = scale_for_dpi(10, dpi).max(1);
    let gap = scale_for_dpi(8, dpi).max(1);
    let desired_card_width = scale_for_dpi(210, dpi).max(1);
    let desired_card_height = scale_for_dpi(156, dpi).max(1);
    let count = item_count.min(i32::MAX as usize) as i32;

    let mut best_scale = -1.0f64;
    let mut best_rows = i32::MAX;
    let mut best_columns = 1;
    for columns in 1..=count {
        let rows = (count + columns - 1) / columns;
        let horizontal_chrome = padding * 2 + gap * (columns - 1).max(0);
        let vertical_chrome = padding * 2 + gap * (rows - 1).max(0);
        if horizontal_chrome >= maximum_width || vertical_chrome >= maximum_height {
            continue;
        }
        let width_scale =
            f64::from(maximum_width - horizontal_chrome) / f64::from(desired_card_width * columns);
        let height_scale =
            f64::from(maximum_height - vertical_chrome) / f64::from(desired_card_height * rows);
        let scale = 1.0f64.min(width_scale).min(height_scale);
        if scale <= 0.0 {
            continue;
        }
        if scale > best_scale + 0.001 || ((scale - best_scale).abs() <= 0.001 && rows < best_rows) {
            best_scale = scale;
            best_rows = rows;
            best_columns = columns;
        }
    }
    if best_scale <= 0.0 {
        best_scale = 0.1;
    }
    result.columns = best_columns;
    result.rows = (count + best_columns - 1) / best_columns;
    result.card_width = (f64::from(desired_card_width) * best_scale)
        .floor()
        .max(1.0) as i32;
    result.card_height = (f64::from(desired_card_height) * best_scale)
        .floor()
        .max(1.0) as i32;
    result.panel_width =
        padding * 2 + result.card_width * result.columns + gap * (result.columns - 1).max(0);
    result.panel_height =
        padding * 2 + result.card_height * result.rows + gap * (result.rows - 1).max(0);
    result
}

/// Legacy `CalculateDockWindowPreviewCardRects`.
#[must_use]
pub fn calculate_dock_window_preview_card_rects(
    item_count: usize,
    grid: &DockWindowPreviewGrid,
    dpi: u32,
) -> Vec<RECT> {
    let mut cards = Vec::new();
    if item_count == 0
        || grid.columns <= 0
        || grid.rows <= 0
        || grid.card_width <= 0
        || grid.card_height <= 0
        || grid.panel_width <= 0
        || grid.panel_height <= 0
    {
        return cards;
    }
    let gap = scale_for_dpi(8, dpi).max(1);
    let padding = scale_for_dpi(10, dpi).max(1);
    cards.reserve(item_count);
    let mut row_start_index = 0usize;
    for row in 0..grid.rows {
        if row_start_index >= item_count {
            break;
        }
        let items_in_row = (grid.columns as usize).min(item_count - row_start_index) as i32;
        let row_width = items_in_row * grid.card_width + (items_in_row - 1).max(0) * gap;
        let row_left = padding.max((grid.panel_width - row_width) / 2);
        let top = padding + row * (grid.card_height + gap);
        for column in 0..items_in_row {
            let left = row_left + column * (grid.card_width + gap);
            cards.push(RECT {
                left,
                top,
                right: left + grid.card_width,
                bottom: top + grid.card_height,
            });
        }
        row_start_index += items_in_row as usize;
    }
    cards
}

/// Legacy `CalculateDockWindowPreviewCloseButtonRect`.
#[must_use]
pub fn calculate_dock_window_preview_close_button_rect(card_rect: &RECT, dpi: u32) -> RECT {
    let width = (card_rect.right - card_rect.left).max(0);
    let height = (card_rect.bottom - card_rect.top).max(0);
    if width <= 0 || height <= 0 {
        return RECT::default();
    }
    let title_height = scale_for_dpi(34, dpi).min((height / 3).max(1));
    let inset = scale_for_dpi(6, dpi).max(1).min((width / 4).max(1));
    let vertical_padding = scale_for_dpi(6, dpi).max(1);
    let button_size = scale_for_dpi(20, dpi)
        .min((title_height - vertical_padding * 2).max(1))
        .min((width - inset * 2).max(1))
        .max(1);
    let right = card_rect.right - inset;
    let left = (card_rect.left + inset).max(right - button_size);
    let top = card_rect.top + ((title_height - button_size) / 2).max(0);
    RECT {
        left,
        top,
        right: card_rect.right.min(left + button_size),
        bottom: card_rect.bottom.min(top + button_size),
    }
}

/// Legacy `IsPointInDockWindowPreviewCloseButton`.
#[must_use]
pub fn is_point_in_dock_window_preview_close_button(
    point: POINT,
    card_rect: &RECT,
    dpi: u32,
) -> bool {
    let close_button = calculate_dock_window_preview_close_button_rect(card_rect, dpi);
    !is_rect_empty(&close_button) && pt_in_rect(&close_button, point)
}

/// Legacy `IsPointInDockPreviewTransitionRegion`.
#[must_use]
pub fn is_point_in_dock_preview_transition_region(
    screen_point: POINT,
    transition_origin_screen: POINT,
    anchor_screen: &RECT,
    preview_screen: &RECT,
    dock_position: DockPosition,
    tolerance: i32,
) -> bool {
    if is_rect_empty(anchor_screen) || is_rect_empty(preview_screen) {
        return false;
    }
    let tolerance = tolerance.max(0);
    let apex = transition_origin_screen;
    let (base_start, base_end, anchor_edge_start, anchor_edge_end) = match dock_position {
        DockPosition::Top => (
            POINT {
                x: preview_screen.left - tolerance,
                y: preview_screen.top - tolerance,
            },
            POINT {
                x: preview_screen.right + tolerance,
                y: preview_screen.top - tolerance,
            },
            POINT {
                x: anchor_screen.left - tolerance,
                y: anchor_screen.bottom + tolerance,
            },
            POINT {
                x: anchor_screen.right + tolerance,
                y: anchor_screen.bottom + tolerance,
            },
        ),
        DockPosition::Left => (
            POINT {
                x: preview_screen.left - tolerance,
                y: preview_screen.top - tolerance,
            },
            POINT {
                x: preview_screen.left - tolerance,
                y: preview_screen.bottom + tolerance,
            },
            POINT {
                x: anchor_screen.right + tolerance,
                y: anchor_screen.top - tolerance,
            },
            POINT {
                x: anchor_screen.right + tolerance,
                y: anchor_screen.bottom + tolerance,
            },
        ),
        DockPosition::Right => (
            POINT {
                x: preview_screen.right + tolerance,
                y: preview_screen.top - tolerance,
            },
            POINT {
                x: preview_screen.right + tolerance,
                y: preview_screen.bottom + tolerance,
            },
            POINT {
                x: anchor_screen.left - tolerance,
                y: anchor_screen.top - tolerance,
            },
            POINT {
                x: anchor_screen.left - tolerance,
                y: anchor_screen.bottom + tolerance,
            },
        ),
        DockPosition::Bottom => (
            POINT {
                x: preview_screen.left - tolerance,
                y: preview_screen.bottom + tolerance,
            },
            POINT {
                x: preview_screen.right + tolerance,
                y: preview_screen.bottom + tolerance,
            },
            POINT {
                x: anchor_screen.left - tolerance,
                y: anchor_screen.top - tolerance,
            },
            POINT {
                x: anchor_screen.right + tolerance,
                y: anchor_screen.top - tolerance,
            },
        ),
    };

    // Keep the cursor-to-preview aim triangle, then cover the complete
    // icon-facing edge with two additional triangles. Windows can coalesce
    // WM_MOUSEMOVE messages, so a single sampled apex is not a reliable
    // representation of the point where the pointer actually left the icon.
    is_point_in_triangle(screen_point, apex, base_start, base_end)
        || is_point_in_triangle(screen_point, anchor_edge_start, base_start, base_end)
        || is_point_in_triangle(screen_point, anchor_edge_start, base_end, anchor_edge_end)
}

/// Delayed hover and post-click suppression controller for the Dock preview.
#[derive(Debug, Default)]
pub struct DockPreviewHoverController {
    current_target: String,
    pending_target: String,
    shown_target: String,
    suppressed_target: String,
    timer_armed: bool,
}

impl DockPreviewHoverController {
    /// Legacy `UpdateTarget`.
    pub fn update_target(
        &mut self,
        target_token: &str,
        preview_visible: bool,
        preview_matches_target: bool,
    ) -> DockPreviewHoverTransition {
        let mut transition = DockPreviewHoverTransition::default();
        if target_token != self.current_target {
            if self.timer_armed {
                transition.cancel_timer = true;
            }
            self.timer_armed = false;
            self.pending_target.clear();
            if !self.suppressed_target.is_empty() && target_token != self.suppressed_target {
                self.suppressed_target.clear();
            }
            self.current_target = target_token.to_owned();
        }

        if target_token.is_empty() {
            transition.schedule_preview_hide = preview_visible;
            return transition;
        }
        if preview_visible && preview_matches_target {
            transition.keep_preview_visible = true;
            return transition;
        }
        if preview_visible {
            transition.schedule_preview_hide = true;
        }
        if target_token == self.suppressed_target {
            return transition;
        }
        if !self.timer_armed {
            self.pending_target = target_token.to_owned();
            self.timer_armed = true;
            transition.arm_timer = true;
        }
        transition
    }

    /// Legacy `ConsumeTimer`.
    pub fn consume_timer(&mut self, observed_target_token: &str) -> bool {
        let accepted = self.timer_armed
            && !self.pending_target.is_empty()
            && self.pending_target == self.current_target
            && self.pending_target == observed_target_token
            && self.pending_target != self.suppressed_target;
        self.timer_armed = false;
        self.pending_target.clear();
        accepted
    }

    /// Legacy `SuppressForActivation`.
    pub fn suppress_for_activation(&mut self) -> bool {
        let cancel_timer = self.timer_armed;
        self.timer_armed = false;
        self.pending_target.clear();
        self.suppressed_target = if !self.shown_target.is_empty() {
            self.shown_target.clone()
        } else {
            self.current_target.clone()
        };
        self.shown_target.clear();
        cancel_timer
    }

    /// Legacy `MarkPreviewShown`.
    pub fn mark_preview_shown(&mut self, target_token: &str) {
        self.shown_target = target_token.to_owned();
    }

    /// Legacy `Reset`.
    pub fn reset(&mut self) {
        self.current_target.clear();
        self.pending_target.clear();
        self.shown_target.clear();
        self.suppressed_target.clear();
        self.timer_armed = false;
    }

    /// Current target token.
    #[must_use]
    pub fn current_target(&self) -> &str {
        &self.current_target
    }

    /// Suppressed target token.
    #[must_use]
    pub fn suppressed_target(&self) -> &str {
        &self.suppressed_target
    }

    /// Whether the hover timer is armed.
    #[must_use]
    pub fn timer_armed(&self) -> bool {
        self.timer_armed
    }
}
const DWM_TNP_RECTDESTINATION: u32 = 0x1;
const DWM_TNP_VISIBLE: u32 = 0x4;
const DWM_TNP_OPACITY: u32 = 0x8;
const DWM_TNP_SOURCECLIENTAREAONLY: u32 = 0x10;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct DwmThumbnailProperties {
    dw_flags: u32,
    rc_destination: RECT,
    rc_source: RECT,
    opacity: u8,
    visible: windows::core::BOOL,
    source_client_area_only: windows::core::BOOL,
}

type DwmRegisterThumbnailFn = unsafe extern "system" fn(HWND, HWND, *mut isize) -> i32;
type DwmUnregisterThumbnailFn = unsafe extern "system" fn(isize) -> i32;
type DwmQueryThumbnailSourceSizeFn = unsafe extern "system" fn(isize, *mut SIZE) -> i32;
type DwmUpdateThumbnailPropertiesFn =
    unsafe extern "system" fn(isize, *const DwmThumbnailProperties) -> i32;
type DwmSetWindowAttributeFn = unsafe extern "system" fn(HWND, u32, *const c_void, u32) -> i32;

struct DwmFns {
    register: Option<DwmRegisterThumbnailFn>,
    unregister: Option<DwmUnregisterThumbnailFn>,
    query_size: Option<DwmQueryThumbnailSourceSizeFn>,
    update_properties: Option<DwmUpdateThumbnailPropertiesFn>,
    set_window_attribute: Option<DwmSetWindowAttributeFn>,
}

fn load_function<T: Copy>(module: windows::Win32::Foundation::HMODULE, name: &str) -> Option<T> {
    // `GetProcAddress` requires a NUL-terminated export name; `&str` bytes are
    // not terminated, so appending one is mandatory.
    let mut name_bytes = name.as_bytes().to_vec();
    name_bytes.push(0);
    // SAFETY: the module stays loaded for the process lifetime and each name
    // carries a verified signature.
    unsafe {
        let address = GetProcAddress(module, windows::core::PCSTR(name_bytes.as_ptr()))?;
        Some(std::mem::transmute_copy::<
            unsafe extern "system" fn() -> isize,
            T,
        >(&address))
    }
}

fn dwm_fns() -> &'static DwmFns {
    static FNS: OnceLock<DwmFns> = OnceLock::new();
    FNS.get_or_init(|| {
        // SAFETY: plain module lookup; failures leave every pointer empty.
        unsafe {
            let module = LoadLibraryW(windows::core::w!("dwmapi.dll")).ok();
            let Some(module) = module else {
                return DwmFns {
                    register: None,
                    unregister: None,
                    query_size: None,
                    update_properties: None,
                    set_window_attribute: None,
                };
            };
            DwmFns {
                register: load_function(module, "DwmRegisterThumbnail"),
                unregister: load_function(module, "DwmUnregisterThumbnail"),
                query_size: load_function(module, "DwmQueryThumbnailSourceSize"),
                update_properties: load_function(module, "DwmUpdateThumbnailProperties"),
                set_window_attribute: load_function(module, "DwmSetWindowAttribute"),
            }
        }
    })
}

/// Topmost non-activating preview of one Dock item's windows.
pub struct DockWindowPreview {
    instance: HINSTANCE,
    hwnd: HWND,
    activate_callback: Option<Box<dyn FnMut(HWND)>>,
    close_callback: Option<Box<dyn FnMut(HWND)>>,
    items: Vec<DockWindowPreviewItem>,
    card_rects: Vec<RECT>,
    thumbnail_rects: Vec<RECT>,
    thumbnails: Vec<isize>,
    panel_size: SIZE,
    anchor_screen: RECT,
    dock_position: DockPosition,
    light_theme: bool,
    tracking_mouse: bool,
    hovered_index: i32,
    hovered_close_index: i32,
    dpi: u32,
    transition_origin_screen: POINT,
    has_transition_origin: bool,
}

impl Default for DockWindowPreview {
    fn default() -> Self {
        Self {
            instance: HINSTANCE::default(),
            hwnd: HWND::default(),
            activate_callback: None,
            close_callback: None,
            items: Vec::new(),
            card_rects: Vec::new(),
            thumbnail_rects: Vec::new(),
            thumbnails: Vec::new(),
            panel_size: SIZE::default(),
            anchor_screen: RECT::default(),
            dock_position: DockPosition::Bottom,
            light_theme: false,
            tracking_mouse: false,
            hovered_index: -1,
            hovered_close_index: -1,
            dpi: 96,
            transition_origin_screen: POINT::default(),
            has_transition_origin: false,
        }
    }
}

impl Drop for DockWindowPreview {
    fn drop(&mut self) {
        self.unregister_thumbnails();
        // SAFETY: plain window/class cleanup.
        unsafe {
            if !self.hwnd.0.is_null() {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND::default();
            if !self.instance.0.is_null() {
                let _ = UnregisterClassW(
                    windows::core::w!("NeatPaneDockWindowPreview"),
                    Some(self.instance),
                );
            }
        }
    }
}

impl DockWindowPreview {
    /// Creates an unattached preview.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Native window handle, or null before the first show.
    #[must_use]
    pub fn get_window(&self) -> HWND {
        self.hwnd
    }

    /// Registers the preview window class.
    pub fn initialize(
        &mut self,
        instance: HINSTANCE,
        activate_callback: Option<Box<dyn FnMut(HWND)>>,
        close_callback: Option<Box<dyn FnMut(HWND)>>,
    ) -> bool {
        self.instance = instance;
        self.activate_callback = activate_callback;
        self.close_callback = close_callback;
        let window_class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(window_proc),
            hInstance: self.instance,
            hCursor: unsafe { LoadCursorW(None, IDC_HAND) }.unwrap_or_default(),
            lpszClassName: windows::core::w!("NeatPaneDockWindowPreview"),
            ..Default::default()
        };
        // SAFETY: plain window class registration.
        unsafe {
            RegisterClassExW(&window_class) != 0
                || GetLastError() == windows::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS
        }
    }

    fn ensure_window(&mut self) -> bool {
        // SAFETY: plain window queries and creation.
        unsafe {
            if !self.hwnd.0.is_null() && IsWindow(Some(self.hwnd)).as_bool() {
                return true;
            }
            if self.instance.0.is_null() {
                return false;
            }
            self.hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                windows::core::w!("NeatPaneDockWindowPreview"),
                windows::core::w!("Dock Window Preview"),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(self.instance),
                Some(self as *const DockWindowPreview as *const c_void),
            )
            .unwrap_or_default();
            !self.hwnd.0.is_null()
        }
    }

    /// Shows the preview for the given windows.
    pub fn show(
        &mut self,
        items: &[DockWindowPreviewItem],
        anchor_screen: RECT,
        dock_position: DockPosition,
        light_theme: bool,
        dock_layer_owner: Option<HWND>,
    ) {
        if !self.ensure_window() {
            return;
        }
        let mut seen = HashSet::new();
        self.items.clear();
        self.items.reserve(items.len());
        for item in items {
            // SAFETY: plain window validity query.
            let valid =
                !item.window.0.is_null() && unsafe { IsWindow(Some(item.window)).as_bool() };
            if !valid || !seen.insert(item.window.0 as isize) {
                continue;
            }
            self.items.push(item.clone());
        }
        if self.items.is_empty() {
            self.hide();
            return;
        }

        self.anchor_screen = anchor_screen;
        self.dock_position = dock_position;
        self.light_theme = light_theme;
        self.hovered_index = -1;
        self.hovered_close_index = -1;
        let anchor_center = POINT {
            x: (anchor_screen.left + anchor_screen.right) / 2,
            y: (anchor_screen.top + anchor_screen.bottom) / 2,
        };
        self.transition_origin_screen = anchor_center;
        self.has_transition_origin = true;
        // SAFETY: plain cursor query.
        unsafe {
            let mut pointer = POINT::default();
            if windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pointer).is_ok()
                && contains_screen_point(&self.anchor_screen, pointer)
            {
                self.transition_origin_screen = pointer;
            }
        }
        self.keep_visible();

        let context = resolve_monitor_context(anchor_center);
        self.dpi = context.dpi;
        self.layout(context.work_area, self.dpi);

        let panel_width = self.panel_size.cx.max(1);
        let panel_height = self.panel_size.cy.max(1);
        let panel_rect = resolve_panel_placement(
            self.anchor_screen,
            self.dock_position,
            self.panel_size,
            &context.work_area,
            self.dpi,
        );

        let dark_mode: windows::core::BOOL = if self.light_theme {
            false.into()
        } else {
            true.into()
        };
        let corner: i32 = 3;
        if let Some(set_attribute) = dwm_fns().set_window_attribute {
            // SAFETY: attribute buffers live for each call.
            unsafe {
                set_attribute(
                    self.hwnd,
                    20,
                    (&dark_mode as *const windows::core::BOOL).cast(),
                    std::mem::size_of::<windows::core::BOOL>() as u32,
                );
                set_attribute(
                    self.hwnd,
                    33,
                    (&corner as *const i32).cast(),
                    std::mem::size_of::<i32>() as u32,
                );
            }
        }

        // SAFETY: plain window queries and placement.
        unsafe {
            let was_visible = IsWindowVisible(self.hwnd).as_bool();
            let use_dock_layer = dock_layer_owner
                .is_some_and(|owner| !owner.0.is_null() && IsWindow(Some(owner)).as_bool());
            let requested_owner = if use_dock_layer {
                dock_layer_owner.unwrap_or_default()
            } else {
                HWND::default()
            };
            let current_owner = HWND(GetWindowLongPtrW(self.hwnd, GWLP_HWNDPARENT) as *mut c_void);
            let owner_changing = current_owner != requested_owner;
            if owner_changing && was_visible {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            if owner_changing {
                SetWindowLongPtrW(self.hwnd, GWLP_HWNDPARENT, requested_owner.0 as isize);
            }
            let visible_for_update = IsWindowVisible(self.hwnd).as_bool();

            // Prepare the complete preview while it is still hidden. Showing
            // the HWND before applying its region and registering the DWM
            // thumbnails exposes one empty rectangular frame; the floating Dock
            // made that frame especially noticeable because it also performed
            // a second visible Z-order transition.
            // A popup owned by a topmost window is promoted with its owner.
            // Never pass HWND_NOTOPMOST here: Windows would demote the owner
            // and every window in the owned chain, exposing the desktop Dock
            // copy again.
            let z_order =
                resolve_dock_window_preview_z_order_policy(use_dock_layer, visible_for_update);
            let insert_after = if z_order.insert_after.0.is_null() {
                None
            } else {
                Some(z_order.insert_after)
            };
            let _ = SetWindowPos(
                self.hwnd,
                insert_after,
                panel_rect.left,
                panel_rect.top,
                panel_width,
                panel_height,
                z_order.flags,
            );
            let radius = scale_for_dpi(14, self.dpi);
            let region =
                CreateRoundRectRgn(0, 0, panel_width + 1, panel_height + 1, radius, radius);
            if !region.0.is_null() {
                SetWindowRgn(self.hwnd, Some(region), visible_for_update);
            }

            self.register_thumbnails();
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            if !visible_for_update {
                // Ownership already keeps the preview above the floating Dock.
                // Reveal it without another Z-order mutation so the Dock and
                // preview enter the compositor as one stable layer pair.
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    windows::Win32::UI::WindowsAndMessaging::SET_WINDOW_POS_FLAGS(
                        SWP_NOMOVE.0
                            | SWP_NOSIZE.0
                            | SWP_NOZORDER.0
                            | SWP_NOOWNERZORDER.0
                            | SWP_NOACTIVATE.0
                            | SWP_SHOWWINDOW.0,
                    ),
                );
            }
            let _ = UpdateWindow(self.hwnd);
        }
    }

    fn layout(&mut self, monitor_work_area: RECT, dpi: u32) {
        let work_width = (monitor_work_area.right - monitor_work_area.left).max(1);
        let work_height = (monitor_work_area.bottom - monitor_work_area.top).max(1);
        let maximum_width = ((f64::from(work_width) * 0.90).floor() as i32).max(1);
        let maximum_height = ((f64::from(work_height) * 0.78).floor() as i32).max(1);
        let grid = calculate_dock_window_preview_grid(
            self.items.len(),
            maximum_width,
            maximum_height,
            dpi,
        );
        self.panel_size = SIZE {
            cx: grid.panel_width,
            cy: grid.panel_height,
        };
        let title_height = scale_for_dpi(34, dpi).min((grid.card_height / 3).max(1));
        let content_padding = scale_for_dpi(5, dpi).max(1);
        self.card_rects = calculate_dock_window_preview_card_rects(self.items.len(), &grid, dpi);
        self.thumbnail_rects.clear();
        self.thumbnail_rects.reserve(self.items.len());
        for card in &self.card_rects {
            self.thumbnail_rects.push(RECT {
                left: card.left + content_padding,
                top: card.top + title_height,
                right: card.right - content_padding,
                bottom: card.bottom - content_padding,
            });
        }
    }

    fn register_thumbnails(&mut self) {
        self.unregister_thumbnails();
        self.thumbnails.resize(self.items.len(), 0);
        let functions = dwm_fns();
        let (Some(register), Some(update)) = (functions.register, functions.update_properties)
        else {
            return;
        };
        for index in 0..self.items.len() {
            // SAFETY: all DWM handles remain owned by this preview.
            unsafe {
                let mut thumbnail: isize = 0;
                if register(self.hwnd, self.items[index].window, &mut thumbnail) < 0
                    || thumbnail == 0
                {
                    continue;
                }
                let mut source_size = SIZE::default();
                if let Some(query) = functions.query_size {
                    let _ = query(thumbnail, &mut source_size);
                }
                let destination = fit_thumbnail_rect(self.thumbnail_rects[index], source_size);
                let properties = DwmThumbnailProperties {
                    dw_flags: DWM_TNP_RECTDESTINATION
                        | DWM_TNP_VISIBLE
                        | DWM_TNP_OPACITY
                        | DWM_TNP_SOURCECLIENTAREAONLY,
                    rc_destination: destination,
                    rc_source: RECT::default(),
                    opacity: 255,
                    visible: true.into(),
                    source_client_area_only: false.into(),
                };
                if update(thumbnail, &properties) < 0 {
                    if let Some(unregister) = functions.unregister {
                        let _ = unregister(thumbnail);
                    }
                    continue;
                }
                self.thumbnails[index] = thumbnail;
            }
        }
    }

    fn unregister_thumbnails(&mut self) {
        if let Some(unregister) = dwm_fns().unregister {
            for thumbnail in &self.thumbnails {
                if *thumbnail != 0 {
                    // SAFETY: handles registered by this preview.
                    unsafe {
                        let _ = unregister(*thumbnail);
                    }
                }
            }
        }
        self.thumbnails.clear();
    }

    /// Moves the preview with its Dock anchor.
    pub fn update_anchor(&mut self, anchor_screen: RECT, dock_position: DockPosition) {
        // SAFETY: plain window queries.
        unsafe {
            if self.hwnd.0.is_null()
                || !IsWindowVisible(self.hwnd).as_bool()
                || is_rect_empty(&anchor_screen)
                || self.panel_size.cx <= 0
                || self.panel_size.cy <= 0
            {
                return;
            }
        }
        self.anchor_screen = anchor_screen;
        self.dock_position = dock_position;
        // SAFETY: plain cursor query.
        unsafe {
            let mut pointer = POINT::default();
            if windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pointer).is_ok()
                && contains_screen_point(&self.anchor_screen, pointer)
            {
                self.transition_origin_screen = pointer;
                self.has_transition_origin = true;
            }
        }
        let anchor_center = POINT {
            x: (self.anchor_screen.left + self.anchor_screen.right) / 2,
            y: (self.anchor_screen.top + self.anchor_screen.bottom) / 2,
        };
        let context = resolve_monitor_context(anchor_center);
        if context.dpi != self.dpi {
            // Cross-monitor DPI change: cards and thumbnail targets must be
            // re-laid out for the new DPI.
            self.dpi = context.dpi;
            self.layout(context.work_area, self.dpi);
            self.register_thumbnails();
        }
        let panel_rect = resolve_panel_placement(
            self.anchor_screen,
            self.dock_position,
            self.panel_size,
            &context.work_area,
            self.dpi,
        );
        // SAFETY: plain window placement and invalidation.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                panel_rect.left,
                panel_rect.top,
                self.panel_size.cx,
                self.panel_size.cy,
                windows::Win32::UI::WindowsAndMessaging::SET_WINDOW_POS_FLAGS(
                    SWP_NOACTIVATE.0
                        | SWP_NOZORDER.0
                        | SWP_NOOWNERZORDER.0
                        | SWP_NOSENDCHANGING.0
                        | SWP_NOREDRAW.0,
                ),
            );
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// Hides the preview and releases its thumbnails.
    pub fn hide(&mut self) {
        // SAFETY: plain window visibility call.
        unsafe {
            if !self.hwnd.0.is_null() {
                let _ = KillTimer(Some(self.hwnd), HIDE_TIMER_ID);
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        self.unregister_thumbnails();
        self.items.clear();
        self.card_rects.clear();
        self.thumbnail_rects.clear();
        self.panel_size = SIZE::default();
        self.hovered_index = -1;
        self.hovered_close_index = -1;
        self.tracking_mouse = false;
        self.has_transition_origin = false;
    }

    /// Schedules hiding unless the pointer is on or travelling to the preview.
    pub fn schedule_hide(&mut self) {
        if !self.is_visible() {
            return;
        }
        // SAFETY: plain cursor and window rectangle queries.
        unsafe {
            let mut pointer = POINT::default();
            let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pointer);
            let mut preview = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut preview);
            if contains_screen_point(&self.anchor_screen, pointer)
                || contains_screen_point(&preview, pointer)
            {
                self.keep_visible();
                return;
            }
            if self.is_pointer_in_transition_region(pointer) {
                SetTimer(
                    Some(self.hwnd),
                    HIDE_TIMER_ID,
                    TRANSITION_HIDE_DELAY_MS,
                    None,
                );
                return;
            }
        }
        self.hide();
    }

    /// Cancels a pending hide and refreshes the transition apex.
    pub fn keep_visible(&mut self) {
        // SAFETY: plain timer and cursor calls.
        unsafe {
            if !self.hwnd.0.is_null() {
                let _ = KillTimer(Some(self.hwnd), HIDE_TIMER_ID);
            }
            let mut pointer = POINT::default();
            if windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pointer).is_ok()
                && contains_screen_point(&self.anchor_screen, pointer)
            {
                self.transition_origin_screen = pointer;
                self.has_transition_origin = true;
            }
        }
    }

    /// Whether the preview window is visible.
    #[must_use]
    pub fn is_visible(&self) -> bool {
        // SAFETY: plain window validity query.
        !self.hwnd.0.is_null() && unsafe { IsWindowVisible(self.hwnd).as_bool() }
    }

    /// Whether the preview shows the given window.
    #[must_use]
    pub fn is_showing_window(&self, window: HWND) -> bool {
        self.items.iter().any(|item| item.window == window)
    }

    /// Whether the point is on the anchor, the preview or the transition area.
    #[must_use]
    pub fn contains_interaction_point(&self, screen_point: POINT) -> bool {
        if !self.is_visible() {
            return false;
        }
        // SAFETY: plain window rectangle query.
        unsafe {
            let mut preview = RECT::default();
            if GetWindowRect(self.hwnd, &mut preview).is_err() {
                return false;
            }
            contains_screen_point(&self.anchor_screen, screen_point)
                || contains_screen_point(&preview, screen_point)
                || self.is_pointer_in_transition_region(screen_point)
        }
    }

    fn paint(&self) {
        // SAFETY: standard WM_PAINT begin/end pair.
        unsafe {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(self.hwnd, &mut paint);
            if dc.0.is_null() {
                return;
            }

            let mut client = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut client);
            let background = if self.light_theme {
                rgb(244, 246, 249)
            } else {
                rgb(30, 32, 37)
            };
            let card = if self.light_theme {
                rgb(255, 255, 255)
            } else {
                rgb(45, 48, 55)
            };
            let hovered = if self.light_theme {
                rgb(224, 235, 250)
            } else {
                rgb(58, 76, 99)
            };
            let border = if self.light_theme {
                rgb(190, 197, 208)
            } else {
                rgb(84, 89, 99)
            };
            let text = if self.light_theme {
                rgb(28, 31, 36)
            } else {
                rgb(246, 247, 249)
            };
            let close_idle = if self.light_theme {
                rgb(92, 98, 108)
            } else {
                rgb(202, 207, 216)
            };
            let close_hovered = rgb(221, 62, 72);

            let background_brush = CreateSolidBrush(background);
            if !background_brush.0.is_null() {
                FillRect(dc, &client, background_brush);
                let _ = DeleteObject(gdi(background_brush.0));
            }

            let corner = scale_for_dpi(8, self.dpi).max(4);
            let title_inset = scale_for_dpi(10, self.dpi);
            let title_height = scale_for_dpi(32, self.dpi);
            let font = CreateFontW(
                -scale_for_dpi(14, self.dpi),
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                DEFAULT_PITCH.0 as u32 | FF_DONTCARE.0 as u32,
                windows::core::w!("Segoe UI"),
            );
            let old_font = SelectObject(dc, gdi(font.0));
            let _ = SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, text);

            for (index, bounds) in self.card_rects.iter().enumerate() {
                let fill = CreateSolidBrush(if index as i32 == self.hovered_index {
                    hovered
                } else {
                    card
                });
                let outline = CreatePen(PS_SOLID, 1, border);
                let old_brush = SelectObject(dc, gdi(fill.0));
                let old_pen = SelectObject(dc, gdi(outline.0));
                let _ = RoundRect(
                    dc,
                    bounds.left,
                    bounds.top,
                    bounds.right,
                    bounds.bottom,
                    corner,
                    corner,
                );
                SelectObject(dc, old_pen);
                SelectObject(dc, old_brush);
                let _ = DeleteObject(gdi(outline.0));
                let _ = DeleteObject(gdi(fill.0));

                let mut title_rect = RECT {
                    left: bounds.left + title_inset,
                    top: bounds.top,
                    right: bounds.right - title_inset,
                    bottom: bounds.bottom.min(bounds.top + title_height),
                };
                let close_rect = calculate_dock_window_preview_close_button_rect(bounds, self.dpi);
                title_rect.right = title_rect
                    .left
                    .max(close_rect.left - scale_for_dpi(4, self.dpi).max(2));
                let Some(item) = self.items.get(index) else {
                    continue;
                };
                let mut title = item.title.encode_utf16().collect::<Vec<_>>();
                DrawTextW(
                    dc,
                    &mut title,
                    &mut title_rect,
                    DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                );

                let close_hovered_for_item = index as i32 == self.hovered_close_index;
                if close_hovered_for_item {
                    let close_fill = CreateSolidBrush(close_hovered);
                    let old_close_brush = SelectObject(dc, gdi(close_fill.0));
                    let old_close_pen = SelectObject(dc, GetStockObject(NULL_PEN));
                    let radius = scale_for_dpi(5, self.dpi).max(2);
                    let _ = RoundRect(
                        dc,
                        close_rect.left,
                        close_rect.top,
                        close_rect.right,
                        close_rect.bottom,
                        radius,
                        radius,
                    );
                    SelectObject(dc, old_close_pen);
                    SelectObject(dc, old_close_brush);
                    let _ = DeleteObject(gdi(close_fill.0));
                }

                let close_color = if close_hovered_for_item {
                    rgb(255, 255, 255)
                } else {
                    close_idle
                };
                let close_pen = CreatePen(PS_SOLID, scale_for_dpi(2, self.dpi).max(1), close_color);
                let old_close_pen = SelectObject(dc, gdi(close_pen.0));
                let cross_inset = ((close_rect.right - close_rect.left) / 3).max(2);
                let _ = MoveToEx(
                    dc,
                    close_rect.left + cross_inset,
                    close_rect.top + cross_inset,
                    None,
                );
                let _ = LineTo(
                    dc,
                    close_rect.right - cross_inset,
                    close_rect.bottom - cross_inset,
                );
                let _ = MoveToEx(
                    dc,
                    close_rect.right - cross_inset - 1,
                    close_rect.top + cross_inset,
                    None,
                );
                let _ = LineTo(
                    dc,
                    close_rect.left + cross_inset - 1,
                    close_rect.bottom - cross_inset,
                );
                SelectObject(dc, old_close_pen);
                let _ = DeleteObject(gdi(close_pen.0));
            }

            SelectObject(dc, old_font);
            let _ = DeleteObject(gdi(font.0));
            let _ = EndPaint(self.hwnd, &paint);
        }
    }

    fn card_index_at_point(&self, point: POINT) -> i32 {
        for (index, rect) in self.card_rects.iter().enumerate() {
            if pt_in_rect(rect, point) {
                return index as i32;
            }
        }
        -1
    }

    fn close_button_index_at_point(&self, point: POINT) -> i32 {
        for (index, rect) in self.card_rects.iter().enumerate() {
            if is_point_in_dock_window_preview_close_button(point, rect, self.dpi) {
                return index as i32;
            }
        }
        -1
    }

    fn on_mouse_move(&mut self, point: POINT) {
        self.keep_visible();
        // SAFETY: plain mouse tracking setup.
        unsafe {
            if !self.tracking_mouse {
                let mut tracking = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tracking);
                self.tracking_mouse = true;
            }
        }
        let hovered = self.card_index_at_point(point);
        let hovered_close = self.close_button_index_at_point(point);
        if hovered != self.hovered_index || hovered_close != self.hovered_close_index {
            self.hovered_index = hovered;
            self.hovered_close_index = hovered_close;
            // SAFETY: plain invalidation.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn on_mouse_leave(&mut self) {
        self.tracking_mouse = false;
        self.hovered_index = -1;
        self.hovered_close_index = -1;
        // SAFETY: plain invalidation.
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
        }
        self.schedule_hide();
    }

    fn on_left_button_up(&mut self, point: POINT) {
        let close_index = self.close_button_index_at_point(point);
        if close_index >= 0 && (close_index as usize) < self.items.len() {
            let target = self.items[close_index as usize].window;
            self.hide();
            // SAFETY: plain validity query before the callback.
            if target.0.is_null() || !unsafe { IsWindow(Some(target)).as_bool() } {
                return;
            }
            if let Some(callback) = self.close_callback.as_mut() {
                callback(target);
            }
            return;
        }

        let index = self.card_index_at_point(point);
        if index < 0 || (index as usize) >= self.items.len() {
            return;
        }
        let target = self.items[index as usize].window;
        self.hide();
        // SAFETY: plain validity query before the callback.
        if target.0.is_null() || !unsafe { IsWindow(Some(target)).as_bool() } {
            return;
        }
        if let Some(callback) = self.activate_callback.as_mut() {
            callback(target);
        }
    }

    fn hide_if_pointer_outside(&mut self) {
        // SAFETY: plain cursor and window rectangle queries.
        unsafe {
            let mut pointer = POINT::default();
            let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pointer);
            let mut preview = RECT::default();
            if !self.hwnd.0.is_null() {
                let _ = GetWindowRect(self.hwnd, &mut preview);
            }
            if contains_screen_point(&self.anchor_screen, pointer)
                || contains_screen_point(&preview, pointer)
            {
                self.keep_visible();
                return;
            }
            if self.is_pointer_in_transition_region(pointer) {
                SetTimer(
                    Some(self.hwnd),
                    HIDE_TIMER_ID,
                    TRANSITION_HIDE_DELAY_MS,
                    None,
                );
                return;
            }
        }
        self.hide();
    }

    fn is_pointer_in_transition_region(&self, screen_point: POINT) -> bool {
        if self.hwnd.0.is_null() || is_rect_empty(&self.anchor_screen) {
            return false;
        }
        // SAFETY: plain window rectangle query.
        unsafe {
            let mut preview = RECT::default();
            if GetWindowRect(self.hwnd, &mut preview).is_err() {
                return false;
            }
            let origin = if self.has_transition_origin {
                self.transition_origin_screen
            } else {
                POINT {
                    x: (self.anchor_screen.left + self.anchor_screen.right) / 2,
                    y: (self.anchor_screen.top + self.anchor_screen.bottom) / 2,
                }
            };
            let tolerance = scale_for_dpi(12, self.dpi).max(4);
            is_point_in_dock_preview_transition_region(
                screen_point,
                origin,
                &self.anchor_screen,
                &preview,
                self.dock_position,
                tolerance,
            )
        }
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: the caller guarantees a valid window message.
    unsafe {
        let preview_pointer = if message == WM_NCCREATE {
            let create = lparam.0 as *const CREATESTRUCTW;
            let preview = if create.is_null() {
                std::ptr::null_mut()
            } else {
                (*create).lpCreateParams as *mut DockWindowPreview
            };
            SetWindowLongPtrW(window, GWLP_USERDATA, preview as isize);
            preview
        } else {
            GetWindowLongPtrW(window, GWLP_USERDATA) as *mut DockWindowPreview
        };
        if preview_pointer.is_null() {
            return DefWindowProcW(window, message, wparam, lparam);
        }
        let preview = &mut *preview_pointer;

        match message {
            WM_PAINT => {
                preview.paint();
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_MOUSEACTIVATE => LRESULT(3),
            WM_MOUSEMOVE => {
                preview.on_mouse_move(POINT {
                    x: get_x_lparam(lparam),
                    y: get_y_lparam(lparam),
                });
                LRESULT(0)
            }
            WM_MOUSELEAVE_MSG => {
                preview.on_mouse_leave();
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                preview.on_left_button_up(POINT {
                    x: get_x_lparam(lparam),
                    y: get_y_lparam(lparam),
                });
                LRESULT(0)
            }
            WM_TIMER => {
                if wparam.0 == HIDE_TIMER_ID {
                    preview.hide_if_pointer_outside();
                }
                LRESULT(0)
            }
            WM_NCDESTROY => {
                SetWindowLongPtrW(window, GWLP_USERDATA, 0);
                if preview.hwnd == window {
                    preview.hwnd = HWND::default();
                }
                DefWindowProcW(window, message, wparam, lparam)
            }
            _ => DefWindowProcW(window, message, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_prefers_balanced_rows_at_equal_scale() {
        let grid = calculate_dock_window_preview_grid(4, 1000, 800, 96);
        assert_eq!(grid.columns, 4);
        assert_eq!(grid.rows, 1);
        assert_eq!(grid.card_width, 210);
        assert_eq!(grid.card_height, 156);
        assert_eq!(grid.panel_width, 884);
        assert_eq!(grid.panel_height, 176);
    }

    #[test]
    fn grid_is_empty_for_zero_items_or_no_space() {
        assert_eq!(
            calculate_dock_window_preview_grid(0, 1000, 800, 96),
            DockWindowPreviewGrid::default()
        );
        assert_eq!(
            calculate_dock_window_preview_grid(3, 0, 800, 96),
            DockWindowPreviewGrid::default()
        );
    }

    #[test]
    fn card_rects_center_each_row() {
        let grid = DockWindowPreviewGrid {
            columns: 2,
            rows: 2,
            card_width: 210,
            card_height: 156,
            panel_width: 448,
            panel_height: 340,
        };
        let rects = calculate_dock_window_preview_card_rects(3, &grid, 96);
        assert_eq!(rects.len(), 3);
        assert_eq!(
            rects[0],
            RECT {
                left: 10,
                top: 10,
                right: 220,
                bottom: 166
            }
        );
        assert_eq!(
            rects[1],
            RECT {
                left: 228,
                top: 10,
                right: 438,
                bottom: 166
            }
        );
        // Last row has one card and is centered.
        assert_eq!(
            rects[2],
            RECT {
                left: 119,
                top: 174,
                right: 329,
                bottom: 330
            }
        );
    }

    #[test]
    fn close_button_stays_inside_the_card() {
        let rect = calculate_dock_window_preview_close_button_rect(
            &RECT {
                left: 0,
                top: 0,
                right: 210,
                bottom: 156,
            },
            96,
        );
        assert_eq!(
            rect,
            RECT {
                left: 184,
                top: 7,
                right: 204,
                bottom: 27
            }
        );
        assert!(is_point_in_dock_window_preview_close_button(
            POINT { x: 190, y: 10 },
            &RECT {
                left: 0,
                top: 0,
                right: 210,
                bottom: 156
            },
            96
        ));
    }

    #[test]
    fn transition_region_covers_aim_and_anchor_edge() {
        let anchor = RECT {
            left: 0,
            top: 700,
            right: 100,
            bottom: 800,
        };
        let preview = RECT {
            left: 0,
            top: 500,
            right: 200,
            bottom: 600,
        };
        assert!(is_point_in_dock_preview_transition_region(
            POINT { x: 50, y: 650 },
            POINT { x: 50, y: 750 },
            &anchor,
            &preview,
            DockPosition::Bottom,
            12
        ));
        assert!(!is_point_in_dock_preview_transition_region(
            POINT { x: 500, y: 0 },
            POINT { x: 50, y: 750 },
            &anchor,
            &preview,
            DockPosition::Bottom,
            12
        ));
    }

    #[test]
    fn hover_controller_arms_once_and_suppresses_after_activation() {
        let mut controller = DockPreviewHoverController::default();
        let first = controller.update_target("a", false, false);
        assert!(first.arm_timer);
        assert!(controller.consume_timer("a"));
        let second = controller.update_target("a", false, false);
        assert!(second.arm_timer);
        assert!(controller.suppress_for_activation());
        assert!(!controller.timer_armed());
        let suppressed = controller.update_target("a", false, false);
        assert!(!suppressed.arm_timer);
        let switched = controller.update_target("b", false, false);
        assert!(switched.arm_timer);
        assert!(controller.suppressed_target().is_empty());
    }

    #[test]
    fn z_order_policy_uses_topmost_unless_dock_owned() {
        let floating = resolve_dock_window_preview_z_order_policy(false, false);
        assert_eq!(floating.insert_after, HWND_TOPMOST);
        assert_eq!(floating.flags.0 & SWP_NOREDRAW.0, SWP_NOREDRAW.0);
        let dock_owned = resolve_dock_window_preview_z_order_policy(true, true);
        assert!(dock_owned.insert_after.0.is_null());
        assert_eq!(dock_owned.flags.0 & SWP_NOZORDER.0, SWP_NOZORDER.0);
    }
}
