//! Port of the legacy `src/widgets/collection_group_rules.h`.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    #[must_use]
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }
}

pub const fn intersects(a: &Rect, b: &Rect) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

pub const fn should_occupy_desktop_grid(is_grouped_child: bool) -> bool {
    !is_grouped_child
}

pub fn clip_to_viewport(candidate: &Rect, viewport: &Rect) -> Option<Rect> {
    let clipped = Rect {
        left: candidate.left.max(viewport.left),
        top: candidate.top.max(viewport.top),
        right: candidate.right.min(viewport.right),
        bottom: candidate.bottom.min(viewport.bottom),
    };
    if clipped.left >= clipped.right || clipped.top >= clipped.bottom {
        return None;
    }
    Some(clipped)
}

pub fn distribute_widths_to_fill(mut widths: Vec<i32>, available_width: i32) -> Vec<i32> {
    let total_width: i32 = widths.iter().sum();
    if widths.is_empty() || total_width >= available_width {
        return widths;
    }

    let extra = available_width - total_width;
    let count = widths.len() as i32;
    let per_tab = extra / count;
    let remainder = extra % count;
    for (i, width) in widths.iter_mut().enumerate() {
        *width += per_tab + if (i as i32) < remainder { 1 } else { 0 };
    }
    widths
}

pub const fn marquee_selects_viewport_item(
    mut item_viewport_rect: Rect,
    scroll_offset: i32,
    marquee_content_rect: &Rect,
) -> bool {
    item_viewport_rect.top += scroll_offset;
    item_viewport_rect.bottom += scroll_offset;
    intersects(&item_viewport_rect, marquee_content_rect)
}

pub fn resolve_active_item<T: Clone + PartialEq + Default>(valid_items: &[T], requested: &T) -> T {
    if valid_items.iter().any(|item| item == requested) {
        return requested.clone();
    }
    valid_items.first().cloned().unwrap_or_default()
}

