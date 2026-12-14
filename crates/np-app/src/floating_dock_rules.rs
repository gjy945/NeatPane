//! Port of the legacy `src/floating_dock_rules.h`.

use windows::Win32::Foundation::{POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    EqualRect, InflateRect, IntersectRect, IsRectEmpty, OffsetRect, PtInRect, UnionRect,
};
use windows::Win32::System::WindowsProgramming::MulDiv;
use windows::Win32::UI::WindowsAndMessaging::{
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
};

use crate::dock_settings::DockPosition;

pub const WINDOW_EX_STYLE: u32 =
    WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_NOREDIRECTIONBITMAP.0;
pub const EDGE_SWIPE_BAND_DIP: i32 = 4;
pub const EDGE_SWIPE_TRAVEL_DIP: i32 = 72;
pub const EDGE_SWIPE_MAXIMUM_DURATION_MS: u32 = 480;
pub const POINTER_FRAME_INTERVAL_MS: u64 = 8;

pub fn has_any_summon_trigger(hotkey_enabled: bool, edge_swipe_enabled: bool) -> bool {
    hotkey_enabled || edge_swipe_enabled
}

pub fn should_use_floating_dock_logical_foreground(
    keyboard_session_active: bool,
    actual_window_owned_by_current_process: bool,
    shell_file_operation_in_flight: bool,
    actual_window_is_task_window: bool,
) -> bool {
    let shell_transient_window = shell_file_operation_in_flight && !actual_window_is_task_window;
    keyboard_session_active
        && (actual_window_owned_by_current_process
            || shell_transient_window
            || !actual_window_is_task_window)
}

pub fn should_refocus_floating_dock_keyboard_session(
    floating_dock_visible: bool,
    keyboard_session_active: bool,
    shell_file_operation_in_flight: i32,
    shell_popup_menu_layer_depth: i32,
) -> bool {
    floating_dock_visible
        && keyboard_session_active
        && shell_file_operation_in_flight == 0
        && shell_popup_menu_layer_depth == 0
}

pub fn should_floating_dock_be_topmost(floating_dock_visible: bool, shell_popup_menu_layer_depth: i32) -> bool {
    floating_dock_visible && shell_popup_menu_layer_depth == 0
}

pub fn should_change_floating_dock_topmost(currently_topmost: bool, should_be_topmost: bool) -> bool {
    currently_topmost != should_be_topmost
}

pub fn scale_edge_swipe_dip(value: i32, dpi: u32) -> i32 {
    // SAFETY: `MulDiv` has no pointer arguments.
    unsafe { MulDiv(value, dpi.max(96) as i32, 96) }.max(1)
}

pub fn is_point_on_dock_screen_edge(
    point: POINT,
    monitor_rect: &RECT,
    position: DockPosition,
    edge_band: i32,
) -> bool {
    let empty = unsafe { IsRectEmpty(monitor_rect) }.as_bool();
    if empty
        || point.x < monitor_rect.left
        || point.x >= monitor_rect.right
        || point.y < monitor_rect.top
        || point.y >= monitor_rect.bottom
    {
        return false;
    }

    let edge_band = edge_band.max(0);
    match position {
        DockPosition::Top => point.y - monitor_rect.top <= edge_band,
        DockPosition::Left => point.x - monitor_rect.left <= edge_band,
        DockPosition::Right => monitor_rect.right - 1 - point.x <= edge_band,
        DockPosition::Bottom => monitor_rect.bottom - 1 - point.y <= edge_band,
    }
}

pub fn has_new_pointer_button_press(
    buttons_down: u32,
    previous_buttons_down: u32,
    pressed_since_last_sample: u32,
) -> bool {
    pressed_since_last_sample != 0 || (buttons_down & !previous_buttons_down) != 0
}

/// Detects a quick pointer stroke that stays on the Dock-facing screen edge.
#[derive(Debug, Clone, Copy, Default)]
pub struct EdgeSwipeDetector {
    tracking: bool,
    awaiting_edge_leave: bool,
    monitor_rect: RECT,
    start_point: POINT,
    position: DockPosition,
    start_tick: u32,
}

