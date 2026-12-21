//! Port of the legacy `src/dock_magnification.h`.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{InflateRect, IsRectEmpty, OffsetRect};

use crate::dock_settings::DockPosition;

pub const FOCUS_SCALE: f32 = 1.28;
pub const FIRST_NEIGHBOR_SCALE: f32 = 1.14;
pub const SECOND_NEIGHBOR_SCALE: f32 = 1.05;
pub const INFLUENCE_RADIUS_IN_ITEMS: f32 = 3.0;
pub const MINIMUM_FOCUS_SWITCH_HYSTERESIS_PIXELS: i32 = 3;
pub const MAXIMUM_FOCUS_SWITCH_HYSTERESIS_PIXELS: i32 = 8;
pub const FOCUS_EXIT_HYSTERESIS_PIXELS: i32 = 5;

pub fn focus_switch_hysteresis_pixels(item_pitch: i32) -> i32 {
    (item_pitch.max(1) / 16).clamp(
        MINIMUM_FOCUS_SWITCH_HYSTERESIS_PIXELS,
        MAXIMUM_FOCUS_SWITCH_HYSTERESIS_PIXELS,
    )
}

pub fn has_crossed_focus_switch_boundary(
    previous_center: i32,
    next_center: i32,
    pointer_axis: i32,
    item_pitch: i32,
) -> bool {
    if previous_center == next_center {
        return true;
    }
    let midpoint = previous_center + (next_center - previous_center) / 2;
    let hysteresis = focus_switch_hysteresis_pixels(item_pitch);
    if next_center > previous_center {
        pointer_axis >= midpoint + hysteresis
    } else {
        pointer_axis <= midpoint - hysteresis
    }
}

pub fn expand_focus_retention_bounds(mut visual_bounds: RECT) -> RECT {
    // SAFETY: `visual_bounds` is a valid stack rect.
    let _ = unsafe {
        InflateRect(
            &mut visual_bounds,
            FOCUS_EXIT_HYSTERESIS_PIXELS,
            FOCUS_EXIT_HYSTERESIS_PIXELS,
        )
    };
    visual_bounds
}

pub fn smooth_step(mut progress: f32) -> f32 {
    progress = progress.clamp(0.0, 1.0);
    progress * progress * (3.0 - 2.0 * progress)
}

pub fn interpolate_scale(from: f32, to: f32, progress: f32) -> f32 {
    let eased = smooth_step(progress);
    from + (to - from) * eased
}

pub fn growth_for_scale(scale: f32, base_icon_size: i32) -> i32 {
    (base_icon_size.max(1) as f32 * (scale.max(1.0) - 1.0))
        .round()
        .max(0.0) as i32
}

pub fn scale_for_axis_distance(center_distance: f32, item_pitch: i32) -> f32 {
    let pitch = item_pitch.max(1);
    let distance_in_items = center_distance.abs() / pitch as f32;
    if distance_in_items < 1.0 {
        return interpolate_scale(FOCUS_SCALE, FIRST_NEIGHBOR_SCALE, distance_in_items);
    }
    if distance_in_items < 2.0 {
        return interpolate_scale(
            FIRST_NEIGHBOR_SCALE,
            SECOND_NEIGHBOR_SCALE,
            distance_in_items - 1.0,
        );
    }
    if distance_in_items < INFLUENCE_RADIUS_IN_ITEMS {
        return interpolate_scale(SECOND_NEIGHBOR_SCALE, 1.0, distance_in_items - 2.0);
    }
    1.0
}

