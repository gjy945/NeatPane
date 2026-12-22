//! Port of the legacy `src/app/app_grid_drag.cpp` grid-geometry half.
//!
//! Monitor work-area rebuild, page dimensions and icon spacing. Drag planning
//! is implemented alongside the drag session modules.

use windows::Win32::Foundation::{LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::EnumDisplayMonitors;

use crate::app::desktop_app::DesktopApp;
use crate::app::grid_geometry::find_grid_page;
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
                LPARAM(
                    (&mut context as *mut MonitorEnumContext).cast::<core::ffi::c_void>() as isize,
                ),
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
            let target_gap =
                ((pitch * gap_percent * icon_spacing_scale).round() as i32).clamp(0, max_gap);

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

/// One planned item move inside [`DesktopApp::build_selected_move`].
#[derive(Debug, Clone)]
struct PendingGridMove {
    index: usize,
    cell: crate::types::GridCell,
}

impl DesktopApp {
    /// Legacy `GridPageFromPoint`.
    #[must_use]
    pub(crate) fn grid_page_from_point(&self, point: POINT) -> Option<&GridPage> {
        let found = self.grid_pages.iter().find(|page| {
            let in_bounds = point.x >= page.bounds.left
                && point.x < page.bounds.right
                && point.y >= page.bounds.top
                && point.y < page.bounds.bottom;
            let in_work_area = point.x >= page.work_area.left
                && point.x < page.work_area.right
                && point.y >= page.work_area.top
                && point.y < page.work_area.bottom;
            in_bounds || in_work_area
        });
        found.or_else(|| self.get_first_page_grid_page())
    }

    /// Legacy `GetGridAxisIndexFromPoint`.
    #[must_use]
    pub(crate) fn get_grid_axis_index_from_point(
        page: &GridPage,
        coordinate: i32,
        horizontal: bool,
    ) -> i32 {
        let count = if horizontal { page.columns } else { page.rows };
        if count <= 1 {
            return 0;
        }
        let mut best_index = 0;
        let mut best_distance = i32::MAX;
        for index in 0..count {
            let origin = if horizontal {
                page.work_area.left + page.margin_x
            } else {
                page.work_area.top + page.margin_y
            };
            let left =
                origin + crate::app::grid_geometry::get_grid_axis_offset(page, index, horizontal);
            let center = left
                + if horizontal {
                    page.cell_width
                } else {
                    page.cell_height
                } / 2;
            let distance = (coordinate - center).abs();
            if distance < best_distance {
                best_distance = distance;
                best_index = index;
            }
        }
        best_index
    }

    /// Whether desktop items currently use the compact icon-only row grid.
    #[must_use]
    pub(crate) fn compact_item_grid_active(&self) -> bool {
        !self.get_resolved_personalization().show_icon_titles
    }

    /// Whether the active drag targets the widget grid rather than desktop icons.
    fn drag_uses_widget_grid(&self) -> bool {
        if matches!(
            self.widget_action,
            crate::app::desktop_app::WidgetAction::Move
                | crate::app::desktop_app::WidgetAction::Resize
        ) && self.mouse_down_widget_index < self.widgets.len()
        {
            return true;
        }
        if self.drag_session.is_active() {
            let source = self.drag_session.source_list();
            if source.has_widgets
                || source.has_collection_group_entries
                || source.has_file_group_entries
            {
                return true;
            }
        }
        false
    }

    /// Legacy `CellFromPoint`.
    #[must_use]
    pub(crate) fn cell_from_point(&self, point: POINT) -> crate::types::GridCell {
        self.cell_from_point_with_item_grid(point, false)
    }

    /// Cell from point using the desktop-item grid (compact when names are hidden).
    #[must_use]
    pub(crate) fn item_cell_from_point(&self, point: POINT) -> crate::types::GridCell {
        self.cell_from_point_with_item_grid(point, self.compact_item_grid_active())
    }

    fn cell_from_point_with_item_grid(
        &self,
        point: POINT,
        compact_items: bool,
    ) -> crate::types::GridCell {
        let mut cell = crate::types::GridCell::default();
        let Some(page) = self.grid_page_from_point(point) else {
            return cell;
        };
        cell.page_id = page.id.clone();
        cell.column = Self::get_grid_axis_index_from_point(page, point.x, true);
        cell.row = Self::item_row_index_from_point(page, point.y, compact_items, 1.0);
        cell
    }

    fn item_row_index_from_point(
        page: &GridPage,
        coordinate: i32,
        compact: bool,
        gap_scale: f32,
    ) -> i32 {
        if !compact {
            return Self::get_grid_axis_index_from_point(page, coordinate, false);
        }
        let count = page.rows.max(1);
        if count <= 1 {
            return 0;
        }
        let (cell_height, _) =
            crate::app::grid_geometry::item_grid_metrics_scaled(page, true, gap_scale);
        let origin = page.work_area.top + page.margin_y;
        for index in 0..count {
            let top = origin
                + crate::app::grid_geometry::get_item_grid_axis_offset_scaled(
                    page, index, false, true, gap_scale,
                );
            if coordinate < top + cell_height {
                return index;
            }
        }
        count - 1
    }

    /// Legacy `CellFromPointForDrag`.
    #[must_use]
    pub(crate) fn cell_from_point_for_drag(&self, point: POINT) -> crate::types::GridCell {
        let mut cell = crate::types::GridCell::default();
        let Some(page) = self.grid_page_from_point(point) else {
            return cell;
        };
        let compact_items = self.compact_item_grid_active() && !self.drag_uses_widget_grid();
        cell.page_id = page.id.clone();
        let axis_index_for_drag = |horizontal: bool| -> i32 {
            if !horizontal && compact_items {
                return Self::item_row_index_from_point(page, point.y, true, 1.0);
            }
            let count = if horizontal { page.columns } else { page.rows };
            let coordinate = if horizontal { point.x } else { point.y };
            let margin = if horizontal {
                page.margin_x
            } else {
                page.margin_y
            };
            let cell_size = if horizontal {
                page.cell_width
            } else {
                page.cell_height
            };
            let origin = if horizontal {
                page.work_area.left + margin
            } else {
                page.work_area.top + margin
            };
            for index in 0..count {
                let cell_left = origin
                    + crate::app::grid_geometry::get_grid_axis_offset(page, index, horizontal);
                let cell_right = cell_left + cell_size;
                if coordinate < cell_right {
                    return index;
                }
            }
            count - 1
        };
        cell.column = axis_index_for_drag(true);
        cell.row = axis_index_for_drag(false);
        cell
    }

    /// Legacy `IsGridAreaOccupiedByUnselected`.
    #[must_use]
    pub(crate) fn is_grid_area_occupied_by_unselected(
        &self,
        cell: &crate::types::GridCell,
        span: crate::types::GridSpan,
    ) -> bool {
        let overlaps = |other: &crate::types::GridCell, other_span: crate::types::GridSpan| {
            let right1 = cell.column + span.columns.max(1);
            let bottom1 = cell.row + span.rows.max(1);
            let right2 = other.column + other_span.columns.max(1);
            let bottom2 = other.row + other_span.rows.max(1);
            cell.column < right2
                && right1 > other.column
                && cell.row < bottom2
                && bottom1 > other.row
        };
        for item in &self.items {
            if item.selected || item.name.is_empty() {
                continue;
            }
            if self.is_item_in_any_widget(item) {
                continue;
            }
            if item.grid_cell.page_id != cell.page_id {
                continue;
            }
            if overlaps(&item.grid_cell, item.grid_span) {
                return true;
            }
        }
        for widget in &self.widgets {
            if !crate::widgets::collection_group_rules::should_occupy_desktop_grid(
                self.is_grouped_widget(widget),
            ) {
                continue;
            }
            if widget.grid_cell.page_id != cell.page_id {
                continue;
            }
            if overlaps(&widget.grid_cell, widget.grid_span) {
                return true;
            }
        }
        false
    }

    /// Legacy `IsGridAreaValid`.
    #[must_use]
    pub(crate) fn is_grid_area_valid(
        cell: &crate::types::GridCell,
        span: crate::types::GridSpan,
    ) -> bool {
        span.columns >= 1 && span.rows >= 1 && cell.column >= 0 && cell.row >= 0
    }

    /// Legacy `BuildSelectedMove`.
    #[must_use]
    pub(crate) fn build_selected_move(
        &self,
        mut target_cell: crate::types::GridCell,
    ) -> Vec<(usize, crate::types::GridCell)> {
        let mut selected_indexes = Vec::new();
        let mut min_column = i32::MAX;
        let mut min_row = i32::MAX;
        let mut max_column = 0;
        let mut max_row = 0;
        for (index, item) in self.items.iter().enumerate() {
            if item.selected {
                selected_indexes.push(index);
                min_column = min_column.min(item.grid_cell.column);
                min_row = min_row.min(item.grid_cell.row);
                max_column = max_column.max(item.grid_cell.column + item.grid_span.columns.max(1));
                max_row = max_row.max(item.grid_cell.row + item.grid_span.rows.max(1));
            }
        }
        if selected_indexes.is_empty() {
            return Vec::new();
        }
        let Some(page) = find_grid_page(&self.grid_pages, &target_cell.page_id) else {
            return Vec::new();
        };
        let group_columns = (max_column - min_column).max(1);
        let group_rows = (max_row - min_row).max(1);
        let stacked = group_columns == 1 && group_rows == 1 && selected_indexes.len() > 1;
        let spread_columns = if stacked {
            (selected_indexes.len() as i32).min(page.columns)
        } else {
            group_columns
        };
        target_cell.column = target_cell
            .column
            .clamp(0, (page.columns - spread_columns).max(0));
        target_cell.row = target_cell.row.clamp(0, (page.rows - group_rows).max(0));

        let mut sequence_index = 0;
        let mut used_slots: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut moves = Vec::new();
        for item_index in selected_indexes {
            let mut moved_cell = target_cell.clone();
            if stacked {
                for _attempt in 0..(page.columns * page.rows) {
                    let column = sequence_index / page.rows;
                    let row = sequence_index % page.rows;
                    let mut probe = target_cell.clone();
                    probe.column += column;
                    probe.row += row;
                    sequence_index += 1;
                    let slot_key = format!(
                        "{}:{}",
                        probe.page_id,
                        crate::app::grid_geometry::slot_from_cell(&self.grid_pages, &probe)
                    );
                    if probe.column < page.columns
                        && probe.row < page.rows
                        && !used_slots.contains(&slot_key)
                        && !self.is_grid_area_occupied_by_unselected(
                            &probe,
                            self.items[item_index].grid_span,
                        )
                    {
                        moved_cell = probe.clone();
                        used_slots.insert(slot_key);
                        break;
                    }
                }
            } else {
                moved_cell.column += self.items[item_index].grid_cell.column - min_column;
                moved_cell.row += self.items[item_index].grid_cell.row - min_row;
            }

            if !Self::is_grid_area_valid(&moved_cell, self.items[item_index].grid_span)
                || self.is_grid_area_occupied_by_unselected(
                    &moved_cell,
                    self.items[item_index].grid_span,
                )
            {
                moves.clear();
                return moves;
            }
            moves.push((item_index, moved_cell));
        }
        moves
    }

    /// Legacy `FindBestDropCell`.
    #[must_use]
    pub(crate) fn find_best_drop_cell(
        &self,
        target_cell: crate::types::GridCell,
    ) -> crate::types::GridCell {
        if !self.build_selected_move(target_cell.clone()).is_empty() {
            return target_cell;
        }
        let Some(page) = find_grid_page(&self.grid_pages, &target_cell.page_id) else {
            return target_cell;
        };
        let max_column = page.columns - 1;
        let max_row = page.rows - 1;

        let current = self.drag_session.current_point();
        let mouse_down = self.drag_session.mouse_down_point();
        let dx = current.x - mouse_down.x;
        let dy = current.y - mouse_down.y;
        let mut primary_column: i32 = 0;
        let mut primary_row: i32 = 0;
        if dx.abs() >= dy.abs() {
            primary_column = if dx >= 0 { 1 } else { -1 };
        } else {
            primary_row = if dy >= 0 { 1 } else { -1 };
        }
        if primary_column == 0 && primary_row == 0 {
            primary_column = 1;
        }

        let probe_cell = |column: i32, row: i32| -> Option<crate::types::GridCell> {
            if column < 0 || column > max_column || row < 0 || row > max_row {
                return None;
            }
            let mut probe = target_cell.clone();
            probe.column += column;
            probe.row += row;
            if !self.build_selected_move(probe.clone()).is_empty() {
                Some(probe)
            } else {
                None
            }
        };

        for distance in 1..=8 {
            let column = target_cell.column + primary_column * distance;
            let row = target_cell.row + primary_row * distance;
            if column < 0 || column > max_column || row < 0 || row > max_row {
                break;
            }
            if let Some(cell) = probe_cell(primary_column * distance, primary_row * distance) {
                return cell;
            }
        }
        for distance in 1..=8 {
            let column = -primary_column * distance;
            let row = -primary_row * distance;
            if target_cell.column + column < 0
                || target_cell.column + column > max_column
                || target_cell.row + row < 0
                || target_cell.row + row > max_row
            {
                break;
            }
            if let Some(cell) = probe_cell(column, row) {
                return cell;
            }
        }
        for distance in 1..=6i32 {
            for dc in -distance..=distance {
                for dr in -distance..=distance {
                    if dc.abs() != distance && dr.abs() != distance {
                        continue;
                    }
                    if let Some(cell) = probe_cell(dc, dr) {
                        return cell;
                    }
                }
            }
        }
        target_cell
    }

    /// Legacy `MoveSelectedItemsToCell`.
    pub(crate) fn move_selected_items_to_cell(&mut self, target_cell: crate::types::GridCell) {
        let moves = self.build_selected_move(target_cell);
        if moves.is_empty() {
            return;
        }
        for (index, cell) in moves {
            self.items[index].slot =
                crate::app::grid_geometry::slot_from_cell(&self.grid_pages, &cell);
            self.items[index].grid_cell = cell;
        }
        self.layout_items();
        self.save_layout_slots();
    }

    /// Legacy `UpdateDragGroupOrigin`.
    pub(crate) fn update_drag_group_origin(&mut self) {
        let mut min_column = i32::MAX;
        let mut min_row = i32::MAX;
        let mut anchor_page_id = String::new();
        for item in &self.items {
            if item.selected {
                if anchor_page_id.is_empty() {
                    anchor_page_id = item.grid_cell.page_id.clone();
                }
                min_column = min_column.min(item.grid_cell.column);
                min_row = min_row.min(item.grid_cell.row);
            }
        }
        let group_origin = crate::types::GridCell {
            page_id: if anchor_page_id.is_empty() {
                self.get_first_page_grid_page()
                    .map(|page| page.id.clone())
                    .unwrap_or_default()
            } else {
                anchor_page_id
            },
            column: if min_column != i32::MAX {
                min_column
            } else {
                0
            },
            row: if min_row != i32::MAX { min_row } else { 0 },
        };
        let group_rect = crate::app::grid_geometry::get_item_grid_rect_scaled(
            &self.grid_pages,
            &group_origin,
            crate::types::GridSpan::default(),
            self.compact_item_grid_active(),
            1.0,
        );
        self.drag_group_origin_x = group_rect.left;
        self.drag_group_origin_y = group_rect.top;
    }

    /// Legacy `MigrateSelectedItemsToLastMonitorPage`.
    pub(crate) fn migrate_selected_items_to_last_monitor_page(&mut self) {
        if self.grid_pages.is_empty() || self.last_monitor_page_id.is_empty() {
            return;
        }
        let target_page_id = self.last_monitor_page_id.clone();
        let Some(target_page) = find_grid_page(&self.grid_pages, &target_page_id) else {
            return;
        };
        let target_page = target_page.clone();

        let mut used_slots = std::collections::HashSet::new();
        for item in &self.items {
            if item.selected || item.name.is_empty() {
                continue;
            }
            if item.grid_cell.page_id == target_page_id {
                crate::app::app_desktop_reload::mark_grid_area(
                    &mut used_slots,
                    &item.grid_cell,
                    item.grid_span,
                );
            }
        }
        for widget in &self.widgets {
            if !self.is_grouped_widget(widget) {
                crate::app::app_desktop_reload::mark_grid_area(
                    &mut used_slots,
                    &widget.grid_cell,
                    widget.grid_span,
                );
            }
        }

        for item in &mut self.items {
            if !item.selected || item.grid_cell.page_id == target_page_id {
                continue;
            }
            let new_cell = crate::types::GridCell {
                page_id: target_page_id.clone(),
                column: item.grid_cell.column.min((target_page.columns - 1).max(0)),
                row: item.grid_cell.row.min((target_page.rows - 1).max(0)),
            };

            let mut span = item.grid_span;
            span.columns = span.columns.clamp(1, target_page.columns.max(1));
            span.rows = span.rows.clamp(1, target_page.rows.max(1));

            if !crate::app::app_desktop_reload::are_grid_slots_marked(&used_slots, &new_cell, span)
            {
                crate::app::app_desktop_reload::mark_grid_area(&mut used_slots, &new_cell, span);
                item.grid_cell = new_cell;
                item.grid_span = span;
                continue;
            }

            for row in 0..target_page.rows {
                let mut found = false;
                for column in 0..target_page.columns {
                    let try_cell = crate::types::GridCell {
                        page_id: target_page_id.clone(),
                        column,
                        row,
                    };
                    if !crate::app::app_desktop_reload::are_grid_slots_marked(
                        &used_slots,
                        &try_cell,
                        span,
                    ) {
                        crate::app::app_desktop_reload::mark_grid_area(
                            &mut used_slots,
                            &try_cell,
                            span,
                        );
                        item.grid_cell = try_cell;
                        item.grid_span = span;
                        found = true;
                        break;
                    }
                }
                if found {
                    break;
                }
            }
        }
    }
}
