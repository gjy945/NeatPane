//! Port of the legacy `src/dock_rename_layout.h`.

use windows::Win32::Foundation::RECT;

use crate::dock_settings::DockPosition;

/// Places the inline rename editor next to the docked label.
#[must_use]
pub fn calculate_adjacent_edit_rect(
    anchor_screen: RECT,
    work_area: RECT,
    position: DockPosition,
    desired_width: i32,
    desired_height: i32,
    gap: i32,
    margin: i32,
) -> RECT {
    let safe_margin = margin.max(0);
    let available_width = 1.max(
        (work_area.right - work_area.left) - safe_margin * 2,
    );
    let available_height = 1.max(
        (work_area.bottom - work_area.top) - safe_margin * 2,
    );
    let width = desired_width.clamp(1, available_width);
    let height = desired_height.clamp(1, available_height);
    let spacing = gap.max(0);
    let anchor_center_x = (anchor_screen.left + anchor_screen.right) / 2;
    let anchor_center_y = (anchor_screen.top + anchor_screen.bottom) / 2;

    let mut left = anchor_center_x - width / 2;
    let mut top = anchor_screen.top - spacing - height;
    match position {
        DockPosition::Top => {
            top = anchor_screen.bottom + spacing;
        }
        DockPosition::Left => {
            left = anchor_screen.right + spacing;
            top = anchor_center_y - height / 2;
        }
        DockPosition::Right => {
            left = anchor_screen.left - spacing - width;
            top = anchor_center_y - height / 2;
        }
        DockPosition::Bottom => {}
    }

    let minimum_left = work_area.left + safe_margin;
    let maximum_left = minimum_left.max(work_area.right - safe_margin - width);
    let minimum_top = work_area.top + safe_margin;
    let maximum_top = minimum_top.max(work_area.bottom - safe_margin - height);
    left = left.clamp(minimum_left, maximum_left);
    top = top.clamp(minimum_top, maximum_top);
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

#[cfg(test)]
mod tests {
    use super::calculate_adjacent_edit_rect;
    use crate::dock_settings::DockPosition;
    use windows::Win32::Foundation::RECT;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn bottom_dock_places_the_editor_above_the_anchor() {
        let anchor = rect(400, 1000, 600, 1040);
        let work = rect(0, 0, 1920, 1080);
        let edit = calculate_adjacent_edit_rect(
            anchor,
            work,
            DockPosition::Bottom,
            200,
            30,
            4,
            8,
        );
        assert_eq!(edit, rect(400, 966, 600, 996));
    }

    #[test]
    fn right_dock_places_the_editor_to_the_left() {
        let anchor = rect(1880, 500, 1920, 600);
        let work = rect(0, 0, 1920, 1080);
        let edit = calculate_adjacent_edit_rect(
            anchor,
            work,
            DockPosition::Right,
            160,
            24,
            6,
            8,
        );
        assert_eq!(edit, rect(1714, 538, 1874, 562));
    }

    #[test]
    fn editor_is_clamped_inside_the_work_area() {
        let anchor = rect(10, 10, 30, 30);
        let work = rect(0, 0, 800, 600);
        let edit = calculate_adjacent_edit_rect(
            anchor,
            work,
            DockPosition::Top,
            2000,
            2000,
            -5,
            10,
        );
        assert_eq!(edit.left, 10);
        assert_eq!(edit.top, 10);
        assert_eq!(edit.right, 790);
        assert_eq!(edit.bottom, 590);
    }

    #[test]
    fn zero_margin_still_uses_the_work_area() {
        let anchor = rect(0, 0, 100, 20);
        let work = rect(0, 0, 300, 200);
        let edit = calculate_adjacent_edit_rect(
            anchor,
            work,
            DockPosition::Left,
            1000,
            1000,
            0,
            0,
        );
        assert_eq!(edit, rect(0, 0, 300, 200));
    }
}
