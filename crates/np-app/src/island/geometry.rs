//! Multi-monitor geometry and DPI helpers for the floating capsule bar.

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::WindowsProgramming::MulDiv;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow};

use crate::island::settings::{MONITOR_ACTIVE_WINDOW, MONITOR_CURSOR};

/// Physical-pixel monitor bounds plus effective DPI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonitorRect {
    pub monitor: RECT,
    pub work: RECT,
    pub dpi: u32,
}

/// Scales a DIP value into physical pixels for the given DPI.
pub fn dip_to_px(value: i32, dpi: u32) -> i32 {
    // SAFETY: `MulDiv` has no pointer arguments.
    let scaled = unsafe { MulDiv(value, dpi.max(96) as i32, 96) };
    scaled.max(1)
}

/// Continuous DIP -> physical pixels at the floored 96 DPI baseline. Used
/// for sub-pixel-anchored eye/gaze coordinates so small spring motion does
/// not snap between integer pixels; integer rectangles still go through
/// `dip_to_px` (MulDiv round) or `.round()` exactly once at their edges.
pub fn dip_to_px_f32(value: f32, dpi: u32) -> f32 {
    value * (dpi.max(96) as f32) / 96.0
}

/// Rounded corner radius in physical pixels shared by the D2D shell stroke
/// and the backdrop helper panel (rounded to whole pixels so D2D, GDI
/// `CreateRoundRectRgn` and the backdrop corner key land on the same curve).
pub fn island_visual_radius_px(radius_dip: f32, dpi: u32) -> f32 {
    let scale = dpi.max(96) as f32 / 96.0;
    (radius_dip.max(0.0) * scale).round().max(1.0)
}

/// Extra inward inset (DIP) applied to horizontally expanded cards docked on
/// the Left/Right edge, so an expansion near a side edge stays clear of the
/// rounded screen corner instead of crowding its right end against the edge.
pub const ISLAND_SIDE_DOCK_EXPAND_INSET_DIP: f32 = 18.0;

/// Expanded-Dual header/footer slot tokens (DIP), shared by the renderer and
/// geometry tests so eye slot / title gap / right spectrum inset stay in sync.
/// The eye slot is 24 DIP with a 6 DIP title gap (sum stays 30 DIP) so the
/// eye pair keeps a generous corner clearance on every dock edge.
pub const EXPANDED_EYE_SLOT_DIP: f32 = 24.0;
pub const EXPANDED_EYE_TITLE_GAP_DIP: f32 = 6.0;
pub const EXPANDED_DUAL_HEADER_DIP: f32 = 24.0;
pub const EXPANDED_DUAL_SIDE_PAD_DIP: i32 = 10;
pub const EXPANDED_DUAL_VERT_PAD_DIP: i32 = 8;

/// Slots inside an Expanded-Dual card (main + right spectrum column).
/// All values are physical pixels at `dpi` (floored at 96).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExpandedDualSlots {
    pub inner: RECT,
    /// Eye-pair center X (shared by the outer eye renderer).
    pub eye_center_x: f32,
    /// 20 DIP eye slot after the left padding.
    pub eye_slot: RECT,
    /// Title starts after the eye slot + 8 DIP gap.
    pub title_left: i32,
    pub title_right: i32,
    pub row1_bottom: i32,
    /// Right spectrum column inner rect (10/8 DIP padding).
    pub second_inner: RECT,
}

/// Computes the expanded dual content columns from the main/second cabins and
/// already-scaled physical padding. Keeps eye/title/spectrum spacing on one
/// formula for every dock edge and DPI.
pub fn expanded_dual_slots(
    main: RECT,
    second: RECT,
    dpi: u32,
    pad_x_px: i32,
    pad_y_px: i32,
) -> ExpandedDualSlots {
    let dpi = dpi.max(96);
    let inner = RECT {
        left: main.left + pad_x_px,
        top: main.top + pad_y_px,
        right: main.right - pad_x_px,
        bottom: main.bottom - pad_y_px,
    };
    let eye_slot_w = dip_to_px(EXPANDED_EYE_SLOT_DIP.round() as i32, dpi);
    let eye_slot = RECT {
        left: inner.left,
        top: inner.top,
        right: inner.left + eye_slot_w,
        bottom: inner.bottom,
    };
    let title_left =
        inner.left + eye_slot_w + dip_to_px(EXPANDED_EYE_TITLE_GAP_DIP.round() as i32, dpi);
    let row1_bottom =
        (inner.top + dip_to_px(EXPANDED_DUAL_HEADER_DIP.round() as i32, dpi)).min(inner.bottom);
    let s_pad_x = dip_to_px(EXPANDED_DUAL_SIDE_PAD_DIP, dpi);
    let s_pad_y = dip_to_px(EXPANDED_DUAL_VERT_PAD_DIP, dpi);
    let second_inner = RECT {
        left: second.left + s_pad_x,
        top: second.top + s_pad_y,
        right: second.right - s_pad_x,
        bottom: second.bottom - s_pad_y,
    };
    ExpandedDualSlots {
        inner,
        eye_center_x: inner.left as f32 + dip_to_px_f32(EXPANDED_EYE_SLOT_DIP * 0.5, dpi),
        eye_slot,
        title_left,
        title_right: inner.right.max(title_left + 1),
        row1_bottom,
        second_inner,
    }
}

