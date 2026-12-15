//! Port of the legacy `src/app/app_page_grid.cpp` page-mapping half.
//!
//! Page identity generation, monitor mapping and empty-page pruning.

use std::collections::HashSet;

use windows::Win32::Foundation::POINT;

use crate::app::desktop_app::DesktopApp;
use crate::app::grid_geometry::find_grid_page;
use crate::types::{DesktopWidget, GridCell, GridPage, GridSpan};
use crate::widgets::collection_group_rules::should_occupy_desktop_grid;

impl DesktopApp {
    /// Legacy `FirstMonitorOrderIndex`.
    #[must_use]
    pub(crate) fn first_monitor_order_index(&self) -> usize {
        if self.grid_pages.is_empty() {
            return 0;
        }
        for (index, page) in self.grid_pages.iter().enumerate() {
            if !self.primary_monitor_id.is_empty() && page.monitor_id == self.primary_monitor_id {
                return index;
            }
        }
        for (index, page) in self.grid_pages.iter().enumerate() {
            if page.is_primary {
                return index;
            }
        }
        0
    }

    /// Legacy `BuildMonitorRenderOrder`.
    #[must_use]
    pub(crate) fn build_monitor_render_order(&self) -> Vec<usize> {
        let mut order = Vec::new();
        if self.grid_pages.is_empty() {
            return order;
        }
        let count = self.grid_pages.len();
        let mut sorted: Vec<usize> = (0..count).collect();
        sorted.sort_by(|&a, &b| {
            self.grid_pages[a]
                .bounds
                .left
                .cmp(&self.grid_pages[b].bounds.left)
        });

        let find_by_id = |id: &str| -> Option<usize> {
            if id.is_empty() {
                return None;
            }
            sorted
                .iter()
                .position(|&k| self.grid_pages[k].monitor_id == id)
        };

        let mut first_index = find_by_id(&self.first_page_monitor_id);
        let mut last_index = find_by_id(&self.last_page_monitor_id);
        if first_index.is_some() && first_index == last_index {
            last_index = None;
        }

        if count == 1 {
            order.push(sorted[0]);
            return order;
        }

        let primary_position = self.first_monitor_order_index();
        let rightmost_position = sorted.len() - 1;

        let resolve_fallback = |prefer: usize, avoid: Option<usize>| -> usize {
            if Some(prefer) != avoid {
                return prefer;
            }
            let mut distance = 1;
            while distance < sorted.len() {
                if prefer >= distance && Some(prefer - distance) != avoid {
                    return prefer - distance;
                }
                let right = prefer + distance;
                if right < sorted.len() && Some(right) != avoid {
                    return right;
                }
                distance += 1;
            }
            avoid.unwrap_or(prefer)
        };

        match (first_index, last_index) {
            (Some(_), Some(_)) => {}
            (Some(first), None) => {
                last_index = Some(resolve_fallback(rightmost_position, Some(first)));
            }
            (None, Some(last)) => {
                first_index = Some(resolve_fallback(primary_position, Some(last)));
            }
            (None, None) => {
                first_index = Some(resolve_fallback(primary_position, None));
                last_index = Some(resolve_fallback(rightmost_position, first_index));
            }
        }

        let first = first_index.unwrap_or(0);
        let last = last_index.unwrap_or(first);
        order.push(sorted[first]);
        if first != last {
            for (position, &page_index) in sorted.iter().enumerate() {
                if position != first && position != last {
                    order.push(page_index);
                }
            }
            order.push(sorted[last]);
        } else {
            for (position, &page_index) in sorted.iter().enumerate() {
                if position != first {
                    order.push(page_index);
                }
            }
        }
        order
    }

    /// Legacy `PageHasContent`.
    #[must_use]
    pub(crate) fn page_has_content(&self, page_id: &str) -> bool {
        if page_id.is_empty() || page_id == crate::constants::DOCK_PAGE_ID {
            return false;
        }
        for item in &self.items {
            if !item.name.is_empty() && item.grid_cell.page_id == page_id {
                return true;
            }
        }
        for widget in &self.widgets {
            if !self.is_grouped_widget(widget) && widget.grid_cell.page_id == page_id {
                return true;
            }
        }
        false
    }

    /// Legacy `GeneratePageId`.
    #[must_use]
    pub(crate) fn generate_page_id(&self) -> String {
        let mut max_number = 0;
        for id in &self.saved_page_ids {
            if let Some(rest) = id.strip_prefix("__page:") {
                if let Ok(value) = rest.parse::<u32>() {
                    max_number = max_number.max(value);
                }
            }
        }
        format!("__page:{}", max_number + 1)
    }