impl EdgeSwipeDetector {
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        point: POINT,
        monitor_rect: &RECT,
        position: DockPosition,
        tick: u32,
        edge_band: i32,
        required_travel: i32,
        maximum_duration_ms: u32,
    ) -> bool {
        if !is_point_on_dock_screen_edge(point, monitor_rect, position, edge_band) {
            self.reset();
            return false;
        }
        if self.awaiting_edge_leave {
            return false;
        }

        // SAFETY: both rects are valid references.
        let context_changed = !self.tracking
            || position != self.position
            || !unsafe { EqualRect(&self.monitor_rect, monitor_rect) }.as_bool();
        let elapsed = tick.wrapping_sub(self.start_tick);
        if context_changed || (self.tracking && elapsed > maximum_duration_ms) {
            self.tracking = true;
            self.monitor_rect = *monitor_rect;
            self.position = position;
            self.start_point = point;
            self.start_tick = tick;
            return false;
        }

        let required_travel = required_travel.max(1);
        let along_edge = if matches!(position, DockPosition::Top | DockPosition::Bottom) {
            point.x - self.start_point.x
        } else {
            point.y - self.start_point.y
        };
        if along_edge.abs() < required_travel {
            return false;
        }

        self.tracking = false;
        self.awaiting_edge_leave = true;
        true
    }

    pub fn reset(&mut self) {
        self.tracking = false;
        self.awaiting_edge_leave = false;
        self.monitor_rect = RECT::default();
        self.start_point = POINT::default();
        self.start_tick = 0;
    }

    #[must_use]
    pub fn is_tracking(&self) -> bool {
        self.tracking
    }

    #[must_use]
    pub fn is_awaiting_edge_leave(&self) -> bool {
        self.awaiting_edge_leave
    }
}

pub fn union_non_empty_rects(first: &RECT, second: &RECT) -> RECT {
    // SAFETY: the rects are valid references.
    if unsafe { IsRectEmpty(first) }.as_bool() {
        return *second;
    }
    if unsafe { IsRectEmpty(second) }.as_bool() {
        return *first;
    }
    let mut result = RECT::default();
    // SAFETY: all rects are valid.
    let _ = unsafe { UnionRect(&mut result, first, second) };
    result
}

pub fn expand_host_for_title_layer(mut dock_rect: RECT, position: DockPosition) -> RECT {
    const TITLE_WIDTH_AXIS_PADDING: i32 = 134;
    const TITLE_HEIGHT_AXIS_PADDING: i32 = 18;
    const TITLE_WIDTH_AND_GAP: i32 = 272;
    const TITLE_HEIGHT_AND_GAP: i32 = 42;
    match position {
        DockPosition::Top => {
            dock_rect.left -= TITLE_WIDTH_AXIS_PADDING;
            dock_rect.right += TITLE_WIDTH_AXIS_PADDING;
            dock_rect.bottom += TITLE_HEIGHT_AND_GAP;
        }
        DockPosition::Left => {
            dock_rect.top -= TITLE_HEIGHT_AXIS_PADDING;
            dock_rect.bottom += TITLE_HEIGHT_AXIS_PADDING;
            dock_rect.right += TITLE_WIDTH_AND_GAP;
        }
        DockPosition::Right => {
            dock_rect.top -= TITLE_HEIGHT_AXIS_PADDING;
            dock_rect.bottom += TITLE_HEIGHT_AXIS_PADDING;
            dock_rect.left -= TITLE_WIDTH_AND_GAP;
        }
        DockPosition::Bottom => {
            dock_rect.left -= TITLE_WIDTH_AXIS_PADDING;
            dock_rect.right += TITLE_WIDTH_AXIS_PADDING;
            dock_rect.top -= TITLE_HEIGHT_AND_GAP;
        }
    }
    dock_rect
}

pub fn expand_for_border_overdraw(mut visual_rect: RECT) -> RECT {
    const BORDER_OVERDRAW: i32 = 2;
    // SAFETY: `visual_rect` is a valid stack rect.
    if !unsafe { IsRectEmpty(&visual_rect) }.as_bool() {
        let _ = unsafe { InflateRect(&mut visual_rect, BORDER_OVERDRAW, BORDER_OVERDRAW) };
    }
    visual_rect
}

