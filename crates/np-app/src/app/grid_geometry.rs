//! Port of the legacy `src/app/grid_geometry.h`.
//!
//! Pure grid geometry shared by desktop layout and Dock placement.

use windows::Win32::Foundation::RECT;

use crate::types::{GridCell, GridPage, GridSpan};

/// Whether the specified grid area fits inside the page.
pub fn grid_area_fits_page(page: &GridPage, cell: &GridCell, span: GridSpan) -> bool {
    if span.columns < 1 || span.rows < 1 {
        return false;
    }
    if cell.page_id != page.id {
        return false;
    }
    if cell.column < 0 || cell.row < 0 {
        return false;
    }
    cell.column + span.columns <= page.columns && cell.row + span.rows <= page.rows
}

pub fn find_grid_page<'a>(pages: &'a [GridPage], page_id: &str) -> Option<&'a GridPage> {
    pages.iter().find(|page| page.id == page_id)
}

/// Offset in pixels of the grid axis index.
pub fn get_grid_axis_offset(page: &GridPage, index: i32, horizontal: bool) -> i32 {
    let count = if horizontal { page.columns } else { page.rows };
    let cell_size = if horizontal {
        page.cell_width
    } else {
        page.cell_height
    };
    if index <= 0 || count <= 1 {
        return index.max(0) * cell_size;
    }

    let extent = if horizontal {
        page.work_area.right - page.work_area.left
    } else {
        page.work_area.bottom - page.work_area.top
    };
    let margin = if horizontal {
        page.margin_x
    } else {
        page.margin_y
    };
    let gap_space = (extent - margin * 2 - count * cell_size).max(0);
    let gap_count = count - 1;

    // Use a cumulative ratio so integer remainders are spread across all
    // internal gaps instead of being absorbed by the two outer margins.
    let distributed_gap = (index * gap_space + gap_count / 2) / gap_count;
    index * cell_size + distributed_gap
}

pub fn get_grid_rect(pages: &[GridPage], cell: &GridCell, span: GridSpan) -> RECT {
    get_item_grid_rect(pages, cell, span, false)
}

/// Vertical cell extent and gap used by desktop items.
///
/// When icon names are hidden the item grid ignores the reserved label area
/// and packs icons into roughly square cells, while the widget grid keeps its
/// original cell geometry.
#[must_use]
pub fn item_grid_metrics(page: &GridPage, compact: bool) -> (i32, i32) {
    if !compact {
        return (page.cell_height, page.gap_y);
    }
    let mut cell_height = page.cell_width.min(page.cell_height).max(1);
    let mut gap = page.gap_x.min(page.gap_y.max(0)).max(8);
    let rows = page.rows.max(1);
    let available = (page.work_area.bottom - page.work_area.top - page.margin_y * 2).max(rows);
    let max_pitch = (available / rows).max(1);
    if cell_height + gap > max_pitch {
        gap = gap.min(max_pitch / 4);
        cell_height = (max_pitch - gap).max(1);
    }
    (cell_height, gap)
}

/// Offset in pixels of a desktop-item grid axis index.
#[must_use]
pub fn get_item_grid_axis_offset(
    page: &GridPage,
    index: i32,
    horizontal: bool,
    compact: bool,
) -> i32 {
    if horizontal || !compact {
        return get_grid_axis_offset(page, index, horizontal);
    }
    let (cell_height, gap) = item_grid_metrics(page, true);
    index.max(0) * (cell_height + gap)
}

/// Desktop item bounds, optionally using the compact icon-only row grid.
#[must_use]
pub fn get_item_grid_rect(
    pages: &[GridPage],
    cell: &GridCell,
    span: GridSpan,
    compact: bool,
) -> RECT {
    let Some(page) = find_grid_page(pages, &cell.page_id) else {
        return RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
    };
    let col = cell.column.clamp(0, (page.columns - 1).max(0));
    let row = cell.row.clamp(0, (page.rows - 1).max(0));
    let sc = span.columns.clamp(1, (page.columns - col).max(1));
    let sr = span.rows.clamp(1, (page.rows - row).max(1));
    let (cell_height, _) = item_grid_metrics(page, compact);
    let x = page.work_area.left + page.margin_x + get_grid_axis_offset(page, col, true);
    let y =
        page.work_area.top + page.margin_y + get_item_grid_axis_offset(page, row, false, compact);
    let r = page.work_area.left
        + page.margin_x
        + get_grid_axis_offset(page, col + sc - 1, true)
        + page.cell_width;
    let b = page.work_area.top
        + page.margin_y
        + get_item_grid_axis_offset(page, row + sr - 1, false, compact)
        + cell_height;
    RECT {
        left: x,
        top: y,
        right: r,
        bottom: b,
    }
}