    /// Legacy `PruneEmptyOverflowPages`.
    pub(crate) fn prune_empty_overflow_pages(&mut self) {
        let page_count = self.grid_pages.len();
        if page_count == 0 || self.saved_page_ids.is_empty() {
            return;
        }

        let total = self.saved_page_ids.len();
        let mut has_non_empty_after = vec![false; total];
        {
            let mut seen = false;
            for index in (0..total).rev() {
                has_non_empty_after[index] = seen;
                if self.page_has_content(&self.saved_page_ids[index]) {
                    seen = true;
                }
            }
        }

        let mut keep = Vec::new();
        for index in 0..total {
            let is_slot_page = page_count >= 2 && index < page_count - 1;
            let is_last_default = index == page_count - 1;
            let is_empty = !self.page_has_content(&self.saved_page_ids[index]);
            if is_slot_page || !is_empty || (is_last_default && !has_non_empty_after[index]) {
                keep.push(self.saved_page_ids[index].clone());
            } else {
                self.saved_page_columns.remove(&self.saved_page_ids[index]);
                self.saved_page_rows.remove(&self.saved_page_ids[index]);
            }
        }
        self.saved_page_ids = keep;
    }

    /// Legacy `PadPagesToMonitorCount`.
    pub(crate) fn pad_pages_to_monitor_count(&mut self) {
        let target = self.grid_pages.len();
        if target == 0 {
            return;
        }
        let monitor_order = self.build_monitor_render_order();
        while self.saved_page_ids.len() < target {
            let new_id = self.generate_page_id();
            let reference_index = self.saved_page_ids.len();
            let reference = if reference_index < monitor_order.len()
                && monitor_order[reference_index] < self.grid_pages.len()
            {
                Some(&self.grid_pages[monitor_order[reference_index]])
            } else {
                self.get_first_page_grid_page()
            };
            let Some(reference) = reference else {
                return;
            };
            let columns = reference.columns.max(1);
            let rows = reference.rows.max(1);
            self.saved_page_ids.push(new_id.clone());
            self.saved_page_columns.insert(new_id.clone(), columns);
            self.saved_page_rows.insert(new_id, rows);
        }
    }

    /// Legacy `CompactPageIds`.
    pub(crate) fn compact_page_ids(&mut self) {
        let mut needed = false;
        for (index, id) in self.saved_page_ids.iter().enumerate() {
            if *id != format!("__page:{}", index + 1) {
                needed = true;
                break;
            }
        }
        if needed {
            self.normalize_page_ids();
        }
    }

    /// Legacy `MapPagesToMonitors`.
    pub(crate) fn map_pages_to_monitors(&mut self) {
        let _old_last_page_id = self.last_monitor_page_id.clone();
        self.last_monitor_page_id.clear();
        if self.grid_pages.is_empty() {
            return;
        }
        let max_offset = self.max_page_offset();
        self.page_offset = self.page_offset.clamp(0, max_offset);
        let monitor_order = self.build_monitor_render_order();
        let monitor_count = monitor_order.len();
        for (position, &page_index) in monitor_order.iter().enumerate() {
            let is_last = position + 1 == monitor_count;
            let saved_index = {
                let base = position;
                if is_last {
                    base.saturating_add(self.page_offset.max(0) as usize)
                } else {
                    base
                }
            };
            let page = &mut self.grid_pages[page_index];
            if saved_index < self.saved_page_ids.len() {
                page.id = self.saved_page_ids[saved_index].clone();
            } else {
                page.id.clear();
            }
            if is_last {
                self.last_monitor_page_id = page.id.clone();
            }
        }
        if !self.last_monitor_page_id.is_empty()
            && self.saved_page_ids.len() <= self.grid_pages.len()
        {
            self.last_monitor_page_id.clear();
        }
    }

    /// Legacy `ApplyPageMapping`.
    pub(crate) fn apply_page_mapping(&mut self) {
        if self.grid_pages.is_empty() {
            self.last_monitor_page_id.clear();
            return;
        }
        if self.saved_page_ids.is_empty() {
            let first_id = self.generate_page_id();
            self.saved_page_ids.push(first_id.clone());
            let Some(reference) = self.get_first_page_grid_page() else {
                return;
            };
            let columns = reference.columns.max(1);
            let rows = reference.rows.max(1);
            self.saved_page_columns.insert(first_id.clone(), columns);
            self.saved_page_rows.insert(first_id, rows);
        }
        self.prune_empty_overflow_pages();
        self.pad_pages_to_monitor_count();
        self.compact_page_ids();
        self.map_pages_to_monitors();
        self.apply_saved_grid_dimensions();
        self.apply_dock_work_area_reservation();
    }

    /// Legacy `MaxPageOffset`.
    #[must_use]
    pub(crate) fn max_page_offset(&self) -> i32 {
        if self.saved_page_ids.is_empty() || self.grid_pages.is_empty() {
            return 0;
        }
        let visible_count = self.saved_page_ids.len().min(self.grid_pages.len());
        let raw_max = self.saved_page_ids.len().saturating_sub(visible_count) as i32;
        let mut result = 0;
        for offset in 1..=raw_max {
            let index = (visible_count - 1) + offset as usize;
            if index < self.saved_page_ids.len() && self.page_has_content(&self.saved_page_ids[index])
            {
                result = offset;
            }
        }
        result
    }