pub fn integrated_growth_in_items(distance_in_items: f64) -> f64 {
    let distance = distance_in_items.clamp(0.0, f64::from(INFLUENCE_RADIUS_IN_ITEMS));
    let growth = [
        f64::from(FOCUS_SCALE - 1.0),
        f64::from(FIRST_NEIGHBOR_SCALE - 1.0),
        f64::from(SECOND_NEIGHBOR_SCALE - 1.0),
        0.0,
    ];

    let mut integral = 0.0;
    let whole_segments = 3.min(distance.floor() as i32);
    for segment in 0..whole_segments {
        integral += (growth[segment as usize] + growth[segment as usize + 1]) * 0.5;
    }

    if whole_segments < 3 && distance > f64::from(whole_segments) {
        let progress = distance - f64::from(whole_segments);
        let smooth_step_integral =
            progress * progress * progress - 0.5 * progress * progress * progress * progress;
        let index = whole_segments as usize;
        integral +=
            growth[index] * progress + (growth[index + 1] - growth[index]) * smooth_step_integral;
    }
    integral
}

pub fn axis_shift_for_distance(center_distance: i32, item_pitch: i32, base_icon_size: i32) -> i32 {
    if center_distance == 0 {
        return 0;
    }
    let distance_in_items = f64::from(center_distance.abs()) / f64::from(item_pitch.max(1));
    let magnitude = (base_icon_size.max(1) as f64 * integrated_growth_in_items(distance_in_items))
        .round() as i32;
    if center_distance < 0 {
        -magnitude
    } else {
        magnitude
    }
}

pub fn maximum_axis_shift(base_icon_size: i32) -> i32 {
    axis_shift_for_distance(3, 1, base_icon_size)
}

pub fn packed_axis_shift(
    scales: &[f32],
    index: usize,
    base_icon_size: i32,
    toward_positive_axis: bool,
) -> i32 {
    packed_axis_shift_with(
        scales.len(),
        index,
        base_icon_size,
        toward_positive_axis,
        |candidate| scales[candidate],
    )
}

/// Allocation-free [`packed_axis_shift`] over lazily evaluated scales.
pub fn packed_axis_shift_with(
    scale_count: usize,
    index: usize,
    base_icon_size: i32,
    toward_positive_axis: bool,
    mut scale_at: impl FnMut(usize) -> f32,
) -> i32 {
    if index >= scale_count {
        return 0;
    }
    let growth_at = |scale: f32| growth_for_scale(scale, base_icon_size);
    let current_growth = growth_at(scale_at(index));
    if toward_positive_axis {
        let mut previous_growth = 0;
        for candidate in 0..index {
            previous_growth += growth_at(scale_at(candidate));
        }
        return previous_growth + current_growth / 2;
    }
    let mut following_growth = 0;
    for candidate in index + 1..scale_count {
        following_growth += growth_at(scale_at(candidate));
    }
    -(following_growth + (current_growth - current_growth / 2))
}

pub fn magnify_rect(
    mut base: RECT,
    position: DockPosition,
    scale: f32,
    base_icon_size: i32,
    axis_shift: i32,
) -> RECT {
    let vertical = matches!(position, DockPosition::Left | DockPosition::Right);
    // SAFETY: `base` is a valid stack rect.
    let _ = unsafe {
        OffsetRect(
            &mut base,
            if vertical { 0 } else { axis_shift },
            if vertical { axis_shift } else { 0 },
        )
    };

    let growth = growth_for_scale(scale, base_icon_size);
    if growth == 0 {
        return base;
    }

    let leading_growth = growth / 2;
    let trailing_growth = growth - leading_growth;
    match position {
        DockPosition::Top => {
            base.left -= leading_growth;
            base.right += trailing_growth;
            base.bottom += growth;
        }
        DockPosition::Left => {
            base.top -= leading_growth;
            base.bottom += trailing_growth;
            base.right += growth;
        }
        DockPosition::Right => {
            base.top -= leading_growth;
            base.bottom += trailing_growth;
            base.left -= growth;
        }
        DockPosition::Bottom => {
            base.left -= leading_growth;
            base.right += trailing_growth;
            base.top -= growth;
        }
    }
    base
}

