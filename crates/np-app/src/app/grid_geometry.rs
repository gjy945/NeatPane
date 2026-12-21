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
    let x = page.work_area.left + page.margin_x + get_grid_axis_offset(page, col, true);
    let y = page.work_area.top + page.margin_y + get_grid_axis_offset(page, row, false);
    let r = page.work_area.left
        + page.margin_x
        + get_grid_axis_offset(page, col + sc - 1, true)
        + page.cell_width;
    let b = page.work_area.top
        + page.margin_y
        + get_grid_axis_offset(page, row + sr - 1, false)
        + page.cell_height;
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
}