pub fn reserve_collection_popup_envelope(
    dock_rect: &RECT,
    work_area: &RECT,
    position: DockPosition,
    maximum_popup_size: SIZE,
) -> RECT {
    if maximum_popup_size.cx <= 0 || maximum_popup_size.cy <= 0 {
        return RECT::default();
    }

    const POPUP_GAP: i32 = 12;
    const PLACEMENT_SLACK: i32 = 48;
    let mut envelope = match position {
        DockPosition::Top => RECT {
            left: dock_rect.left - maximum_popup_size.cx / 2,
            top: dock_rect.top,
            right: dock_rect.right + maximum_popup_size.cx / 2,
            bottom: dock_rect.bottom + POPUP_GAP + maximum_popup_size.cy,
        },
        DockPosition::Left => RECT {
            left: dock_rect.left,
            top: dock_rect.top - maximum_popup_size.cy / 2,
            right: dock_rect.right + POPUP_GAP + maximum_popup_size.cx,
            bottom: dock_rect.bottom + maximum_popup_size.cy / 2,
        },
        DockPosition::Right => RECT {
            left: dock_rect.left - POPUP_GAP - maximum_popup_size.cx,
            top: dock_rect.top - maximum_popup_size.cy / 2,
            right: dock_rect.right,
            bottom: dock_rect.bottom + maximum_popup_size.cy / 2,
        },
        DockPosition::Bottom => RECT {
            left: dock_rect.left - maximum_popup_size.cx / 2,
            top: dock_rect.top - POPUP_GAP - maximum_popup_size.cy,
            right: dock_rect.right + maximum_popup_size.cx / 2,
            bottom: dock_rect.bottom,
        },
    };
    // SAFETY: rects are valid stack values.
    let _ = unsafe { InflateRect(&mut envelope, PLACEMENT_SLACK, PLACEMENT_SLACK) };

    let mut popup_work = *work_area;
    // SAFETY: rects are valid stack values.
    let _ = unsafe { InflateRect(&mut popup_work, -POPUP_GAP, -POPUP_GAP) };
    let mut clipped = RECT::default();
    // SAFETY: rects are valid stack values.
    if !unsafe { IntersectRect(&mut clipped, &envelope, &popup_work) }.as_bool() {
        return RECT::default();
    }
    clipped
}

pub fn should_render_desktop_dock(
    floating_dock_owns_visual: bool,
    selected_for_floating_host: bool,
) -> bool {
    !floating_dock_owns_visual || !selected_for_floating_host
}

pub fn should_retire_desktop_dock_copy(
    floating_frame_ready: bool,
    presentation_barrier_succeeded: bool,
) -> bool {
    floating_frame_ready && presentation_barrier_succeeded
}

pub fn should_render_floating_dock_frame(floating_dock_visible: bool, close_pending: bool) -> bool {
    floating_dock_visible && !close_pending
}

pub fn can_run_post_close_action_immediately(
    floating_dock_visible: bool,
    close_pending: bool,
    floating_dock_window_visible: bool,
) -> bool {
    !floating_dock_visible && !close_pending && !floating_dock_window_visible
}

pub fn should_invalidate_desktop_hover(handling_floating_dock_input: bool) -> bool {
    !handling_floating_dock_input
}

pub fn needs_immediate_pointer_present(
    item_drag_active: bool,
    widget_preview_active: bool,
    marquee_active: bool,
) -> bool {
    item_drag_active || widget_preview_active || marquee_active
}

pub fn should_present_pointer_frame(now: u64, last_present: u64, force_immediate: bool) -> bool {
    force_immediate
        || last_present == 0
        || now < last_present
        || now - last_present >= POINTER_FRAME_INTERVAL_MS
}

pub fn remaining_pointer_frame_delay(now: u64, last_present: u64) -> u32 {
    if last_present == 0 || now < last_present {
        return 0;
    }
    let elapsed = now - last_present;
    if elapsed >= POINTER_FRAME_INTERVAL_MS {
        return 0;
    }
    (POINTER_FRAME_INTERVAL_MS - elapsed) as u32
}