pub fn reorder_items<T: Clone>(
    source: &[T],
    selected_indices: &[usize],
    insert_before: usize,
) -> Vec<T> {
    let mut selected: Vec<usize> = selected_indices
        .iter()
        .copied()
        .filter(|&index| index < source.len())
        .collect();
    selected.sort_unstable();
    selected.dedup();
    if selected.is_empty() {
        return source.to_vec();
    }

    let mut moving = Vec::with_capacity(selected.len());
    let mut remaining = Vec::with_capacity(source.len() - selected.len());

    let mut selected_cursor = 0usize;
    for (i, item) in source.iter().enumerate() {
        if selected_cursor < selected.len() && selected[selected_cursor] == i {
            moving.push(item.clone());
            selected_cursor += 1;
        } else {
            remaining.push(item.clone());
        }
    }

    let insert_before = insert_before.min(source.len());
    let removed_before = selected
        .iter()
        .filter(|&&index| index < insert_before)
        .count();
    let adjusted_insert = (insert_before - removed_before).min(remaining.len());
    remaining.splice(adjusted_insert..adjusted_insert, moving);
    remaining
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileGroupChildKind {
    DesktopFileCategories,
    FolderMapping,
    Collection,
    CollectionGroup,
    FileGroup,
    Lua,
    Guide,
}

pub const fn accepts_file_group_child(kind: FileGroupChildKind) -> bool {
    matches!(
        kind,
        FileGroupChildKind::DesktopFileCategories | FileGroupChildKind::FolderMapping
    )
}

pub const fn should_show_inner_category_tabs(
    enabled: bool,
    search_box_visible: bool,
    search_text_empty: bool,
) -> bool {
    enabled && (!search_box_visible || search_text_empty)
}

pub const fn should_show_file_group_source_tabs(
    search_box_visible: bool,
    search_text_empty: bool,
) -> bool {
    !search_box_visible || search_text_empty
}

pub const fn clamp_independent_tab_scroll(
    requested: i32,
    content_width: i32,
    viewport_width: i32,
) -> i32 {
    let max = content_width - viewport_width;
    let max = if max > 0 { max } else { 0 };
    if requested < 0 {
        0
    } else if requested > max {
        max
    } else {
        requested
    }
}

#[allow(clippy::too_many_arguments)]
pub const fn resolve_categorized_content_top(
    body_top: i32,
    body_bottom: i32,
    tabs_visible: bool,
    tabs_bottom: i32,
    search_visible: bool,
    search_bottom: i32,
    hosted_tab_rows: i32,
    tab_row_stride: i32,
    tabs_gap: i32,
    search_gap: i32,
) -> i32 {
    let rows = if hosted_tab_rows > 0 {
        hosted_tab_rows
    } else {
        0
    };
    let stride = if tab_row_stride > 0 {
        tab_row_stride
    } else {
        0
    };
    let content_top = if tabs_visible {
        tabs_bottom + tabs_gap
    } else if search_visible {
        search_bottom + search_gap + rows * stride
    } else {
        body_top + rows * stride
    };
    if content_top < body_top {
        body_top
    } else if content_top > body_bottom {
        body_bottom
    } else {
        content_top
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragSourceSelection {
    Captured,
    Rebuild,
}

pub const fn select_drag_source(
    captured_available: bool,
    same_drag_session: bool,
) -> DragSourceSelection {
    if captured_available && same_drag_session {
        DragSourceSelection::Captured
    } else {
        DragSourceSelection::Rebuild
    }
}

pub fn claim_unique_allowed_items<T: Clone + PartialEq>(
    candidates: &[T],
    claimed: &mut Vec<T>,
    is_allowed: impl Fn(&T) -> bool,
) -> Vec<T> {
    let mut result = Vec::new();
    for item in candidates {
        if !is_allowed(item) || claimed.contains(item) || result.contains(item) {
            continue;
        }
        result.push(item.clone());
        claimed.push(item.clone());
    }
    result
}

pub fn take_all_for_release<T, Active: Default>(
    children: &mut Vec<T>,
    active: &mut Active,
) -> Vec<T> {
    let released = std::mem::take(children);
    *active = Active::default();
    released
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub columns: i32,
    pub rows: i32,
}

impl Default for Span {
    fn default() -> Self {
        Self {
            columns: 1,
            rows: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Placement {
    pub column: i32,
    pub row: i32,
    pub span: Span,
}

/// Plans exact grid placements without searching alternate locations.
pub fn plan_exact_placements(
    page_columns: i32,
    page_rows: i32,
    target_column: i32,
    target_row: i32,
    requested_spans: &[Span],
    is_area_occupied: impl Fn(&Placement) -> bool,
    mut mark_area_occupied: impl FnMut(&Placement),
) -> Option<Vec<Placement>> {
    let page_columns = page_columns.max(1);
    let page_rows = page_rows.max(1);

    let mut result = Vec::with_capacity(requested_spans.len());
    let mut cursor_column = target_column;
    let mut cursor_row = target_row;

    for requested in requested_spans {
        let columns = requested.columns.clamp(1, page_columns);
        let rows = requested.rows.clamp(1, page_rows);
        let placement = Placement {
            column: cursor_column.clamp(0, page_columns - columns),
            row: cursor_row.clamp(0, page_rows - rows),
            span: Span { columns, rows },
        };

        if is_area_occupied(&placement) {
            return None;
        }

        result.push(placement);
        mark_area_occupied(&placement);

        cursor_column = placement.column + placement.span.columns;
        cursor_row = placement.row;
        if cursor_column >= page_columns {
            cursor_column = 0;
            cursor_row += placement.span.rows;
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_helpers() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(5, 5, 15, 15);
        assert!(intersects(&a, &b));
        assert!(should_occupy_desktop_grid(false));
        assert!(!should_occupy_desktop_grid(true));
        assert_eq!(
            clip_to_viewport(&Rect::new(-5, -5, 20, 20), &a),
            Some(Rect::new(0, 0, 10, 10))
        );
        assert_eq!(clip_to_viewport(&Rect::new(10, 0, 20, 10), &a), None);
        assert!(marquee_selects_viewport_item(
            Rect::new(10, 10, 20, 20),
            5,
            &Rect::new(10, 10, 20, 20)
        ));
    }

    #[test]
    fn widths_distribute_remainder_left_to_right() {
        assert_eq!(
            distribute_widths_to_fill(vec![10, 10, 10], 100),
            vec![34, 33, 33]
        );
        assert_eq!(distribute_widths_to_fill(vec![40, 40], 50), vec![40, 40]);
        assert_eq!(distribute_widths_to_fill(vec![], 50), Vec::<i32>::new());
    }

    #[test]
    fn reorder_moves_selected_stably() {
        let source = vec![0, 1, 2, 3, 4];
        assert_eq!(
            reorder_items(&source, &[3, 1, 3, 99], 5),
            vec![0, 2, 4, 1, 3]
        );
        assert_eq!(reorder_items(&source, &[0, 1], 4), vec![2, 3, 0, 1, 4]);
        assert_eq!(reorder_items(&source, &[], 2), source);
        assert_eq!(resolve_active_item(&[1, 2, 3], &2), 2);
        assert_eq!(resolve_active_item(&[1, 2, 3], &9), 1);
        assert_eq!(resolve_active_item::<i32>(&[], &9), 0);
    }

    #[test]
    fn tab_and_content_layout_rules() {
        assert!(accepts_file_group_child(
            FileGroupChildKind::DesktopFileCategories
        ));
        assert!(accepts_file_group_child(FileGroupChildKind::FolderMapping));
        assert!(!accepts_file_group_child(FileGroupChildKind::Collection));
        assert!(!should_show_inner_category_tabs(true, true, false));
        assert!(should_show_inner_category_tabs(true, true, true));
        assert_eq!(clamp_independent_tab_scroll(-5, 100, 40), 0);
        assert_eq!(clamp_independent_tab_scroll(90, 100, 40), 60);
        assert_eq!(clamp_independent_tab_scroll(20, 100, 40), 20);
        assert_eq!(
            resolve_categorized_content_top(10, 200, true, 30, true, 50, 2, 20, 4, 6),
            34
        );
        assert_eq!(
            resolve_categorized_content_top(10, 200, false, 30, true, 50, 2, 20, 4, 6),
            96
        );
        assert_eq!(
            resolve_categorized_content_top(10, 200, false, 30, false, 50, 2, 20, 4, 6),
            50
        );
        assert_eq!(
            resolve_categorized_content_top(10, 200, true, 300, false, 50, 2, 20, 4, 6),
            200
        );
        assert_eq!(
            select_drag_source(true, true),
            DragSourceSelection::Captured
        );
        assert_eq!(
            select_drag_source(true, false),
            DragSourceSelection::Rebuild
        );
    }

    #[test]
    fn claim_and_release_helpers() {
        let mut claimed = vec![2];
        let result = claim_unique_allowed_items(&[1, 2, 3, 1, 4], &mut claimed, |item| {
            *item % 2 == 0 || *item == 1
        });
        assert_eq!(result, vec![1, 4]);
        assert_eq!(claimed, vec![2, 1, 4]);
        let mut children = vec!['a', 'b'];
        let mut active = Some('a');
        assert_eq!(
            take_all_for_release(&mut children, &mut active),
            vec!['a', 'b']
        );
        assert!(children.is_empty());
        assert_eq!(active, None);
    }

    #[test]
    fn exact_placements_wrap_and_fail_on_occupied() {
        let spans = [
            Span {
                columns: 2,
                rows: 1,
            },
            Span {
                columns: 2,
                rows: 2,
            },
        ];
        let occupied = std::cell::RefCell::new(Vec::<(i32, i32)>::new());
        let placements = plan_exact_placements(
            3,
            4,
            1,
            0,
            &spans,
            |p| occupied.borrow().contains(&(p.column, p.row)),
            |p| occupied.borrow_mut().push((p.column, p.row)),
        )
        .unwrap();
        assert_eq!(placements.len(), 2);
        assert_eq!(placements[0].column, 1);
        assert_eq!(placements[0].row, 0);
        assert_eq!(placements[1].column, 0);
        assert_eq!(placements[1].row, 1);
        assert_eq!(
            placements[1].span,
            Span {
                columns: 2,
                rows: 2
            }
        );

        let blocked = plan_exact_placements(3, 4, 0, 0, &spans, |_| true, |_| {});
        assert!(blocked.is_none());
    }
}
