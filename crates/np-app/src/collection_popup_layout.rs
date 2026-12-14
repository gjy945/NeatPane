//! Port of the legacy `src/collection_popup_layout.h`.

pub const MAXIMUM_COLUMNS: i32 = 5;
pub const EMPTY_COLUMNS: i32 = 3;
pub const EMPTY_ROWS: i32 = 2;

/// Preferred column count for `item_count` items.
#[must_use]
pub fn preferred_column_count(item_count: usize, maximum_columns: i32) -> i32 {
    let maximum_columns = maximum_columns.max(1);
    if item_count == 0 {
        return EMPTY_COLUMNS.min(maximum_columns);
    }
    (item_count.min(MAXIMUM_COLUMNS as usize) as i32).clamp(1, maximum_columns)
}

/// Row count required to lay out `item_count` items in `columns` columns.
#[must_use]
pub fn required_row_count(item_count: usize, columns: i32) -> i32 {
    let columns = columns.max(1);
    if item_count == 0 {
        return EMPTY_ROWS;
    }
    (((item_count as i32) + columns - 1) / columns).max(1)
}

/// Whether a press can start a marquee selection.
#[must_use]
pub const fn allows_marquee_start(
    point_inside_popup: bool,
    point_on_item: bool,
    point_on_control: bool,
) -> bool {
    point_inside_popup && !point_on_item && !point_on_control
}

#[cfg(test)]
mod tests {
    use super::{allows_marquee_start, preferred_column_count, required_row_count};

    #[test]
    fn empty_collections_use_the_placeholder_grid() {
        assert_eq!(preferred_column_count(0, 5), 3);
        assert_eq!(preferred_column_count(0, 2), 2);
        assert_eq!(required_row_count(0, 3), 2);
    }

    #[test]
    fn columns_are_capped_at_five() {
        assert_eq!(preferred_column_count(12, 8), 5);
        assert_eq!(preferred_column_count(4, 8), 4);
        assert_eq!(preferred_column_count(4, 2), 2);
        assert_eq!(preferred_column_count(0, 0), 1);
    }

    #[test]
    fn rows_round_up() {
        assert_eq!(required_row_count(7, 3), 3);
        assert_eq!(required_row_count(6, 3), 2);
        assert_eq!(required_row_count(1, 0), 1);
    }

    #[test]
    fn marquee_needs_blank_popup_space() {
        assert!(allows_marquee_start(true, false, false));
        assert!(!allows_marquee_start(false, false, false));
        assert!(!allows_marquee_start(true, true, false));
        assert!(!allows_marquee_start(true, false, true));
    }
}