pub fn floating_visibility_changes_static_scene(was_visible: bool, is_visible: bool) -> bool {
    was_visible != is_visible
}

pub fn should_close_collection_popup(open_widget_index: usize, clicked_widget_index: usize) -> bool {
    open_widget_index != usize::MAX && open_widget_index == clicked_widget_index
}

pub fn should_close_collection_popup_on_pointer_down(
    open_widget_index: usize,
    pressed_dock_widget_index: usize,
    point_inside_popup: bool,
) -> bool {
    if open_widget_index == usize::MAX || point_inside_popup {
        return false;
    }
    !should_close_collection_popup(open_widget_index, pressed_dock_widget_index)
}

pub fn window_point_to_desktop_point(window_point: POINT, desktop_source_rect: &RECT) -> POINT {
    POINT {
        x: window_point.x + desktop_source_rect.left,
        y: window_point.y + desktop_source_rect.top,
    }
}

pub fn desktop_rect_to_window_rect(mut desktop_rect: RECT, desktop_source_rect: &RECT) -> RECT {
    // SAFETY: rects are valid stack values.
    let _ = unsafe {
        OffsetRect(
            &mut desktop_rect,
            -desktop_source_rect.left,
            -desktop_source_rect.top,
        )
    };
    desktop_rect
}

pub fn should_dismiss_for_pointer_down(
    dragging: bool,
    context_menu_active: bool,
    desktop_point: POINT,
    dock_rect: &RECT,
    popup_rect: &RECT,
    preview_rect: &RECT,
    sibling_interaction_rect: &RECT,
) -> bool {
    if dragging || context_menu_active {
        return false;
    }
    // SAFETY: all rects are valid references.
    unsafe {
        if PtInRect(dock_rect, desktop_point).as_bool()
            || (!IsRectEmpty(preview_rect).as_bool()
                && PtInRect(preview_rect, desktop_point).as_bool())
            || (!IsRectEmpty(sibling_interaction_rect).as_bool()
                && PtInRect(sibling_interaction_rect, desktop_point).as_bool())
        {
            return false;
        }
        IsRectEmpty(popup_rect).as_bool() || !PtInRect(popup_rect, desktop_point).as_bool()
    }
}

