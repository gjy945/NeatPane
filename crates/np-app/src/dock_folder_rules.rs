//! Port of the legacy `src/dock_folder_rules.h`.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryGroup {
    Main,
    Folder,
    Recycle,
}

#[must_use]
pub const fn rank(group: EntryGroup) -> i32 {
    match group {
        EntryGroup::Main => 0,
        EntryGroup::Folder => 1,
        EntryGroup::Recycle => 2,
    }
}

/// Stable-sorts entries by group rank (main, folder, recycle).
pub fn stable_normalize<Entry, Classifier>(entries: &mut [Entry], classify: Classifier)
where
    Classifier: Fn(&Entry) -> EntryGroup,
{
    entries.sort_by_key(|entry| rank(classify(entry)));
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct InsertRange {
    pub begin: usize,
    pub end: usize,
}

#[must_use]
pub const fn group_insert_range(
    folder_source: bool,
    main_count: usize,
    folder_count: usize,
) -> InsertRange {
    if folder_source {
        InsertRange {
            begin: main_count,
            end: main_count + folder_count,
        }
    } else {
        InsertRange {
            begin: 0,
            end: main_count,
        }
    }
}

#[must_use]
pub const fn shared_scrollable_extent(
    main_count: usize,
    running_count: usize,
    frequent_count: usize,
    folder_count: usize,
    item_pitch: i32,
    separator_gap: i32,
) -> i64 {
    let mut separator_count = 0i64;
    if running_count > 0 && main_count > 0 {
        separator_count += 1;
    }
    if frequent_count > 0 && (main_count > 0 || running_count > 0) {
        separator_count += 1;
    }
    if folder_count > 0 && (main_count > 0 || running_count > 0 || frequent_count > 0) {
        separator_count += 1;
    }
    (main_count + running_count + frequent_count + folder_count) as i64 * item_pitch as i64
        + separator_count * separator_gap as i64
}

#[must_use]
pub const fn scrollable_extent_for_layout(
    edge_attached: bool,
    main_count: usize,
    running_count: usize,
    frequent_count: usize,
    folder_count: usize,
    item_pitch: i32,
    separator_gap: i32,
) -> i64 {
    shared_scrollable_extent(
        main_count,
        running_count,
        frequent_count,
        if edge_attached { 0 } else { folder_count },
        item_pitch,
        separator_gap,
    )
}

#[must_use]
pub const fn edge_attached_trailing_reserve(
    folder_count: usize,
    trailing_control_count: usize,
    has_leading_items: bool,
    item_pitch: i32,
    separator_gap: i32,
) -> i64 {
    (folder_count + trailing_control_count) as i64 * item_pitch as i64
        + if has_leading_items {
            separator_gap as i64
        } else {
            0
        }
}

#[must_use]
pub const fn folder_axis_start_before_search(
    search_start: i64,
    folder_count: usize,
    folder_index: usize,
    item_pitch: i32,
) -> i64 {
    search_start - (folder_count - folder_index) as i64 * item_pitch as i64
}

#[cfg(test)]
mod tests {
    use super::{
        edge_attached_trailing_reserve, folder_axis_start_before_search, group_insert_range, rank,
        scrollable_extent_for_layout, shared_scrollable_extent, stable_normalize, EntryGroup,
    };

    #[test]
    fn ranks_order_main_folder_recycle() {
        assert!(rank(EntryGroup::Main) < rank(EntryGroup::Folder));
        assert!(rank(EntryGroup::Folder) < rank(EntryGroup::Recycle));
    }

    #[test]
    fn normalization_is_stable_within_groups() {
        let mut entries = vec![
            (3, EntryGroup::Recycle),
            (1, EntryGroup::Folder),
            (2, EntryGroup::Main),
            (0, EntryGroup::Main),
        ];
        stable_normalize(&mut entries, |entry| entry.1);
        assert_eq!(
            entries.iter().map(|entry| entry.0).collect::<Vec<_>>(),
            vec![2, 0, 1, 3]
        );
    }

    #[test]
    fn insert_ranges_follow_the_source_group() {
        assert_eq!(
            group_insert_range(true, 3, 2),
            super::InsertRange { begin: 3, end: 5 }
        );
        assert_eq!(
            group_insert_range(false, 3, 2),
            super::InsertRange { begin: 0, end: 3 }
        );
    }

    #[test]
    fn scroll_extent_counts_non_empty_separators() {
        assert_eq!(shared_scrollable_extent(2, 1, 1, 1, 10, 5), 5 * 10 + 3 * 5);
        assert_eq!(
            scrollable_extent_for_layout(true, 2, 1, 1, 1, 10, 5),
            4 * 10 + 2 * 5
        );
        assert_eq!(shared_scrollable_extent(0, 0, 0, 0, 10, 5), 0);
    }

    #[test]
    fn trailing_reserve_and_folder_axis() {
        assert_eq!(edge_attached_trailing_reserve(2, 1, true, 10, 6), 36);
        assert_eq!(edge_attached_trailing_reserve(2, 1, false, 10, 6), 30);
        assert_eq!(folder_axis_start_before_search(100, 4, 1, 10), 70);
    }
}