    /// Legacy `GetPageDisplayName`.
    #[must_use]
    pub(crate) fn get_page_display_name(&self, index: usize) -> String {
        crate::l10n::tr("app.grid.page_label").replace("{0}", &(index + 1).to_string())
    }
}

impl DesktopApp {
    /// Legacy `GridPageFromScreenPoint`.
    #[must_use]
    pub(crate) fn grid_page_from_screen_point(&self, screen_point: POINT) -> Option<&GridPage> {
        // SAFETY: plain monitor hit test.
        let monitor = unsafe {
            windows::Win32::Graphics::Gdi::MonitorFromPoint(
                POINT {
                    x: screen_point.x,
                    y: screen_point.y,
                },
                windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST,
            )
        };
        let mut info = windows::Win32::Graphics::Gdi::MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<windows::Win32::Graphics::Gdi::MONITORINFOEXW>() as u32;
        // SAFETY: reads monitor info for the resolved handle.
        if !unsafe { windows::Win32::Graphics::Gdi::GetMonitorInfoW(monitor, &mut info.monitorInfo) }
            .as_bool()
        {
            return self.get_first_page_grid_page();
        }
        let length = info
            .szDevice
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(info.szDevice.len());
        let monitor_id = String::from_utf16_lossy(&info.szDevice[..length]);
        for page in &self.grid_pages {
            if page.monitor_id == monitor_id {
                return Some(page);
            }
        }
        self.get_first_page_grid_page()
    }

    /// Legacy `AdjustGridRows`.
    pub(crate) fn adjust_grid_rows(&mut self, delta: i32) {
        self.adjust_grid_dimensions(delta, 0);
    }

    /// Legacy `AdjustGridColumns`.
    pub(crate) fn adjust_grid_columns(&mut self, delta: i32) {
        self.adjust_grid_dimensions(0, delta);
    }