pub fn rect_width(rect: &RECT) -> i32 {
    (rect.right - rect.left).max(0)
}

pub fn rect_height(rect: &RECT) -> i32 {
    (rect.bottom - rect.top).max(0)
}

pub fn point_in_rect(rect: &RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

pub fn inflate_rect(rect: RECT, dx: i32, dy: i32) -> RECT {
    RECT {
        left: rect.left - dx,
        top: rect.top - dy,
        right: rect.right + dx,
        bottom: rect.bottom + dy,
    }
}

pub fn offset_rect(rect: RECT, dx: i32, dy: i32) -> RECT {
    RECT {
        left: rect.left + dx,
        top: rect.top + dy,
        right: rect.right + dx,
        bottom: rect.bottom + dy,
    }
}

/// DIP padding added around the visible capsule for the native window region
/// (keeps the 1px echo/shadow visible without a drag dead zone).
pub const ISLAND_REGION_PAD_DIP: i32 = 3;

/// Which shell edges are flush against the monitor work-area boundary.
/// A flush edge drops the corner radius on its two corners so the capsule
/// reads as growing out of the screen edge instead of floating beside it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IslandFlushEdges {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
}

impl IslandFlushEdges {
    #[must_use]
    pub fn any(&self) -> bool {
        self.top || self.bottom || self.left || self.right
    }
}

/// Resolves flush edges from the shell rect and monitor work area in the same
/// coordinate space. `tolerance_px` absorbs DPI rounding at the boundary.
#[must_use]
pub fn island_flush_edges(shell: RECT, work_area: RECT, tolerance_px: i32) -> IslandFlushEdges {
    let tolerance = tolerance_px.max(0);
    IslandFlushEdges {
        top: (shell.top - work_area.top).abs() <= tolerance,
        bottom: (shell.bottom - work_area.bottom).abs() <= tolerance,
        left: (shell.left - work_area.left).abs() <= tolerance,
        right: (shell.right - work_area.right).abs() <= tolerance,
    }
}

/// Shared shell geometry (client physical px) consumed by every silhouette
/// producer: DComp/D2D shell, native backdrop panel, GDI `SetWindowRgn` and
/// `WM_NCHITTEST`/hit-testing. One function, one silhouette.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IslandShellGeometry {
    /// Exact visible capsule silhouette (main + second union, no region pad).
    pub visual_body: RECT,
    /// Window-region / interaction rect (visual body inflated by
    /// `ISLAND_REGION_PAD_DIP` scaled to physical px).
    pub region_rect: RECT,
    /// Corner radius in physical px for `region_rect` (shell radius + pad).
    pub corner_radius_px: f32,
}

/// Union of the main and (optional) second capsule into one continuous body.
pub fn unified_island_body(main: RECT, second: RECT) -> RECT {
    if rect_width(&second) > 1 || rect_height(&second) > 1 {
        RECT {
            left: main.left.min(second.left),
            top: main.top.min(second.top),
            right: main.right.max(second.right),
            bottom: main.bottom.max(second.bottom),
        }
    } else {
        main
    }
}