pub fn slot_from_cell(pages: &[GridPage], cell: &GridCell) -> i32 {
    let rows = find_grid_page(pages, &cell.page_id).map_or(1, |page| page.rows);
    cell.column.max(0) * rows.max(1) + cell.row.max(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> GridPage {
        GridPage {
            id: "p1".to_string(),
            work_area: RECT {
                left: 0,
                top: 0,
                right: 1000,
                bottom: 800,
            },
            columns: 4,
            rows: 3,
            cell_width: 100,
            cell_height: 80,
            margin_x: 50,
            margin_y: 40,
            ..GridPage::new()
        }
    }

    fn cell(column: i32, row: i32) -> GridCell {
        GridCell {
            page_id: "p1".to_string(),
            column,
            row,
        }
    }

    #[test]
    fn area_fits_page() {
        let page = page();
        assert!(grid_area_fits_page(
            &page,
            &cell(0, 0),
            GridSpan {
                columns: 4,
                rows: 3
            }
        ));
        assert!(!grid_area_fits_page(
            &page,
            &cell(3, 0),
            GridSpan {
                columns: 2,
                rows: 1
            }
        ));
        assert!(!grid_area_fits_page(
            &page,
            &cell(-1, 0),
            GridSpan {
                columns: 1,
                rows: 1
            }
        ));
        let mut wrong = cell(0, 0);
        wrong.page_id = "other".to_string();
        assert!(!grid_area_fits_page(&page, &wrong, GridSpan::default()));
    }

    #[test]
    fn axis_offsets_distribute_gaps() {
        let page = page();
        // horizontal extent 1000, margin 100, 4*100=400 -> gapSpace 500, gapCount 3
        assert_eq!(get_grid_axis_offset(&page, 0, true), 0);
        assert_eq!(get_grid_axis_offset(&page, 1, true), 100 + (500 + 1) / 3);
        assert_eq!(get_grid_axis_offset(&page, 2, true), 200 + (1000 + 1) / 3);
        assert_eq!(get_grid_axis_offset(&page, 3, true), 300 + (1500 + 1) / 3);
        // vertical extent 800, margin 80, 3*80=240 -> gapSpace 480, gapCount 2
        assert_eq!(get_grid_axis_offset(&page, 1, false), 80 + 240);
        assert_eq!(get_grid_axis_offset(&page, 2, false), 160 + 480);
        let mut single = page.clone();
        single.columns = 1;
        assert_eq!(get_grid_axis_offset(&single, 2, true), 200);
    }

    #[test]
    fn rects_and_slot_indices() {
        let page = page();
        let pages = vec![page];
        let rect = get_grid_rect(
            &pages,
            &cell(1, 1),
            GridSpan {
                columns: 2,
                rows: 2,
            },
        );
        // col offsets: 0, 267, 533, 800; row offsets: 0, 320, 640
        assert_eq!(
            rect,
            RECT {
                left: 50 + 267,
                top: 40 + 320,
                right: 50 + 533 + 100,
                bottom: 40 + 640 + 80
            }
        );
        let clamped = get_grid_rect(
            &pages,
            &cell(9, 9),
            GridSpan {
                columns: 5,
                rows: 5,
            },
        );
        assert_eq!(
            clamped,
            RECT {
                left: 50 + 800,
                top: 40 + 640,
                right: 50 + 800 + 100,
                bottom: 40 + 640 + 80
            }
        );
        assert_eq!(slot_from_cell(&pages, &cell(2, 1)), 7);
        let mut missing = cell(1, 2);
        missing.page_id = "x".to_string();
        assert_eq!(slot_from_cell(&pages, &missing), 3);
        assert_eq!(
            get_grid_rect(&pages, &missing, GridSpan::default()).right,
            0
        );
    }

    #[test]
    fn compact_item_grid_tightens_only_the_vertical_axis() {
        let page = page();
        let pages = vec![page.clone()];
        let cell = cell(1, 1);
        let span = GridSpan {
            columns: 1,
            rows: 1,
        };
        let normal = get_grid_rect(&pages, &cell, span);
        let compact = get_item_grid_rect(&pages, &cell, span, true);
        // Horizontal placement never changes.
        assert_eq!(compact.left, normal.left);
        assert_eq!(compact.right, normal.right);
        // The 100×80 cell becomes an 80px icon row with an 8px minimum gap.
        assert_eq!(item_grid_metrics(&page, true), (80, 8));
        assert_eq!(compact.top, 40 + 88);
        assert_eq!(compact.bottom, compact.top + 80);
        assert!(compact.top < normal.top);
        let multi = get_item_grid_rect(
            &pages,
            &cell,
            GridSpan {
                columns: 1,
                rows: 2,
            },
            true,
        );
        assert_eq!(multi.bottom, compact.top + 80 * 2 + 8);
    }
}