pub fn anchor_tooltip_bounds(
    visual_bounds: &RECT,
    position: DockPosition,
    tooltip_width: i32,
    tooltip_height: i32,
    gap: i32,
) -> RECT {
    let tooltip_width = tooltip_width.max(0);
    let tooltip_height = tooltip_height.max(0);
    let gap = gap.max(0);

    let mut tooltip = RECT::default();
    match position {
        DockPosition::Top => {
            tooltip.left = (visual_bounds.left + visual_bounds.right - tooltip_width) / 2;
            tooltip.top = visual_bounds.bottom + gap;
        }
        DockPosition::Left => {
            tooltip.left = visual_bounds.right + gap;
            tooltip.top = (visual_bounds.top + visual_bounds.bottom - tooltip_height) / 2;
        }
        DockPosition::Right => {
            tooltip.left = visual_bounds.left - gap - tooltip_width;
            tooltip.top = (visual_bounds.top + visual_bounds.bottom - tooltip_height) / 2;
        }
        DockPosition::Bottom => {
            tooltip.left = (visual_bounds.left + visual_bounds.right - tooltip_width) / 2;
            tooltip.top = visual_bounds.top - gap - tooltip_height;
        }
    }
    tooltip.right = tooltip.left + tooltip_width;
    tooltip.bottom = tooltip.top + tooltip_height;
    tooltip
}

pub fn expand_interaction_bounds(
    mut bounds: RECT,
    position: DockPosition,
    base_icon_size: i32,
) -> RECT {
    let growth = growth_for_scale(FOCUS_SCALE, base_icon_size).max(1);
    let axis_padding = (maximum_axis_shift(base_icon_size) + (growth + 1) / 2).max(1);
    match position {
        DockPosition::Top => {
            bounds.left -= axis_padding;
            bounds.right += axis_padding;
            bounds.bottom += growth;
        }
        DockPosition::Left => {
            bounds.top -= axis_padding;
            bounds.bottom += axis_padding;
            bounds.right += growth;
        }
        DockPosition::Right => {
            bounds.top -= axis_padding;
            bounds.bottom += axis_padding;
            bounds.left -= growth;
        }
        DockPosition::Bottom => {
            bounds.left -= axis_padding;
            bounds.right += axis_padding;
            bounds.top -= growth;
        }
    }
    bounds
}

pub fn expand_perpendicular_bounds(
    mut bounds: RECT,
    position: DockPosition,
    base_icon_size: i32,
) -> RECT {
    let growth = growth_for_scale(FOCUS_SCALE, base_icon_size).max(1);
    match position {
        DockPosition::Top => bounds.bottom += growth,
        DockPosition::Left => bounds.right += growth,
        DockPosition::Right => bounds.left -= growth,
        DockPosition::Bottom => bounds.top -= growth,
    }
    bounds
}

pub fn expand_separator_hover_bounds(
    bounds: RECT,
    position: DockPosition,
    base_icon_size: i32,
) -> RECT {
    expand_perpendicular_bounds(bounds, position, base_icon_size)
}

pub fn resolve_focus_interaction_bounds(
    bounds: RECT,
    position: DockPosition,
    base_icon_size: i32,
    magnification_active: bool,
) -> RECT {
    if magnification_active {
        expand_separator_hover_bounds(bounds, position, base_icon_size)
    } else {
        bounds
    }
}

pub fn fit_overflow_viewport_to_fixed_visuals(
    mut viewport: RECT,
    position: DockPosition,
    leading_visual: &RECT,
    trailing_visual: &RECT,
    separator_gap: i32,
) -> RECT {
    let gap = separator_gap.max(0);
    let vertical = matches!(position, DockPosition::Left | DockPosition::Right);
    // SAFETY: the rects are valid references.
    if vertical {
        if !unsafe { IsRectEmpty(leading_visual) }.as_bool() {
            viewport.top = viewport.top.max(leading_visual.bottom + gap);
        }
        if !unsafe { IsRectEmpty(trailing_visual) }.as_bool() {
            viewport.bottom = viewport.bottom.min(trailing_visual.top - gap);
        }
        viewport.bottom = viewport.top.max(viewport.bottom);
    } else {
        if !unsafe { IsRectEmpty(leading_visual) }.as_bool() {
            viewport.left = viewport.left.max(leading_visual.right + gap);
        }
        if !unsafe { IsRectEmpty(trailing_visual) }.as_bool() {
            viewport.right = viewport.right.min(trailing_visual.left - gap);
        }
        viewport.right = viewport.left.max(viewport.right);
    }
    viewport
}