/// Union of two rectangles (used by the transition region envelope).
pub fn union_rect(a: RECT, b: RECT) -> RECT {
    RECT {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

/// Decides whether the GDI window region should be rebuilt this frame.
/// - While springs animate (`settled == false`): grow immediately to an
///   outward, quantized envelope (`quantum_px` grid) and never shrink, so the
///   region always covers the visible body without calling `SetWindowRgn`
///   on every animation frame.
/// - Once settled: snap to the exact shared shell geometry (or return None
///   when unchanged).
pub fn next_applied_region(
    desired: RECT,
    applied: RECT,
    settled: bool,
    quantum_px: i32,
) -> Option<RECT> {
    let applied_valid = rect_width(&applied) > 0 && rect_height(&applied) > 0;
    if settled {
        if applied_valid && applied == desired {
            None
        } else {
            Some(desired)
        }
    } else {
        let q = quantum_px.max(1);
        let envelope = RECT {
            left: desired.left.div_euclid(q) * q,
            top: desired.top.div_euclid(q) * q,
            right: (desired.right + q - 1).div_euclid(q) * q,
            bottom: (desired.bottom + q - 1).div_euclid(q) * q,
        };
        if applied_valid
            && applied.left <= envelope.left
            && applied.top <= envelope.top
            && applied.right >= envelope.right
            && applied.bottom >= envelope.bottom
        {
            None
        } else if applied_valid {
            Some(union_rect(applied, envelope))
        } else {
            Some(envelope)
        }
    }
}

/// Computes the single shell geometry used by region, backdrop, shell and
/// hit-testing. DPI is floored at 96 everywhere.
pub fn island_shell_geometry(
    main: RECT,
    second: RECT,
    radius_dip: f32,
    dpi: u32,
) -> IslandShellGeometry {
    let dpi = dpi.max(96);
    let scale = dpi as f32 / 96.0;
    let visual_body = unified_island_body(main, second);
    let pad = dip_to_px(ISLAND_REGION_PAD_DIP, dpi);
    let region_rect = RECT {
        left: visual_body.left - pad,
        top: visual_body.top - pad,
        right: visual_body.right + pad,
        bottom: visual_body.bottom + pad,
    };
    let corner_radius_px = ((radius_dip.max(0.0) * scale) + pad as f32).max(1.0);
    IslandShellGeometry {
        visual_body,
        region_rect,
        corner_radius_px,
    }
}

/// Corner diameter (physical px) for `CreateRoundRectRgn` of a shell geometry.
/// Must stay tied to the geometry's own radius even while the transition
/// envelope spans old + new anchors: inflating the corner by the envelope's
/// growth turns the region into an oval and clips the moving capsule into a
/// wedge.
pub fn region_corner_diameter_px(geometry: &IslandShellGeometry) -> i32 {
    (geometry.corner_radius_px * 2.0).round().max(2.0) as i32
}

/// Floating capsule centered horizontally at the top of the monitor's work
/// area (so a top-docked taskbar is automatically respected).
pub fn floating_capsule_rect(
    monitor: &MonitorRect,
    height_dip: i32,
    width_dip: i32,
    top_gap_dip: i32,
) -> RECT {
    let height = dip_to_px(height_dip, monitor.dpi);
    let work_width = rect_width(&monitor.work).max(1);
    let width = dip_to_px(width_dip, monitor.dpi).min(work_width);
    let gap = dip_to_px(top_gap_dip, monitor.dpi).max(0);
    let left = monitor.work.left + (work_width - width) / 2;
    RECT {
        left,
        top: monitor.work.top + gap,
        right: left + width,
        bottom: monitor.work.top + gap + height,
    }
}

fn monitor_rect_from_handle(monitor: HMONITOR) -> Option<MonitorRect> {
    if monitor.0.is_null() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..MONITORINFO::default()
    };
    // SAFETY: `info` is a properly sized writable buffer.
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    // SAFETY: outputs are writable; failure keeps the 96 DPI fallback.
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    let dpi = if dpi_x == 0 { 96 } else { dpi_x };
    Some(MonitorRect {
        monitor: info.rcMonitor,
        work: info.rcWork,
        dpi,
    })
}

/// Monitor under a screen point (used while dragging the island between
/// monitors). Falls back to the nearest monitor.
pub fn query_monitor_at_point(point: POINT) -> Option<MonitorRect> {
    // SAFETY: nearest-monitor lookup for a plain screen point.
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    monitor_rect_from_handle(monitor)
}

/// Finds a monitor whose work-area key matches `key` (see
/// `island::dock::monitor_key`). Used to keep the persisted edge placement
/// when the monitor policy changes the active monitor.
pub fn query_monitor_by_key(key: &str) -> Option<MonitorRect> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
    struct Search<'a> {
        key: &'a str,
        found: Option<MonitorRect>,
    }
    unsafe extern "system" fn callback(
        monitor: HMONITOR,
        _hdc: HDC,
        _clip: *mut RECT,
        lparam: LPARAM,
    ) -> windows::core::BOOL {
        // SAFETY: lparam carries the live Search pointer for this call.
        let search = unsafe { &mut *(lparam.0 as *mut Search<'_>) };
        if let Some(rect) = monitor_rect_from_handle(monitor) {
            if crate::island::dock::monitor_key(&rect) == search.key {
                search.found = Some(rect);
            }
        }
        windows::core::BOOL(1)
    }
    let mut search = Search { key, found: None };
    // SAFETY: callback and lparam live for the duration of the enumeration.
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(callback),
            LPARAM(&mut search as *mut _ as isize),
        )
    };
    search.found
}

