//! Port of the legacy `src/dock_collection_icon_rules.h`.

use windows::Win32::Foundation::RECT;

pub const CONTENT_PERCENT: i32 = 70;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Layout {
    pub background: RECT,
    pub content: RECT,
    pub gap: i32,
    pub cell_size: i32,
    pub group_size: i32,
}

const fn clamp_i32(value: i32, minimum: i32, maximum: i32) -> i32 {
    if value < minimum {
        minimum
    } else if value > maximum {
        maximum
    } else {
        value
    }
}

/// Splits a Dock collection icon into its four-cell preview layout.
#[must_use]
pub const fn calculate_layout(icon_rect: RECT) -> Layout {
    let mut result = Layout {
        background: icon_rect,
        content: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        gap: 0,
        cell_size: 0,
        group_size: 0,
    };
    let width = icon_rect.right - icon_rect.left;
    let width = if width < 0 { 0 } else { width };
    let height = icon_rect.bottom - icon_rect.top;
    let height = if height < 0 { 0 } else { height };
    let outer_side = if width < height { width } else { height };
    if outer_side <= 0 {
        return result;
    }

    let mut content_side = (outer_side * CONTENT_PERCENT + 50) / 100;
    if content_side < 1 {
        content_side = 1;
    }
    let content_left = icon_rect.left + (width - content_side) / 2;
    let content_top = icon_rect.top + (height - content_side) / 2;
    result.content = RECT {
        left: content_left,
        top: content_top,
        right: content_left + content_side,
        bottom: content_top + content_side,
    };

    let preferred_gap = clamp_i32((content_side * 4 + 50) / 100, 2, 4);
    let max_gap = if content_side - 2 < 0 {
        0
    } else {
        content_side - 2
    };
    result.gap = if preferred_gap < max_gap {
        preferred_gap
    } else {
        max_gap
    };
    let cell = (content_side - result.gap) / 2;
    result.cell_size = if cell < 1 { 1 } else { cell };
    result.group_size = result.cell_size * 2 + result.gap;
    result
}

/// Returns the rectangle of one preview cell.
#[must_use]
pub const fn cell_rect(layout: &Layout, column: i32, row: i32) -> RECT {
    let content_width = layout.content.right - layout.content.left;
    let content_height = layout.content.bottom - layout.content.top;
    let group_left = layout.content.left + (content_width - layout.group_size) / 2;
    let group_top = layout.content.top + (content_height - layout.group_size) / 2;
    let column = clamp_i32(column, 0, 1);
    let row = clamp_i32(row, 0, 1);
    let left = group_left + column * (layout.cell_size + layout.gap);
    let top = group_top + row * (layout.cell_size + layout.gap);
    RECT {
        left,
        top,
        right: left + layout.cell_size,
        bottom: top + layout.cell_size,
    }
}

#[cfg(test)]
mod tests {
    use super::{calculate_layout, cell_rect};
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
    fn square_icon_produces_a_four_cell_group() {
        let layout = calculate_layout(rect(0, 0, 100, 100));
        assert_eq!(layout.background, rect(0, 0, 100, 100));
        assert_eq!(layout.content, rect(15, 15, 85, 85));
        assert_eq!(layout.gap, 3);
        assert_eq!(layout.cell_size, 33);
        assert_eq!(layout.group_size, 69);
        assert_eq!(cell_rect(&layout, 0, 0), rect(15, 15, 48, 48));
        assert_eq!(cell_rect(&layout, 1, 1), rect(51, 51, 84, 84));
    }

    #[test]
    fn empty_rect_stays_zero() {
        let layout = calculate_layout(rect(10, 10, 10, 40));
        assert_eq!(layout.content, RECT::default());
        assert_eq!(layout.cell_size, 0);
    }

    #[test]
    fn cell_indices_are_clamped() {
        let layout = calculate_layout(rect(0, 0, 100, 100));
        assert_eq!(cell_rect(&layout, -1, 0), cell_rect(&layout, 0, 0));
        assert_eq!(cell_rect(&layout, 5, 9), cell_rect(&layout, 1, 1));
    }
}