pub fn move_overflow_viewport_with_scrollable_visuals(
    mut viewport: RECT,
    position: DockPosition,
    first_base: &RECT,
    first_visual: &RECT,
    last_base: &RECT,
    last_visual: &RECT,
) -> RECT {
    // SAFETY: the rects are valid references.
    let empty = |rect: &RECT| unsafe { IsRectEmpty(rect) }.as_bool();
    if empty(first_base) || empty(first_visual) || empty(last_base) || empty(last_visual) {
        return viewport;
    }

    let vertical = matches!(position, DockPosition::Left | DockPosition::Right);
    if vertical {
        viewport.top += first_visual.top - first_base.top;
        viewport.bottom += last_visual.bottom - last_base.bottom;
        viewport.bottom = viewport.top.max(viewport.bottom);
    } else {
        viewport.left += first_visual.left - first_base.left;
        viewport.right += last_visual.right - last_base.right;
        viewport.right = viewport.left.max(viewport.right);
    }
    viewport
}

pub fn extend_panel_along_dock_axis(
    mut panel: RECT,
    visual_element: &RECT,
    position: DockPosition,
    axis_margin: i32,
) -> RECT {
    let margin = axis_margin.max(0);
    let vertical = matches!(position, DockPosition::Left | DockPosition::Right);
    if vertical {
        panel.top = panel.top.min(visual_element.top - margin);
        panel.bottom = panel.bottom.max(visual_element.bottom + margin);
    } else {
        panel.left = panel.left.min(visual_element.left - margin);
        panel.right = panel.right.max(visual_element.right + margin);
    }
    panel
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn hysteresis_and_boundaries() {
        assert_eq!(focus_switch_hysteresis_pixels(1), 3);
        assert_eq!(focus_switch_hysteresis_pixels(160), 8);
        assert_eq!(focus_switch_hysteresis_pixels(80), 5);
        assert!(has_crossed_focus_switch_boundary(10, 10, 0, 64));
        // midpoint 50, hysteresis 4 for pitch 64
        assert!(!has_crossed_focus_switch_boundary(0, 100, 53, 64));
        assert!(has_crossed_focus_switch_boundary(0, 100, 54, 64));
        assert!(has_crossed_focus_switch_boundary(100, 0, 46, 64));
        assert!(!has_crossed_focus_switch_boundary(100, 0, 47, 64));
        assert_eq!(
            expand_focus_retention_bounds(rect(10, 10, 20, 20)),
            rect(5, 5, 25, 25)
        );
    }

    #[test]
    fn scale_curves_and_growth() {
        assert_eq!(smooth_step(0.5), 0.5);
        assert_eq!(interpolate_scale(1.0, 2.0, 0.5), 1.5);
        assert_eq!(growth_for_scale(1.28, 48), 13);
        assert_eq!(growth_for_scale(0.5, 48), 0);
        assert!((scale_for_axis_distance(0.0, 64) - FOCUS_SCALE).abs() < 1e-6);
        assert!((scale_for_axis_distance(64.0, 64) - FIRST_NEIGHBOR_SCALE).abs() < 1e-6);
        assert!((scale_for_axis_distance(128.0, 64) - SECOND_NEIGHBOR_SCALE).abs() < 1e-6);
        assert_eq!(scale_for_axis_distance(192.0, 64), 1.0);
        let full = integrated_growth_in_items(3.0);
        assert!((full - 0.33).abs() < 1e-6);
        assert_eq!(integrated_growth_in_items(0.0), 0.0);
        assert!(axis_shift_for_distance(0, 64, 48) == 0);
        assert_eq!(
            axis_shift_for_distance(-3, 1, 100),
            -(100.0 * full).round() as i32
        );
        assert_eq!(maximum_axis_shift(100), 33);
    }

    #[test]
    fn packed_axis_shift_positions() {
        let scales = [1.05, 1.14, 1.28];
        // growth for 48: 2, 7, 13
        assert_eq!(packed_axis_shift(&scales, 0, 48, true), 1);
        assert_eq!(packed_axis_shift(&scales, 2, 48, true), 2 + 7 + 6);
        assert_eq!(packed_axis_shift(&scales, 0, 48, false), -((7 + 13) + 1));
        assert_eq!(packed_axis_shift(&scales, 2, 48, false), -7);
        assert_eq!(packed_axis_shift(&scales, 3, 48, true), 0);
    }

    #[test]
    fn magnify_rect_expands_toward_dock_side() {
        let base = rect(100, 0, 148, 48);
        let magnified = magnify_rect(base, DockPosition::Bottom, 1.28, 48, 0);
        // growth 13: leading 6, trailing 7, top -= 13
        assert_eq!(magnified, rect(94, -13, 155, 48));
        let shifted = magnify_rect(base, DockPosition::Left, 1.28, 48, 4);
        assert_eq!(shifted, rect(100, -2, 161, 59));
        assert_eq!(magnify_rect(base, DockPosition::Top, 1.0, 48, 0), base);
    }

    #[test]
    fn tooltip_bounds_for_each_position() {
        let visual = rect(100, 100, 200, 150);
        assert_eq!(
            anchor_tooltip_bounds(&visual, DockPosition::Bottom, 80, 30, 8),
            rect(110, 62, 190, 92)
        );
        assert_eq!(
            anchor_tooltip_bounds(&visual, DockPosition::Top, 80, 30, 8),
            rect(110, 158, 190, 188)
        );
        assert_eq!(
            anchor_tooltip_bounds(&visual, DockPosition::Left, 80, 30, 8),
            rect(208, 110, 288, 140)
        );
        assert_eq!(
            anchor_tooltip_bounds(&visual, DockPosition::Right, 80, 30, 8),
            rect(12, 110, 92, 140)
        );
    }

    #[test]
    fn interaction_bounds_and_viewports() {
        let bounds = rect(0, 0, 10, 10);
        assert_eq!(
            expand_perpendicular_bounds(bounds, DockPosition::Bottom, 48),
            rect(0, -13, 10, 10)
        );
        assert_eq!(
            resolve_focus_interaction_bounds(bounds, DockPosition::Top, 48, true),
            rect(0, 0, 10, 23)
        );
        assert_eq!(
            resolve_focus_interaction_bounds(bounds, DockPosition::Top, 48, false),
            bounds
        );
        let viewport = rect(0, 0, 500, 100);
        assert_eq!(
            fit_overflow_viewport_to_fixed_visuals(
                viewport,
                DockPosition::Bottom,
                &rect(0, 0, 50, 100),
                &rect(450, 0, 500, 100),
                10
            ),
            rect(60, 0, 440, 100)
        );
        let moved = move_overflow_viewport_with_scrollable_visuals(
            viewport,
            DockPosition::Left,
            &rect(0, 10, 10, 20),
            &rect(0, 14, 10, 24),
            &rect(0, 50, 10, 60),
            &rect(0, 46, 10, 56),
        );
        assert_eq!(moved, rect(0, 4, 500, 96));
        assert_eq!(
            extend_panel_along_dock_axis(
                rect(0, 0, 100, 40),
                &rect(20, -10, 80, 50),
                DockPosition::Left,
                5
            ),
            rect(0, -15, 100, 55)
        );
    }
}
