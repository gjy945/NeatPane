//! Port of the legacy `src/app/app_grid_drag.cpp` grid-geometry half.
//!
//! Monitor work-area rebuild, page dimensions and icon spacing. The drag
//! planning half is ported alongside the drag session modules.

use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::EnumDisplayMonitors;

use crate::app::desktop_app::DesktopApp;
use crate::constants::{
    CELL_WIDTH, GAP_PERCENT_X, GAP_PERCENT_Y, GRID_MARGIN_X, GRID_MARGIN_Y, MIN_CELL_HEIGHT,
};
use crate::types::{GridPage, MonitorEnumContext};

impl DesktopApp {
    /// Legacy `UpdateLayoutWorkArea`.
    pub(crate) fn update_layout_work_area(&mut self, preserve_active_dimensions: bool) {
        self.layout_work_area = RECT {
            left: 0,
            top: 0,
            right: self.virtual_width,
            bottom: self.virtual_height,
        };
        // Preserve the active page dimensions before rebuilding monitor
        // geometry. DPI, resolution and work-area changes may resize cells, but
        // must not replace an already established row/column count.
        if preserve_active_dimensions {
            for page in &self.grid_pages {
                if page.id.is_empty() {
                    continue;
                }
                self.saved_page_columns
                    .insert(page.id.clone(), page.columns.max(1));
                self.saved_page_rows
                    .insert(page.id.clone(), page.rows.max(1));
            }
        }

        // The pages below are rebuilt from `MONITORINFO::rcWork`, so their work
        // areas no longer contain our previous Dock reservation. Discard the old
        // rectangles before the reservation is applied again.
        self.dock_areas.clear();
        self.grid_pages.clear();

        let mut context = MonitorEnumContext {
            virtual_left: self.virtual_left,
            virtual_top: self.virtual_top,
            pages: Vec::new(),
        };
        // SAFETY: the callback only mutates `context`, which outlives the call.
        unsafe {
            let _ = EnumDisplayMonitors(
                None,
                None,
                Some(crate::utils::enum_grid_page_monitor_proc),
                LPARAM((&mut context as *mut MonitorEnumContext).cast::<core::ffi::c_void>() as isize),
            );
        }
        self.grid_pages = context.pages;

        if self.grid_pages.is_empty() {
            let mut fallback = GridPage::new();
            fallback.id = "Primary".to_owned();
            fallback.monitor_id = fallback.id.clone();
            fallback.is_primary = true;
            fallback.bounds = self.layout_work_area;
            fallback.work_area = self.layout_work_area;
            self.grid_pages.push(fallback);
        }

        self.primary_monitor_id.clear();
        for page in &self.grid_pages {
            if page.is_primary {
                self.primary_monitor_id = page.monitor_id.clone();
                break;
            }
        }
        if self.primary_monitor_id.is_empty() {
            if let Some(first) = self.grid_pages.first() {
                self.primary_monitor_id = first.monitor_id.clone();
            }
        }

        self.grid_pages.sort_by_key(|page| page.bounds.left);

        for page in &mut self.grid_pages {
            page.work_area.left = page.work_area.left.clamp(0, self.virtual_width);
            page.work_area.top = page.work_area.top.clamp(0, self.virtual_height);
            page.work_area.right = page
                .work_area
                .right
                .clamp(page.work_area.left, self.virtual_width);
            page.work_area.bottom = page
                .work_area
                .bottom
                .clamp(page.work_area.top, self.virtual_height);
            Self::configure_grid_page(page);
            Self::apply_icon_spacing_to_page(page, self.icon_spacing_scale);
        }

        self.apply_page_mapping();
        self.apply_dock_work_area_reservation();
    }

    /// Legacy `ConfigureGridPage`.
    pub(crate) fn configure_grid_page(page: &mut GridPage) {
        let margin_x = GRID_MARGIN_X;
        let margin_y = GRID_MARGIN_Y;
        // The work area is already in physical pixels. Default rows and columns
        // are derived from the physical screen area only, so changing Windows
        // DPI does not change the page grid.
        let cell_width = CELL_WIDTH;
        let cell_height = MIN_CELL_HEIGHT;
        let width = (page.work_area.right - page.work_area.left).max(1);
        let height = (page.work_area.bottom - page.work_area.top).max(1);
        let usable_width = (width - margin_x * 2).max(1);
        let usable_height = (height - margin_y * 2).max(1);
        page.columns = (usable_width / cell_width).max(4);
        page.rows = (usable_height / cell_height).max(3);
    }

    /// Legacy `ApplySavedGridDimensions`.
    pub(crate) fn apply_saved_grid_dimensions(&mut self) {
        let scale = self.icon_spacing_scale;
        for page in &mut self.grid_pages {
            let columns = self.saved_page_columns.get(&page.id).copied();
            let rows = self.saved_page_rows.get(&page.id).copied();
            if let (Some(columns), Some(rows)) = (columns, rows) {
                if columns >= 1 && rows >= 1 {
                    page.columns = columns;
                    page.rows = rows;
                    Self::apply_icon_spacing_to_page(page, scale);
                }
            }
        }
    }

    /// Legacy `ApplyIconSpacingToPage`.
    pub(crate) fn apply_icon_spacing_to_page(page: &mut GridPage, icon_spacing_scale: f32) {
        page.columns = page.columns.max(1);
        page.rows = page.rows.max(1);

        let page_width = (page.work_area.right - page.work_area.left).max(1);
        let page_height = (page.work_area.bottom - page.work_area.top).max(1);

        let page_cell_scale = (page_width as f32 / (page.columns * CELL_WIDTH) as f32)
            .min(page_height as f32 / (page.rows * MIN_CELL_HEIGHT) as f32)
            .max(0.1);
        let base_margin_x = ((GRID_MARGIN_X as f32 * page_cell_scale).round() as i32).max(1);
        let base_margin_y = ((GRID_MARGIN_Y as f32 * page_cell_scale).round() as i32).max(1);

        let calculate_axis = |extent: i32,
                              count: i32,
                              base_margin: i32,
                              gap_percent: f32,
                              margin: &mut i32,
                              cell_size: &mut i32,
                              gap: &mut i32| {
            let inner_extent = (extent - base_margin * 2).max(count);
            if count <= 1 {
                *margin = base_margin;
                *cell_size = inner_extent.max(1);
                *gap = 0;
                return;
            }

            let pitch = inner_extent as f32 / count as f32;
            let max_gap = ((inner_extent - count) / count).max(0);
            let target_gap = ((pitch * gap_percent * icon_spacing_scale).round() as i32)
                .clamp(0, max_gap);

            // Half an internal gap is retained at each page edge. The remaining
            // area is divided without ever changing the requested count.
            *margin = base_margin + target_gap / 2;
            let usable_extent = (extent - *margin * 2).max(count);
            *cell_size = ((usable_extent - target_gap * (count - 1)) / count).max(1);
            let remaining_gap_space = (usable_extent - count * *cell_size).max(0);
            *gap = (remaining_gap_space + (count - 1) / 2) / (count - 1);
        };

        calculate_axis(
            page_width,
            page.columns,
            base_margin_x,
            GAP_PERCENT_X,
            &mut page.margin_x,
            &mut page.cell_width,
            &mut page.gap_x,
        );
        calculate_axis(
            page_height,
            page.rows,
            base_margin_y,
            GAP_PERCENT_Y,
            &mut page.margin_y,
            &mut page.cell_height,
            &mut page.gap_y,
        );
    }
}