    fn adjust_grid_dimensions(&mut self, row_delta: i32, column_delta: i32) {
        if self.grid_pages.is_empty() {
            return;
        }
        let mut client_point = self.last_context_menu_screen_point;
        if self.hwnd.0.is_null() {
            return;
        }
        // SAFETY: converts a screen point into the overlay client space.
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut client_point);
        }
        let Some(found_id) = self.grid_page_from_point(client_point).map(|page| page.id.clone())
        else {
            return;
        };
        let Some(index) = self.grid_pages.iter().position(|page| page.id == found_id) else {
            return;
        };
        let new_rows = (self.grid_pages[index].rows + row_delta).clamp(1, 50);
        let new_columns = (self.grid_pages[index].columns + column_delta).clamp(1, 50);
        self.apply_grid_dimensions(index, new_columns, new_rows);
    }

    /// Legacy `SetGridDimensions`.
    pub(crate) fn set_grid_dimensions(&mut self, columns: i32, rows: i32) {
        if self.grid_pages.is_empty() || self.hwnd.0.is_null() {
            return;
        }
        let mut client_point = self.last_context_menu_screen_point;
        // SAFETY: converts a screen point into the overlay client space.
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut client_point);
        }
        let Some(found_id) = self.grid_page_from_point(client_point).map(|page| page.id.clone())
        else {
            return;
        };
        let Some(index) = self.grid_pages.iter().position(|page| page.id == found_id) else {
            return;
        };
        self.apply_grid_dimensions(index, columns.clamp(1, 50), rows.clamp(1, 50));
    }

    fn apply_grid_dimensions(&mut self, index: usize, columns: i32, rows: i32) {
        if self.grid_pages[index].columns == columns && self.grid_pages[index].rows == rows {
            return;
        }
        self.grid_pages[index].columns = columns;
        self.grid_pages[index].rows = rows;
        let scale = self.icon_spacing_scale;
        Self::apply_icon_spacing_to_page(&mut self.grid_pages[index], scale);
        let page_id = self.grid_pages[index].id.clone();
        let page_columns = self.grid_pages[index].columns;
        let page_rows = self.grid_pages[index].rows;
        self.saved_page_columns.insert(page_id.clone(), page_columns);
        self.saved_page_rows.insert(page_id, page_rows);
        self.apply_dock_work_area_reservation();
        self.relayout_displaced_items();
        self.save_layout_slots();
        self.layout_items();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ =
                    windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
    }

    /// Legacy `SetIconSpacing`.
    pub(crate) fn set_icon_spacing(&mut self, value: f32) {
        let clamped = value.clamp(
            crate::widget_spacing_rules::MINIMUM_SCALE,
            crate::widget_spacing_rules::MAXIMUM_SCALE,
        );
        let maximum_component = self.get_maximum_component_spacing_scale();
        let icon_spacing_changed = clamped != self.icon_spacing_scale;
        if !icon_spacing_changed
            && crate::widget_spacing_rules::clamp_component_scale(
                self.component_spacing_scale,
                maximum_component,
            ) == self.component_spacing_scale
        {
            return;
        }
        self.icon_spacing_scale = clamped;
        for page in &mut self.grid_pages {
            Self::apply_icon_spacing_to_page(page, self.icon_spacing_scale);
        }
        self.component_spacing_scale = crate::widget_spacing_rules::clamp_component_scale(
            self.component_spacing_scale,
            self.get_maximum_component_spacing_scale(),
        );
        self.apply_dock_work_area_reservation();
        self.layout_items();
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
    }

    /// Legacy `SetComponentSpacing`.
    pub(crate) fn set_component_spacing(&mut self, value: f32) {
        let clamped = crate::widget_spacing_rules::clamp_component_scale(
            value,
            self.get_maximum_component_spacing_scale(),
        );
        if clamped == self.component_spacing_scale {
            return;
        }
        self.component_spacing_scale = clamped;
        self.apply_dock_work_area_reservation();
        self.layout_items();
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
    }

    /// Legacy `SetShortcutArrowMode`.
    pub(crate) fn set_shortcut_arrow_mode(&mut self, mode: i32) {
        let mode = mode.clamp(0, 2);
        if mode == self.shortcut_arrow_mode {
            return;
        }
        self.shortcut_arrow_mode = mode;
        self.invalidate_drag_static_scene();
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
        if self.quick_navigation_open {
            self.invalidate_quick_navigation_window(false);
        }
    }

    /// Legacy `AdjustIconSpacing`.
    pub(crate) fn adjust_icon_spacing(&mut self, delta: f32) {
        let new_value = (self.icon_spacing_scale + delta).clamp(
            crate::widget_spacing_rules::MINIMUM_SCALE,
            crate::widget_spacing_rules::MAXIMUM_SCALE,
        );
        self.set_icon_spacing(new_value);
    }

    /// Legacy `GetMaximumComponentSpacingScale`.
    #[must_use]
    pub(crate) fn get_maximum_component_spacing_scale(&self) -> f32 {
        if self.grid_pages.is_empty() {
            return crate::widget_spacing_rules::MAXIMUM_COMPONENT_SCALE;
        }
        let mut maximum = crate::widget_spacing_rules::MAXIMUM_COMPONENT_SCALE;
        for page in &self.grid_pages {
            maximum = maximum.min(crate::widget_spacing_rules::maximum_component_scale_for_page(
                page.cell_width,
                page.cell_height,
                page.gap_x,
                page.gap_y,
                crate::utils::calculate_widget_cell_scale(page.cell_width, page.cell_height),
            ));
        }
        // Large Collection slots retain the complete desktop item cell, so
        // only inter-row gaps may be compressed.
        for widget in &self.widgets {
            if widget.widget_type != crate::types::DesktopWidgetType::Collection
                || widget.scroll_container_mode
                || (widget.grid_span.columns <= 1 && widget.grid_span.rows <= 1)
            {
                continue;
            }
            let Some(page) = self
                .grid_pages
                .iter()
                .find(|candidate| candidate.id == widget.grid_cell.page_id)
            else {
                continue;
            };
            let cell_scale =
                crate::utils::calculate_widget_cell_scale(page.cell_width, page.cell_height);
            let rows = widget.grid_span.rows.max(1);
            maximum = maximum.min(
                crate::widget_spacing_rules::maximum_component_scale_for_collection_rows(
                    rows, page.gap_y, cell_scale,
                ),
            );
        }
        maximum
    }

    /// Legacy `SetItemFontSize`.
    pub(crate) fn set_item_font_size(&mut self, value: f32) {
        if value == self.item_font_size {
            return;
        }
        self.item_font_size = value;
        self.recreate_item_text_format();
        // Dock icon geometry is derived from the grid icon size, which in
        // turn reserves space for the current two-line title height.
        self.apply_dock_work_area_reservation();
        self.layout_items();
        self.invalidate_dock_containers();
        self.invalidate_drag_static_scene();
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
    }

    /// Legacy `SetItemFontWeight`.
    pub(crate) fn set_item_font_weight(&mut self, weight: i32) {
        if weight == self.item_font_weight {
            return;
        }
        self.item_font_weight = weight;
        self.recreate_item_text_format();
        self.invalidate_drag_static_scene();
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
    }

    /// Legacy `SetIconBeautifySettings`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn set_icon_beautify_settings(
        &mut self,
        enabled: bool,
        beautify_mode: i32,
        background_opacity: f32,
        gradient_enabled: bool,
        background_start_r: f32,
        background_start_g: f32,
        background_start_b: f32,
        background_end_r: f32,
        background_end_g: f32,
        background_end_b: f32,
        gradient_direction: i32,
    ) {
        let beautify_mode = beautify_mode.clamp(0, 1);
        let background_opacity = background_opacity.clamp(0.0, 1.0);
        let background_start_r = background_start_r.clamp(0.0, 1.0);
        let background_start_g = background_start_g.clamp(0.0, 1.0);
        let background_start_b = background_start_b.clamp(0.0, 1.0);
        let background_end_r = background_end_r.clamp(0.0, 1.0);
        let background_end_g = background_end_g.clamp(0.0, 1.0);
        let background_end_b = background_end_b.clamp(0.0, 1.0);
        let gradient_direction = gradient_direction.clamp(0, 3);
        let differs =
            |lhs: f32, rhs: f32| (lhs - rhs).abs() > 0.0005;

        if enabled == self.icon_beautify_enabled
            && beautify_mode == self.icon_beautify_mode
            && gradient_enabled == self.icon_beautify_gradient_enabled
            && !differs(background_opacity, self.icon_beautify_bg_opacity)
            && !differs(background_start_r, self.icon_beautify_bg_start_r)
            && !differs(background_start_g, self.icon_beautify_bg_start_g)
            && !differs(background_start_b, self.icon_beautify_bg_start_b)
            && !differs(background_end_r, self.icon_beautify_bg_end_r)
            && !differs(background_end_g, self.icon_beautify_bg_end_g)
            && !differs(background_end_b, self.icon_beautify_bg_end_b)
            && gradient_direction == self.icon_beautify_gradient_direction
        {
            return;
        }

        self.icon_beautify_enabled = enabled;
        self.icon_beautify_mode = beautify_mode;
        self.icon_beautify_bg_opacity = background_opacity;
        self.icon_beautify_gradient_enabled = gradient_enabled;
        self.icon_beautify_bg_start_r = background_start_r;
        self.icon_beautify_bg_start_g = background_start_g;
        self.icon_beautify_bg_start_b = background_start_b;
        self.icon_beautify_bg_end_r = background_end_r;
        self.icon_beautify_bg_end_g = background_end_g;
        self.icon_beautify_bg_end_b = background_end_b;
        self.icon_beautify_gradient_direction = gradient_direction;
        self.d2d_icon_cache.borrow_mut().clear();
        self.placeholder_icon_cache.borrow_mut().clear();
        self.quick_nav_sys_icon_cache.borrow_mut().clear();
        *self.privacy_file_icon_bitmap.borrow_mut() = None;
        *self.privacy_folder_icon_bitmap.borrow_mut() = None;
        self.invalidate_drag_static_scene();
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
        if self.quick_navigation_open {
            self.invalidate_quick_navigation_window(false);
        }
    }

    /// Legacy `CalculateRecommendedGridDimensions`.
    #[must_use]
    pub(crate) fn calculate_recommended_grid_dimensions(
        aspect_width: i32,
        aspect_height: i32,
        diagonal_inches: f32,
    ) -> GridSpan {
        if aspect_width <= 0 || aspect_height <= 0 || diagonal_inches <= 0.0 {
            return GridSpan {
                columns: 1,
                rows: 1,
            };
        }
        const REFERENCE_DIAGONAL_INCHES: f32 = 27.0;
        const COMFORTABLE_CELL_WIDTH_INCHES: f32 = 0.87;
        const COMFORTABLE_CELL_HEIGHT_INCHES: f32 = 1.20;
        let effective_diagonal = REFERENCE_DIAGONAL_INCHES
            * (diagonal_inches / REFERENCE_DIAGONAL_INCHES).sqrt();
        let aspect_diagonal =
            ((aspect_width * aspect_width + aspect_height * aspect_height) as f32).sqrt();
        let physical_width =
            effective_diagonal * aspect_width as f32 / aspect_diagonal;
        let physical_height =
            effective_diagonal * aspect_height as f32 / aspect_diagonal;
        GridSpan {
            columns: ((physical_width / COMFORTABLE_CELL_WIDTH_INCHES).round() as i32)
                .clamp(4, 50),
            rows: ((physical_height / COMFORTABLE_CELL_HEIGHT_INCHES).round() as i32)
                .clamp(3, 50),
        }
    }

    /// Legacy `ToggleFirstPagePin`.
    pub(crate) fn toggle_first_page_pin(&mut self, screen_point: POINT) {
        if self.hwnd.0.is_null() {
            return;
        }
        let mut client_point = screen_point;
        // SAFETY: converts a screen point into the overlay client space.
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut client_point);
        }
        let Some(page) = self.grid_page_from_point(client_point) else {
            return;
        };
        let monitor_id = page.monitor_id.clone();
        if monitor_id.is_empty() {
            return;
        }
        if self.first_page_monitor_id == monitor_id {
            self.first_page_monitor_id.clear();
        } else {
            self.first_page_monitor_id = monitor_id.clone();
            if self.last_page_monitor_id == monitor_id {
                self.last_page_monitor_id.clear();
            }
        }
        self.page_offset = 0;
        self.update_layout_work_area(false);
        self.layout_items();
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ =
                    windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
        self.restore_desktop_window_layer();
    }

    /// Legacy `ToggleLastPagePin`.
    pub(crate) fn toggle_last_page_pin(&mut self, screen_point: POINT) {
        if self.hwnd.0.is_null() {
            return;
        }
        let mut client_point = screen_point;
        // SAFETY: converts a screen point into the overlay client space.
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut client_point);
        }
        let Some(page) = self.grid_page_from_point(client_point) else {
            return;
        };
        let monitor_id = page.monitor_id.clone();
        if monitor_id.is_empty() {
            return;
        }
        if self.last_page_monitor_id == monitor_id {
            self.last_page_monitor_id.clear();
        } else {
            self.last_page_monitor_id = monitor_id.clone();
            if self.first_page_monitor_id == monitor_id {
                self.first_page_monitor_id.clear();
            }
        }
        self.page_offset = 0;
        self.update_layout_work_area(false);
        self.layout_items();
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ =
                    windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
        self.restore_desktop_window_layer();
    }

    /// Legacy `NextNonEmptyOffset`.
    #[must_use]
    pub(crate) fn next_non_empty_offset(&self, from_offset: i32, direction: i32) -> i32 {
        if self.saved_page_ids.is_empty() || self.grid_pages.is_empty() {
            return from_offset;
        }
        let visible_page_count = self
            .saved_page_ids
            .len()
            .min(self.grid_pages.len()) as i32;
        let mut offset = from_offset;
        loop {
            offset += direction;
            if offset < 0
                || offset > self.saved_page_ids.len() as i32 - visible_page_count
            {
                return from_offset;
            }
            let page_index = (visible_page_count - 1 + offset) as usize;
            if page_index < self.saved_page_ids.len()
                && self.page_has_content(&self.saved_page_ids[page_index])
            {
                return offset;
            }
        }
    }

    /// Legacy `NavigatePageOffset`.
    pub(crate) fn navigate_page_offset(&mut self, delta: i32) {
        if (delta < 0 && self.page_offset <= 0)
            || (delta > 0 && self.page_offset >= self.max_page_offset())
        {
            return;
        }
        self.page_offset = self.next_non_empty_offset(self.page_offset, delta);
        self.apply_page_mapping();
        self.layout_items();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ =
                    windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
        self.restore_desktop_window_layer();
    }

    /// Legacy `JumpToPageOffset`.
    pub(crate) fn jump_to_page_offset(&mut self, target_offset: i32) {
        self.page_offset = target_offset.clamp(0, self.max_page_offset());
        self.apply_page_mapping();
        self.layout_items();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ =
                    windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
        self.restore_desktop_window_layer();
    }

    /// Legacy `MakeNewWidgetId`.
    #[must_use]
    pub(crate) fn make_new_widget_id(&self) -> String {
        // SAFETY: reads the monotonic tick counter.
        let ticks = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
        format!("widget-{ticks}-{}", self.widgets.len() + 1)
    }

    /// Legacy `ShowPageNotify`.
    pub(crate) fn show_page_notify(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        self.page_notify_text = text;
        self.prepare_page_notify_text_cache();
        // SAFETY: reads the system tick counter.
        self.page_notify_start_tick =
            unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
        self.page_notify_active = true;
        self.page_notify_use_animation = crate::dock_launch_animation::system_animations_enabled();
        if self.page_notify_use_animation {
            self.prepare_page_notify_animation_cache();
            let bounds = self.page_notify_animation_overlay.bounds;
            let anchor = windows::Win32::Foundation::POINT {
                x: (bounds.left + bounds.right) / 2,
                y: (bounds.top + bounds.bottom) / 2,
            };
            let device = self.dcomp_device.clone();
            self.page_notify_compositor_driven =
                DesktopApp::animate_composition_animation_overlay(
                    &mut self.page_notify_animation_overlay,
                    device.as_ref(),
                    1.0,
                    1.0,
                    anchor,
                    0.0,
                    1.0,
                    crate::constants::PAGE_NOTIFY_FADE_MS,
                );
            if self.page_notify_compositor_driven {
                let _ = self.commit_composition_animation_frame();
            } else {
                let _ = self.update_page_notify_composition_animation(0.0, false);
            }
        } else {
            self.reset_page_notify_animation_cache();
        }
        if self.page_notify_fade_out_token != 0 {
            self.scheduler.cancel(self.page_notify_fade_out_token);
        }
        let wake_delay = if self.page_notify_use_animation {
            crate::constants::PAGE_NOTIFY_VISIBLE_MS - crate::constants::PAGE_NOTIFY_FADE_MS
        } else {
            crate::constants::PAGE_NOTIFY_VISIBLE_MS
        };
        let app_ptr = self.self_ptr.get();
        if app_ptr.is_null() {
            return;
        }
        let token = self.scheduler.schedule_once(
            wake_delay,
            Some(Box::new(move |token| {
                // SAFETY: `self_ptr` is set once after boxing and never moves.
                let app = unsafe { &mut *app_ptr };
                if app.page_notify_fade_out_token == token {
                    app.page_notify_fade_out_token = 0;
                }
                if !app.page_notify_active {
                    return;
                }
                if app.page_notify_use_animation {
                    if app.page_notify_compositor_driven {
                        let bounds = app.page_notify_animation_overlay.bounds;
                        let anchor = windows::Win32::Foundation::POINT {
                            x: (bounds.left + bounds.right) / 2,
                            y: (bounds.top + bounds.bottom) / 2,
                        };
                        let device = app.dcomp_device.clone();
                        if DesktopApp::animate_composition_animation_overlay(
                            &mut app.page_notify_animation_overlay,
                            device.as_ref(),
                            1.0,
                            1.0,
                            anchor,
                            1.0,
                            0.0,
                            crate::constants::PAGE_NOTIFY_FADE_MS,
                        ) && app.commit_composition_animation_frame()
                        {
                            app.page_notify_fade_out_token = app.scheduler.schedule_once(
                                crate::constants::PAGE_NOTIFY_FADE_MS + 2,
                                Some(Box::new(move |completion_token| {
                                    // SAFETY: `self_ptr` is stable for the loop.
                                    let app = unsafe { &mut *app_ptr };
                                    if app.page_notify_fade_out_token != completion_token {
                                        return;
                                    }
                                    app.page_notify_fade_out_token = 0;
                                    if !app.page_notify_active {
                                        return;
                                    }
                                    let dirty = app.get_page_notify_bounds();
                                    app.page_notify_active = false;
                                    app.page_notify_text.clear();
                                    app.reset_page_notify_text_cache();
                                    if !app.hwnd.0.is_null()
                                        && unsafe {
                                            windows::Win32::UI::WindowsAndMessaging::IsWindow(
                                                Some(app.hwnd),
                                            )
                                            .as_bool()
                                        }
                                    {
                                        let rect = if crate::utils::is_rect_empty_rect(&dirty) {
                                            None
                                        } else {
                                            Some(&dirty as *const windows::Win32::Foundation::RECT)
                                        };
                                        // SAFETY: plain invalidation of the overlay window.
                                        let _ = unsafe {
                                            windows::Win32::Graphics::Gdi::InvalidateRect(
                                                Some(app.hwnd),
                                                rect,
                                                false,
                                            )
                                        };
                                    }
                                })),
                            );
                            if app.page_notify_fade_out_token != 0 {
                                return;
                            }
                            app.page_notify_compositor_driven = false;
                        }
                        app.page_notify_compositor_driven = false;
                    }
                    app.ensure_ui_animation_frame();
                    return;
                }
                let dirty = app.get_page_notify_bounds();
                app.page_notify_active = false;
                app.page_notify_text.clear();
                app.reset_page_notify_text_cache();
                if !app.hwnd.0.is_null()
                    && unsafe {
                        windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(app.hwnd)).as_bool()
                    }
                {
                    let rect = if crate::utils::is_rect_empty_rect(&dirty) {
                        None
                    } else {
                        Some(&dirty as *const windows::Win32::Foundation::RECT)
                    };
                    // SAFETY: plain invalidation of the overlay window.
                    let _ = unsafe {
                        windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(app.hwnd),
                            rect,
                            false,
                        )
                    };
                }
            })),
        );
        if token == 0 && self.page_notify_use_animation {
            self.page_notify_compositor_driven = false;
        }
        self.page_notify_fade_out_token = token;
        if self.page_notify_use_animation && !self.page_notify_compositor_driven {
            self.ensure_ui_animation_frame();
        }
        if !self.hwnd.0.is_null() {
            let dirty = self.get_page_notify_bounds();
            let rect = if crate::utils::is_rect_empty_rect(&dirty) {
                None
            } else {
                Some(&dirty as *const windows::Win32::Foundation::RECT)
            };
            // SAFETY: plain invalidation of the overlay window.
            let _ = unsafe {
                windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), rect, false)
            };
        }
    }

    /// Legacy `AddNewPage`.
    pub(crate) fn add_new_page(&mut self) {
        if self.grid_pages.is_empty() {
            return;
        }
        let page_count = self.grid_pages.len();
        let last_displayed_index = page_count - 1 + self.page_offset.max(0) as usize;
        let mut placed = false;
        for index in 0..self.saved_page_ids.len() {
            let is_displayed = index < page_count || index == last_displayed_index;
            if !is_displayed || self.page_has_content(&self.saved_page_ids[index]) {
                continue;
            }
            let page_id = self.saved_page_ids[index].clone();
            self.place_guide_widget_on_page(&page_id);
            self.apply_page_mapping();
            self.layout_items();
            let label = self.get_page_display_name(index);
            self.show_page_notify(label);
            placed = true;
            break;
        }
        if !placed {
            let order = self.build_monitor_render_order();
            let Some(&last_index) = order.last() else {
                return;
            };
            let last_page = self.grid_pages[last_index].clone();
            let new_page_id = self.generate_page_id();
            self.saved_page_ids.push(new_page_id.clone());
            self.saved_page_columns
                .insert(new_page_id.clone(), last_page.columns);
            self.saved_page_rows
                .insert(new_page_id.clone(), last_page.rows);
            self.remember_saved_page_id(&new_page_id);
            self.place_guide_widget_on_page(&new_page_id);
            self.page_offset = self.max_page_offset();
            self.apply_page_mapping();
            self.layout_items();
            if let Some(index) = self.saved_page_ids.iter().position(|id| id == &new_page_id) {
                let label = self.get_page_display_name(index);
                self.show_page_notify(label);
            }
        }
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ =
                    windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
    }

    /// Legacy `PlaceGuideWidgetOnPage`.
    pub(crate) fn place_guide_widget_on_page(&mut self, page_id: &str) {
        let mut widget = DesktopWidget::new();
        widget.id = self.make_new_widget_id();
        widget.widget_type = crate::types::DesktopWidgetType::Guide;
        widget.title = crate::l10n::tr("app.guide.title");
        widget.show_title = false;
        widget.bottom_bar_hover = true;

        let (columns, rows) = match find_grid_page(&self.grid_pages, page_id) {
            Some(page) => (page.columns, page.rows),
            None => (
                self.saved_page_columns.get(page_id).copied().unwrap_or(4),
                self.saved_page_rows.get(page_id).copied().unwrap_or(4),
            ),
        };
        widget.grid_span = GridSpan {
            columns: 4.clamp(1, columns.max(1)),
            rows: 2.clamp(1, rows.max(1)),
        };

        let mut used = HashSet::new();
        for item in &self.items {
            if !item.name.is_empty() && item.grid_cell.page_id == page_id {
                crate::app::app_desktop_reload::mark_grid_area(
                    &mut used,
                    &item.grid_cell,
                    item.grid_span,
                );
            }
        }
        for other in &self.widgets {
            if should_occupy_desktop_grid(self.is_grouped_widget(other))
                && other.grid_cell.page_id == page_id
            {
                crate::app::app_desktop_reload::mark_grid_area(
                    &mut used,
                    &other.grid_cell,
                    other.grid_span,
                );
            }
        }

        widget.grid_cell.page_id = page_id.to_owned();
        let centered = GridCell {
            page_id: page_id.to_owned(),
            column: ((columns - widget.grid_span.columns) / 2).max(0),
            row: ((rows - widget.grid_span.rows) / 2).max(0),
        };
        if !crate::app::app_desktop_reload::are_grid_slots_marked(
            &used,
            &centered,
            widget.grid_span,
        ) {
            widget.grid_cell = centered;
        } else {
            let mut found = false;
            for row in 0..rows {
                for column in 0..columns {
                    let cell = GridCell {
                        page_id: page_id.to_owned(),
                        column,
                        row,
                    };
                    if !crate::app::app_desktop_reload::are_grid_slots_marked(
                        &used,
                        &cell,
                        widget.grid_span,
                    ) {
                        widget.grid_cell = cell;
                        found = true;
                        break;
                    }
                }
                if found {
                    break;
                }
            }
            if !found {
                widget.grid_cell = GridCell {
                    page_id: page_id.to_owned(),
                    column: 0,
                    row: 0,
                };
            }
        }

        self.widgets.push(widget);
        let last = self.widgets.len() - 1;
        // SAFETY: `last` is the freshly pushed widget in the app-owned model.
        let app_ptr = self as *const DesktopApp;
        let widget_ptr = &mut self.widgets[last] as *mut DesktopWidget;
        // SAFETY: both pointers address the app-owned model and widget vector.
        unsafe {
            DesktopApp::configure_widget_grid_limits(&*app_ptr, &mut *widget_ptr);
        }
        self.rebuild_containers_and_items();
        self.save_layout_slots();
    }
}

impl DesktopApp {
    /// Legacy `RestoreDesktopWindowLayer` (layer policy only).
    pub(crate) fn restore_desktop_window_layer(&mut self) {
        self.apply_floating_dock_layer_policy();
        if self.hwnd.0.is_null() {
            return;
        }
        // SAFETY: checks and repositions the app-owned overlay window.
        unsafe {
            if !windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool() {
                return;
            }
            let mut origin = POINT {
                x: self.virtual_left,
                y: self.virtual_top,
            };
            let parent = windows::Win32::UI::WindowsAndMessaging::GetParent(self.hwnd)
                .unwrap_or_default();
            if !parent.0.is_null() {
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(parent, &mut origin);
                let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                    self.hwnd,
                    Some(windows::Win32::UI::WindowsAndMessaging::HWND_TOP),
                    origin.x,
                    origin.y,
                    self.virtual_width,
                    self.virtual_height,
                    windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
                );
            } else {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                    self.hwnd,
                    Some(windows::Win32::UI::WindowsAndMessaging::HWND_BOTTOM),
                    self.virtual_left,
                    self.virtual_top,
                    self.virtual_width,
                    self.virtual_height,
                    windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
                );
            }
        }
    }
}
