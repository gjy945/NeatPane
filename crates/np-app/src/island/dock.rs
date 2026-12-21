//! Edge docking for the Dynamic Island: the capsule may only rest on one of
//! the four monitor edges and slides along it. Pure geometry so snapping,
//! normalized offsets and multi-monitor/DPI clamping stay unit-testable.
//!
//! The island host window is a fixed-size transparent box; it is moved so the
//! visible capsule lands on the requested edge. Inside the box the capsule is
//! placed flush to that edge (see `client_island_rects_docked` in
//! `app/app_island.rs`).

use windows::Win32::Foundation::{POINT, RECT};

use super::geometry::{rect_height, rect_width, MonitorRect};

/// The four allowed resting edges. The center of the screen is never valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DockEdge {
    Top,
    Bottom,
    Left,
    Right,
}

impl DockEdge {
    pub const ALL: [DockEdge; 4] = [
        DockEdge::Top,
        DockEdge::Bottom,
        DockEdge::Left,
        DockEdge::Right,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "top" => Some(Self::Top),
            "bottom" => Some(Self::Bottom),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            _ => None,
        }
    }

    pub const fn is_vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

/// Normalized offset along the edge: 0 = start (left/top), 1 = end
/// (right/bottom), 0.5 = centered.
pub fn clamp_offset(offset: f32) -> f32 {
    if offset.is_finite() {
        offset.clamp(0.0, 1.0)
    } else {
        0.5
    }
}

fn edge_distance(monitor: &MonitorRect, edge: DockEdge, point: POINT) -> i64 {
    let work = &monitor.work;
    match edge {
        DockEdge::Top => (point.y - work.top).abs() as i64,
        DockEdge::Bottom => (work.bottom - point.y).abs() as i64,
        DockEdge::Left => (point.x - work.left).abs() as i64,
        DockEdge::Right => (work.right - point.x).abs() as i64,
    }
}

/// Nearest monitor edge to `point`, measured to the work area. Used on drop:
/// the capsule always snaps to one edge, never stays free-floating.
pub fn snap_edge(monitor: &MonitorRect, point: POINT) -> DockEdge {
    DockEdge::ALL
        .into_iter()
        .min_by_key(|edge| edge_distance(monitor, *edge, point))
        .unwrap_or(DockEdge::Top)
}

/// Hysteretic edge pick used continuously while dragging. Near a monitor
/// corner the top and side edges are almost equidistant; without a margin
/// hand jitter flips the capsule orientation back and forth every frame.
/// Keep `current` until another edge is closer by more than
/// `hysteresis_px`, then switch to the nearest edge.
pub fn snap_edge_hysteretic(
    monitor: &MonitorRect,
    point: POINT,
    current: DockEdge,
    hysteresis_px: i32,
) -> DockEdge {
    let nearest = snap_edge(monitor, point);
    if nearest == current {
        return current;
    }
    let current_distance = edge_distance(monitor, current, point);
    let nearest_distance = edge_distance(monitor, nearest, point);
    if current_distance - nearest_distance <= hysteresis_px.max(0) as i64 {
        current
    } else {
        nearest
    }
}

/// Normalized offset of `point` along `edge`, clamped so the capsule body
/// (`half_span_px` from each side) always stays inside the work area.
pub fn edge_offset(monitor: &MonitorRect, edge: DockEdge, point: POINT, half_span_px: i32) -> f32 {
    let work = &monitor.work;
    let half = half_span_px.max(0);
    match edge {
        DockEdge::Top | DockEdge::Bottom => {
            let span = (rect_width(work) - half * 2).max(1) as f32;
            clamp_offset((point.x - work.left - half) as f32 / span)
        }
        DockEdge::Left | DockEdge::Right => {
            let span = (rect_height(work) - half * 2).max(1) as f32;
            clamp_offset((point.y - work.top - half) as f32 / span)
        }
    }
}

/// Perpendicular displacement pulled outward from the docked edge:
/// up for Top, down for Bottom, left for Left, right for Right.
pub fn drag_outward_px(drag_start: POINT, cursor: POINT, edge: DockEdge) -> i32 {
    match edge {
        DockEdge::Top => drag_start.y - cursor.y,
        DockEdge::Bottom => cursor.y - drag_start.y,
        DockEdge::Left => drag_start.x - cursor.x,
        DockEdge::Right => cursor.x - drag_start.x,
    }
}