pub fn is_point_in_visible_layer(
    desktop_point: POINT,
    dock_rect: &RECT,
    popup_rect: &RECT,
    tooltip_rect: &RECT,
) -> bool {
    // SAFETY: all rects are valid references.
    unsafe {
        PtInRect(dock_rect, desktop_point).as_bool()
            || (!IsRectEmpty(popup_rect).as_bool() && PtInRect(popup_rect, desktop_point).as_bool())
            || (!IsRectEmpty(tooltip_rect).as_bool()
                && PtInRect(tooltip_rect, desktop_point).as_bool())
    }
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
    fn foreground_and_topmost_rules() {
        assert!(has_any_summon_trigger(true, false));
        assert!(!has_any_summon_trigger(false, false));
        assert!(should_use_floating_dock_logical_foreground(true, false, true, false));
        assert!(!should_use_floating_dock_logical_foreground(true, false, false, true));
        assert!(should_refocus_floating_dock_keyboard_session(true, true, 0, 0));
        assert!(!should_refocus_floating_dock_keyboard_session(true, true, 1, 0));
        assert!(should_floating_dock_be_topmost(true, 0));
        assert!(!should_floating_dock_be_topmost(true, 1));
        assert!(should_change_floating_dock_topmost(false, true));
    }

    #[test]
    fn edge_scaling_and_hit_testing() {
        assert_eq!(scale_edge_swipe_dip(4, 96), 4);
        assert_eq!(scale_edge_swipe_dip(4, 144), 6);
        let monitor = rect(0, 0, 1920, 1080);
        assert!(is_point_on_dock_screen_edge(
            POINT { x: 100, y: 1078 },
            &monitor,
            DockPosition::Bottom,
            4
        ));
        assert!(!is_point_on_dock_screen_edge(
            POINT { x: 100, y: 1070 },
            &monitor,
            DockPosition::Bottom,
            4
        ));
        assert!(is_point_on_dock_screen_edge(
            POINT { x: 0, y: 500 },
            &monitor,
            DockPosition::Left,
            4
        ));
        assert!(is_point_on_dock_screen_edge(
            POINT { x: 1918, y: 500 },
            &monitor,
            DockPosition::Right,
            4
        ));
        assert!(is_point_on_dock_screen_edge(
            POINT { x: 500, y: 2 },
            &monitor,
            DockPosition::Top,
            4
        ));
        assert!(has_new_pointer_button_press(0b10, 0b01, 0));
        assert!(!has_new_pointer_button_press(0b01, 0b01, 0));
    }

    #[test]
    fn edge_swipe_detector_latches_until_leave() {
        let monitor = rect(0, 0, 1920, 1080);
        let mut detector = EdgeSwipeDetector::default();
        assert!(!detector.update(
            POINT { x: 100, y: 1078 },
            &monitor,
            DockPosition::Bottom,
            1000,
            4,
            72,
            EDGE_SWIPE_MAXIMUM_DURATION_MS
        ));
        assert!(detector.is_tracking());
        assert!(!detector.update(
            POINT { x: 150, y: 1078 },
            &monitor,
            DockPosition::Bottom,
            1100,
            4,
            72,
            EDGE_SWIPE_MAXIMUM_DURATION_MS
        ));
        assert!(detector.update(
            POINT { x: 180, y: 1078 },
            &monitor,
            DockPosition::Bottom,
            1200,
            4,
            72,
            EDGE_SWIPE_MAXIMUM_DURATION_MS
        ));
        assert!(detector.is_awaiting_edge_leave());
        assert!(!detector.update(
            POINT { x: 400, y: 1078 },
            &monitor,
            DockPosition::Bottom,
            1300,
            4,
            72,
            EDGE_SWIPE_MAXIMUM_DURATION_MS
        ));
        assert!(!detector.update(
            POINT { x: 400, y: 500 },
            &monitor,
            DockPosition::Bottom,
            1400,
            4,
            72,
            EDGE_SWIPE_MAXIMUM_DURATION_MS
        ));
        assert!(!detector.is_tracking());
        assert!(!detector.is_awaiting_edge_leave());
        // Timed out stroke restarts tracking.
        assert!(!detector.update(
            POINT { x: 100, y: 1078 },
            &monitor,
            DockPosition::Bottom,
            2000,
            4,
            72,
            EDGE_SWIPE_MAXIMUM_DURATION_MS
        ));
        assert!(!detector.update(
            POINT { x: 300, y: 1078 },
            &monitor,
            DockPosition::Bottom,
            3000,
            4,
            72,
            EDGE_SWIPE_MAXIMUM_DURATION_MS
        ));
        assert!(detector.is_tracking());
    }

    #[test]
    fn rect_expansion_and_popup_envelope() {
        assert_eq!(
            union_non_empty_rects(&rect(0, 0, 0, 0), &rect(1, 2, 3, 4)),
            rect(1, 2, 3, 4)
        );
        assert_eq!(
            union_non_empty_rects(&rect(0, 0, 10, 10), &rect(20, 20, 30, 30)),
            rect(0, 0, 30, 30)
        );
        assert_eq!(
            expand_host_for_title_layer(rect(100, 1000, 500, 1040), DockPosition::Bottom),
            rect(-34, 958, 634, 1040)
        );
        assert_eq!(
            expand_host_for_title_layer(rect(100, 100, 140, 500), DockPosition::Left),
            rect(100, 82, 412, 518)
        );
        assert_eq!(
            expand_for_border_overdraw(rect(10, 10, 20, 20)),
            rect(8, 8, 22, 22)
        );
        let envelope = reserve_collection_popup_envelope(
            &rect(100, 1000, 300, 1040),
            &rect(0, 0, 1920, 1040),
            DockPosition::Bottom,
            SIZE { cx: 200, cy: 300 },
        );
        // raw: left 0, top 688, right 400, bottom 1040; inflate 48 -> (-48,640,448,1088)
        // popup work: (12,12,1908,1028) -> clipped (12,640,448,1028)
        assert_eq!(envelope, rect(12, 640, 448, 1028));
        assert_eq!(
            reserve_collection_popup_envelope(
                &rect(100, 1000, 300, 1040),
                &rect(0, 0, 1920, 1040),
                DockPosition::Bottom,
                SIZE { cx: 0, cy: 0 }
            ),
            RECT::default()
        );
    }

    #[test]
    fn frame_visibility_and_present_throttle() {
        assert!(should_render_desktop_dock(false, true));
        assert!(!should_render_desktop_dock(true, true));
        assert!(should_retire_desktop_dock_copy(true, true));
        assert!(should_render_floating_dock_frame(true, false));
        assert!(!should_render_floating_dock_frame(true, true));
        assert!(can_run_post_close_action_immediately(false, false, false));
        assert!(should_invalidate_desktop_hover(false));
        assert!(needs_immediate_pointer_present(false, true, false));
        assert!(should_present_pointer_frame(100, 0, false));
        assert!(!should_present_pointer_frame(100, 95, false));
        assert!(should_present_pointer_frame(103, 95, false));
        assert!(should_present_pointer_frame(96, 95, true));
        assert_eq!(remaining_pointer_frame_delay(95, 0), 0);
        assert_eq!(remaining_pointer_frame_delay(100, 95), 3);
        assert_eq!(remaining_pointer_frame_delay(99, 95), 4);
        assert!(floating_visibility_changes_static_scene(false, true));
        assert!(!floating_visibility_changes_static_scene(true, true));
    }

    #[test]
    fn popup_close_and_point_conversions() {
        assert!(should_close_collection_popup(2, 2));
        assert!(!should_close_collection_popup(usize::MAX, usize::MAX));
        assert!(should_close_collection_popup_on_pointer_down(2, 3, false));
        assert!(!should_close_collection_popup_on_pointer_down(2, 2, false));
        assert!(!should_close_collection_popup_on_pointer_down(2, 3, true));
        let source = rect(100, 200, 300, 400);
        assert_eq!(
            window_point_to_desktop_point(POINT { x: 5, y: 6 }, &source),
            POINT { x: 105, y: 206 }
        );
        assert_eq!(
            desktop_rect_to_window_rect(rect(105, 206, 150, 250), &source),
            rect(5, 6, 50, 50)
        );
    }

    #[test]
    fn pointer_down_dismiss_and_visible_layer() {
        let dock = rect(0, 1000, 500, 1040);
        let popup = rect(100, 700, 400, 990);
        let preview = rect(600, 900, 800, 990);
        let sibling = rect(900, 900, 1000, 990);
        let inside = POINT { x: 200, y: 800 };
        let dock_point = POINT { x: 20, y: 1010 };
        let preview_point = POINT { x: 650, y: 950 };
        let sibling_point = POINT { x: 950, y: 950 };
        let outside = POINT { x: 1500, y: 500 };
        assert!(should_dismiss_for_pointer_down(false, false, outside, &dock, &popup, &preview, &sibling));
        assert!(!should_dismiss_for_pointer_down(false, false, inside, &dock, &popup, &preview, &sibling));
        assert!(!should_dismiss_for_pointer_down(false, false, dock_point, &dock, &popup, &preview, &sibling));
        assert!(!should_dismiss_for_pointer_down(false, false, preview_point, &dock, &popup, &preview, &sibling));
        assert!(!should_dismiss_for_pointer_down(false, false, sibling_point, &dock, &popup, &preview, &sibling));
        assert!(!should_dismiss_for_pointer_down(true, false, outside, &dock, &popup, &preview, &sibling));
        assert!(!should_dismiss_for_pointer_down(false, true, outside, &dock, &popup, &preview, &sibling));
        assert!(is_point_in_visible_layer(inside, &dock, &popup, &preview));
        assert!(is_point_in_visible_layer(dock_point, &dock, &popup, &preview));
        assert!(is_point_in_visible_layer(preview_point, &dock, &popup, &preview));
        assert!(!is_point_in_visible_layer(sibling_point, &dock, &popup, &preview));
    }
}
