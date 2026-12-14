//! Port of the legacy `src/app/app_page_grid.cpp` page-mapping half.
//!
//! Page identity generation, monitor mapping and empty-page pruning.

use crate::app::desktop_app::DesktopApp;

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