/// True when a drag has been pulled outward past the docked edge far enough
/// to force the island into its hidden strip.
pub fn drag_outward_hidden(
    drag_start: POINT,
    cursor: POINT,
    edge: DockEdge,
    threshold_px: i32,
) -> bool {
    drag_outward_px(drag_start, cursor, edge) >= threshold_px.max(1)
}

/// Stateful fold decision for an in-flight edge drag. Outward-fold only
/// applies while the capsule still belongs to the edge where the drag began:
/// dragging from the top center to a side edge crosses a large distance, and
/// measuring that travel as "outward" relative to the newly snapped side edge
/// would fold the island accidentally mid-drag. Once the edge changes the
/// drag only repositions; a fresh drag from the new edge can still fold.
pub fn outward_drag_folds(
    start_edge: DockEdge,
    edge: DockEdge,
    drag_start: POINT,
    cursor: POINT,
    threshold_px: i32,
    already_folded: bool,
) -> bool {
    if start_edge != edge {
        return false;
    }
    let threshold = threshold_px.max(1);
    let outward_px = drag_outward_px(drag_start, cursor, edge);
    if already_folded {
        outward_px >= (threshold / 2).max(1)
    } else {
        outward_px >= threshold
    }
}

/// Host-window rect for an edge placement. `host_w`/`host_h` are physical
/// pixels; `offset` is normalized along the edge. The host is clamped inside
/// the monitor work area for every DPI and monitor layout.
pub fn docked_window_rect(
    monitor: &MonitorRect,
    host_w: i32,
    host_h: i32,
    edge: DockEdge,
    offset: f32,
    gap_px: i32,
) -> RECT {
    let work = &monitor.work;
    let host_w = host_w.max(1).min(rect_width(work).max(1));
    let host_h = host_h.max(1).min(rect_height(work).max(1));
    let offset = clamp_offset(offset);
    let gap = gap_px.max(0);
    let work_w = rect_width(work);
    let work_h = rect_height(work);
    match edge {
        DockEdge::Top | DockEdge::Bottom => {
            let span = (work_w - host_w).max(0) as f32;
            let left = work.left + (offset * span).round() as i32;
            let top = match edge {
                DockEdge::Top => work.top + gap,
                _ => work.bottom - gap - host_h,
            };
            RECT {
                left,
                top,
                right: left + host_w,
                bottom: top + host_h,
            }
        }
        DockEdge::Left | DockEdge::Right => {
            let span = (work_h - host_h).max(0) as f32;
            let top = work.top + (offset * span).round() as i32;
            let left = match edge {
                DockEdge::Left => work.left + gap,
                _ => work.right - gap - host_w,
            };
            RECT {
                left,
                top,
                right: left + host_w,
                bottom: top + host_h,
            }
        }
    }
}