/// Resolves the target monitor for the configured policy. Falls back to the
/// primary monitor when the active window / cursor cannot be resolved.
pub fn query_target_monitor(policy: &str, owner_window: HWND) -> Option<MonitorRect> {
    let monitor = match policy {
        MONITOR_ACTIVE_WINDOW => {
            // SAFETY: plain foreground query.
            let foreground = unsafe { GetForegroundWindow() };
            let foreground = if !foreground.0.is_null() && foreground != owner_window {
                foreground
            } else {
                HWND::default()
            };
            if !foreground.0.is_null() {
                // SAFETY: nearest-monitor lookup for a live window.
                unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST) }
            } else {
                // SAFETY: primary monitor lookup.
                unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
            }
        }
        MONITOR_CURSOR => {
            let mut point = POINT::default();
            // SAFETY: plain cursor query.
            if unsafe { GetCursorPos(&mut point) }.is_ok() {
                // SAFETY: nearest-monitor lookup for the cursor point.
                unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) }
            } else {
                // SAFETY: primary monitor lookup.
                unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
            }
        }
        _ => {
            // SAFETY: primary monitor lookup.
            unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
        }
    };
    monitor_rect_from_handle(monitor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        work_top: i32,
        dpi: u32,
    ) -> MonitorRect {
        MonitorRect {
            monitor: RECT {
                left,
                top,
                right,
                bottom,
            },
            work: RECT {
                left,
                top: work_top,
                right,
                bottom,
            },
            dpi,
        }
    }

    #[test]
    fn dip_scaling_respects_monitor_dpi() {
        assert_eq!(dip_to_px(34, 96), 34);
        assert_eq!(dip_to_px(34, 144), 51);
        assert_eq!(dip_to_px(34, 120), 43);
    }

    #[test]
    fn capsule_centers_on_primary_work_area() {
        let mon = monitor(0, 0, 1920, 1080, 0, 96);
        let rect = floating_capsule_rect(&mon, 34, 400, 8);
        assert_eq!(rect.left, (1920 - 400) / 2);
        assert_eq!(rect.right - rect.left, 400);
        assert_eq!(rect.top, 8);
        assert_eq!(rect.bottom - rect.top, 34);
    }

    #[test]
    fn capsule_handles_negative_secondary_and_high_dpi() {
        let mon = monitor(-2560, -200, -640, 1240, -200, 144);
        let rect = floating_capsule_rect(&mon, 34, 400, 8);
        let expected_width = dip_to_px(400, 144);
        assert_eq!(rect.right - rect.left, expected_width);
        assert_eq!(rect.left, -2560 + (1920 - expected_width) / 2);
        assert_eq!(rect.top, -200 + dip_to_px(8, 144));
        assert_eq!(rect.bottom - rect.top, dip_to_px(34, 144));
    }

    #[test]
    fn capsule_avoids_top_docked_taskbar_and_clamps_width() {
        let mon = monitor(0, 0, 1280, 800, 40, 96);
        let rect = floating_capsule_rect(&mon, 34, 400, 8);
        assert_eq!(rect.top, 48);
        let narrow = monitor(0, 0, 300, 800, 0, 96);
        let rect = floating_capsule_rect(&narrow, 34, 400, 8);
        assert_eq!(rect.right - rect.left, 300);
        assert_eq!(rect.left, 0);
    }
    #[test]
    fn flush_edges_follow_only_touched_work_area_boundaries() {
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let top = RECT {
            left: 860,
            top: 0,
            right: 1060,
            bottom: 76,
        };
        assert_eq!(
            island_flush_edges(top, work, 1),
            IslandFlushEdges {
                top: true,
                ..IslandFlushEdges::default()
            }
        );
        let corner = RECT {
            left: 1820,
            top: 0,
            right: 1920,
            bottom: 76,
        };
        assert_eq!(
            island_flush_edges(corner, work, 1),
            IslandFlushEdges {
                top: true,
                right: true,
                ..IslandFlushEdges::default()
            }
        );
        let floating = RECT {
            left: 860,
            top: 6,
            right: 1060,
            bottom: 82,
        };
        assert!(!island_flush_edges(floating, work, 1).any());
    }
}