/// Stable identity of the monitor work area for placement persistence.
pub fn monitor_key(monitor: &MonitorRect) -> String {
    format!(
        "{},{},{},{}",
        monitor.work.left, monitor.work.top, monitor.work.right, monitor.work.bottom
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(left: i32, top: i32, right: i32, bottom: i32, dpi: u32) -> MonitorRect {
        MonitorRect {
            monitor: RECT {
                left,
                top,
                right,
                bottom,
            },
            work: RECT {
                left,
                top,
                right,
                bottom,
            },
            dpi,
        }
    }

    #[test]
    fn edge_roundtrips_through_settings_strings() {
        for edge in DockEdge::ALL {
            assert_eq!(DockEdge::from_str(edge.as_str()), Some(edge));
        }
        assert_eq!(DockEdge::from_str(" LEFT "), Some(DockEdge::Left));
        assert_eq!(DockEdge::from_str("center"), None);
        assert!(DockEdge::Left.is_vertical());
        assert!(!DockEdge::Top.is_vertical());
    }

    #[test]
    fn drop_snaps_to_nearest_edge_only() {
        let mon = monitor(0, 0, 1920, 1080, 96);
        assert_eq!(snap_edge(&mon, POINT { x: 960, y: 12 }), DockEdge::Top);
        assert_eq!(snap_edge(&mon, POINT { x: 960, y: 1070 }), DockEdge::Bottom);
        assert_eq!(snap_edge(&mon, POINT { x: 8, y: 540 }), DockEdge::Left);
        assert_eq!(snap_edge(&mon, POINT { x: 1912, y: 540 }), DockEdge::Right);
        // Even a drop in the middle resolves to the nearest edge.
        assert_eq!(snap_edge(&mon, POINT { x: 960, y: 500 }), DockEdge::Top);
    }

    #[test]
    fn drag_hysteresis_keeps_current_edge_near_corners_until_clearly_closer() {
        let mon = monitor(0, 0, 1000, 800, 96);
        // Cursor moved from the top edge toward the top-right corner: the
        // right edge is closer (10 px vs 25 px) but within the 30 px margin,
        // so the top orientation is kept instead of flapping.
        let corner = POINT { x: 990, y: 25 };
        assert_eq!(snap_edge(&mon, corner), DockEdge::Right);
        assert_eq!(
            snap_edge_hysteretic(&mon, corner, DockEdge::Top, 30),
            DockEdge::Top
        );
        // Once the cursor is clearly down the side, the switch happens.
        let side = POINT { x: 990, y: 60 };
        assert_eq!(
            snap_edge_hysteretic(&mon, side, DockEdge::Top, 30),
            DockEdge::Right
        );
        // And symmetrically while pulling back toward the top.
        let near_top = POINT { x: 970, y: 8 };
        assert_eq!(snap_edge(&mon, near_top), DockEdge::Top);
        assert_eq!(
            snap_edge_hysteretic(&mon, near_top, DockEdge::Right, 30),
            DockEdge::Right
        );
        let back_top = POINT { x: 900, y: 10 };
        assert_eq!(
            snap_edge_hysteretic(&mon, back_top, DockEdge::Right, 30),
            DockEdge::Top
        );
        // With zero hysteresis it degrades to the plain nearest edge.
        assert_eq!(
            snap_edge_hysteretic(&mon, corner, DockEdge::Top, 0),
            DockEdge::Right
        );
    }

    #[test]
    fn hysteresis_works_on_bottom_left_corner_and_negative_margins() {
        let mon = monitor(-1920, 0, 0, 1080, 120);
        let corner = POINT { x: -1905, y: 1070 };
        assert_eq!(snap_edge(&mon, corner), DockEdge::Bottom);
        assert_eq!(
            snap_edge_hysteretic(&mon, corner, DockEdge::Left, 36),
            DockEdge::Left
        );
        let far_side = POINT { x: -1870, y: 1070 };
        assert_eq!(
            snap_edge_hysteretic(&mon, far_side, DockEdge::Left, 36),
            DockEdge::Bottom
        );
        // Clamp negative margin to zero so it still behaves like snap_edge.
        assert_eq!(
            snap_edge_hysteretic(&mon, corner, DockEdge::Left, -10),
            DockEdge::Bottom
        );
    }

    #[test]
    fn offset_is_normalized_and_clamped() {
        let mon = monitor(0, 0, 1000, 800, 96);
        assert!((edge_offset(&mon, DockEdge::Top, POINT { x: 0, y: 0 }, 100) - 0.0).abs() < 0.001);
        assert!(
            (edge_offset(&mon, DockEdge::Top, POINT { x: 1000, y: 0 }, 100) - 1.0).abs() < 0.001
        );
        assert!(
            (edge_offset(&mon, DockEdge::Top, POINT { x: 500, y: 0 }, 100) - 0.5).abs() < 0.001
        );
        assert!(
            (edge_offset(&mon, DockEdge::Left, POINT { x: 0, y: 400 }, 50) - 0.5).abs() < 0.001
        );
        assert_eq!(
            edge_offset(&mon, DockEdge::Right, POINT { x: 0, y: 0 }, 100),
            0.0
        );
    }

    #[test]
    fn docked_window_rect_stays_inside_work_area_for_every_edge_and_dpi() {
        let monitors = [
            monitor(0, 0, 1920, 1080, 96),
            monitor(-2560, -200, -640, 1240, 144),
            monitor(0, 0, 1280, 800, 120),
        ];
        for mon in monitors {
            for edge in DockEdge::ALL {
                for offset in [0.0, 0.37, 0.5, 1.0] {
                    let rect = docked_window_rect(&mon, 600, 200, edge, offset, 3);
                    assert!(rect.left >= mon.work.left);
                    assert!(rect.top >= mon.work.top);
                    assert!(rect.right <= mon.work.right);
                    assert!(rect.bottom <= mon.work.bottom);
                }
            }
        }
    }

    #[test]
    fn bottom_and_right_edges_flush_against_work_area() {
        let mon = monitor(0, 0, 1000, 800, 96);
        let bottom = docked_window_rect(&mon, 400, 160, DockEdge::Bottom, 0.5, 3);
        assert_eq!(bottom.bottom, 797);
        assert_eq!(bottom.left + bottom.right, 1000);
        let right = docked_window_rect(&mon, 400, 160, DockEdge::Right, 0.5, 3);
        assert_eq!(right.right, 997);
        assert_eq!(right.top + right.bottom, 800);
    }

    #[test]
    fn drag_outward_past_each_edge_forces_hidden() {
        let start = POINT { x: 500, y: 300 };
        // Top: up. Bottom: down. Left: left. Right: right.
        assert!(drag_outward_hidden(
            start,
            POINT { x: 500, y: 280 },
            DockEdge::Top,
            16
        ));
        assert!(!drag_outward_hidden(
            start,
            POINT { x: 500, y: 290 },
            DockEdge::Top,
            16
        ));
        assert!(drag_outward_hidden(
            start,
            POINT { x: 500, y: 320 },
            DockEdge::Bottom,
            16
        ));
        assert!(!drag_outward_hidden(
            start,
            POINT { x: 500, y: 290 },
            DockEdge::Bottom,
            16
        ));
        assert!(drag_outward_hidden(
            start,
            POINT { x: 480, y: 300 },
            DockEdge::Left,
            16
        ));
        assert!(!drag_outward_hidden(
            start,
            POINT { x: 490, y: 300 },
            DockEdge::Left,
            16
        ));
        assert!(drag_outward_hidden(
            start,
            POINT { x: 520, y: 300 },
            DockEdge::Right,
            16
        ));
        // Movement along the edge never triggers hide.
        assert!(!drag_outward_hidden(
            start,
            POINT { x: 800, y: 300 },
            DockEdge::Top,
            16
        ));
        assert!(!drag_outward_hidden(
            start,
            POINT { x: 500, y: 900 },
            DockEdge::Left,
            16
        ));
    }

    #[test]
    fn outward_drag_folds_only_on_the_edge_where_the_drag_started() {
        let start = POINT { x: 500, y: 300 };
        // Same edge: normal outward fold with hysteresis.
        assert!(outward_drag_folds(
            DockEdge::Top,
            DockEdge::Top,
            start,
            POINT { x: 500, y: 280 },
            16,
            false
        ));
        assert!(outward_drag_folds(
            DockEdge::Top,
            DockEdge::Top,
            start,
            POINT { x: 500, y: 288 },
            16,
            true
        ));
        assert!(!outward_drag_folds(
            DockEdge::Top,
            DockEdge::Top,
            start,
            POINT { x: 500, y: 288 },
            16,
            false
        ));
        // Crossing from top to right must never count the horizontal travel
        // from the top-center as outward relative to the right edge.
        let side_cursor = POINT { x: 900, y: 400 };
        assert!(drag_outward_px(start, side_cursor, DockEdge::Right) >= 16);
        assert!(!outward_drag_folds(
            DockEdge::Top,
            DockEdge::Right,
            start,
            side_cursor,
            16,
            false
        ));
        assert!(!outward_drag_folds(
            DockEdge::Top,
            DockEdge::Right,
            start,
            side_cursor,
            16,
            true
        ));
        // Bottom/left symmetric.
        assert!(!outward_drag_folds(
            DockEdge::Top,
            DockEdge::Bottom,
            start,
            POINT { x: 500, y: 900 },
            16,
            false
        ));
        assert!(!outward_drag_folds(
            DockEdge::Top,
            DockEdge::Left,
            start,
            POINT { x: 20, y: 300 },
            16,
            false
        ));
    }

    #[test]
    fn monitor_key_distinguishes_work_areas() {
        let a = monitor(0, 0, 1920, 1080, 96);
        let b = monitor(-1920, 0, 0, 1080, 96);
        assert_ne!(monitor_key(&a), monitor_key(&b));
        assert_eq!(monitor_key(&a), "0,0,1920,1080");
    }
}
