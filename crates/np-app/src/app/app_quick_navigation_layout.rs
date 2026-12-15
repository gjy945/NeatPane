//! Port of the legacy `src/app/app_quick_navigation_layout.cpp`.

use windows::Win32::Foundation::{POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITOR_DEFAULTTONEAREST, MONITORINFO,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::Shell::ILClone;

use crate::app::desktop_app::{
    DesktopApp, DockWindowVisualState, QuickNavigationAppEntry, QuickNavigationEverythingEntry,
    QuickNavigationKeyboardTarget, QuickNavigationKeyboardTargetKind,
    QuickNavigationPointerTarget,
};
use crate::constants::{
    QUICK_NAVIGATION_CELL_HEIGHT, QUICK_NAVIGATION_EVERYTHING_RESULT_BATCH_SIZE,
    QUICK_NAVIGATION_ITEM_ROW_GAP,
};
use crate::navigation_settings::{
    get_navigation_settings_path, save_navigation_settings, QuickNavigationDesktopViewMode,
};
use crate::quick_navigation_rules;
use crate::types::DockEntryType;
use crate::utils::{is_rect_empty_rect, make_rect, to_upper_invariant};

use crate::app::quick_navigation_helpers::{
    quick_navigation_rows_height, QUICK_NAVIGATION_APP_COLLAPSED_RESULT_COUNT,
};

fn point_in_rect(rect: &RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

impl DesktopApp {
    /// Legacy `GetQuickNavigationRect`.
    #[must_use]
    pub(crate) fn get_quick_navigation_rect(&self) -> RECT {
        let mut work = RECT::default();
        let mut found_work_area = false;
        let anchor = self.quick_navigation_open_point;
        for page in &self.grid_pages {
            if point_in_rect(&page.bounds, anchor) || point_in_rect(&page.work_area, anchor) {
                work = page.work_area;
                found_work_area = true;
                break;
            }
        }

        if !found_work_area {
            let screen_anchor = POINT {
                x: anchor.x + self.virtual_left,
                y: anchor.y + self.virtual_top,
            };
            // SAFETY: plain monitor query.
            let monitor = unsafe { MonitorFromPoint(screen_anchor, MONITOR_DEFAULTTONEAREST) };
            let mut monitor_info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: `monitor_info` is sized and writable.
            if !monitor.0.is_null()
                && unsafe { GetMonitorInfoW(monitor, &mut monitor_info) }.as_bool()
            {
                work = make_rect(
                    monitor_info.rcWork.left - self.virtual_left,
                    monitor_info.rcWork.top - self.virtual_top,
                    monitor_info.rcWork.right - self.virtual_left,
                    monitor_info.rcWork.bottom - self.virtual_top,
                );
                found_work_area = true;
            }
        }

        if !found_work_area {
            work = self.layout_work_area;
        }
        if is_rect_empty_rect(&work) {
            work = make_rect(0, 0, self.virtual_width, self.virtual_height);
        }

        let work_width = (work.right - work.left).max(1);
        let work_height = (work.bottom - work.top).max(1);
        let width_limit = self
            .quick_nav_scale(320)
            .max(work_width - self.quick_nav_scale(48));
        let height_limit = self
            .quick_nav_scale(280)
            .max(work_height - self.quick_nav_scale(48));
        let width = width_limit.min(
            self.quick_nav_scale(520)
                .max(self.quick_nav_scale(860).min(work_width - self.quick_nav_scale(120))),
        );
        let content_top = self.quick_nav_scale(100);
        let cell_h = self.quick_nav_scale(QUICK_NAVIGATION_CELL_HEIGHT);
        let row_gap = self.quick_nav_scale(QUICK_NAVIGATION_ITEM_ROW_GAP);
        let content_pad = self.quick_nav_scale(12);
        let ideal_h = content_top + quick_navigation_rows_height(1, cell_h, row_gap) + content_pad;
        let avail_h = work_height - self.quick_nav_scale(120);
        let rows = ((avail_h - content_top - content_pad + row_gap) / (cell_h + row_gap)).clamp(1, 6);
        let height = height_limit.min(
            ideal_h.max(content_top + quick_navigation_rows_height(rows, cell_h, row_gap) + content_pad),
        );
        let left = work.left + (work_width - width) / 2;
        let top = work.top + (work_height - height) / 2;
        make_rect(left, top, left + width, top + height)
    }

    /// Legacy `GetQuickNavigationSearchRect`.
    #[must_use]
    pub(crate) fn get_quick_navigation_search_rect(&self, overlay: RECT) -> RECT {
        make_rect(
            overlay.left + self.quick_nav_scale(16),
            overlay.top + self.quick_nav_scale(18),
            overlay.right - self.quick_nav_scale(16),
            overlay.top + self.quick_nav_scale(50),
        )
    }

    /// Legacy `GetQuickNavigationTabsRect`.
    #[must_use]
    pub(crate) fn get_quick_navigation_tabs_rect(&self, overlay: RECT) -> RECT {
        make_rect(
            overlay.left + self.quick_nav_scale(16),
            overlay.top + self.quick_nav_scale(58),
            overlay.right - self.quick_nav_scale(16),
            overlay.top + self.quick_nav_scale(88),
        )
    }

    /// Legacy `GetQuickNavigationViewModeButtonRect`.
    #[must_use]
    pub(crate) fn get_quick_navigation_view_mode_button_rect(&self, overlay: RECT) -> RECT {
        if !self.get_quick_navigation_effective_search_text().is_empty()
            || self.quick_navigation_active_widget_index != usize::MAX
        {
            return make_rect(0, 0, 0, 0);
        }
        let tabs = self.get_quick_navigation_tabs_rect(overlay);
        let button_size = self.quick_nav_scale(28);
        let top = tabs.top + (tabs.bottom - tabs.top - button_size).max(0) / 2;
        make_rect(tabs.left, top, tabs.left + button_size, top + button_size)
    }

    /// Legacy `GetQuickNavigationTabsStart`.
    #[must_use]
    pub(crate) fn get_quick_navigation_tabs_start(&self, overlay: RECT) -> i32 {
        let tabs = self.get_quick_navigation_tabs_rect(overlay);
        let button = self.get_quick_navigation_view_mode_button_rect(overlay);
        quick_navigation_rules::tab_strip_label_start(
            tabs.left,
            !is_rect_empty_rect(&button),
            self.quick_nav_scale(28),
            self.quick_nav_scale(8),
        )
    }

    /// Legacy `SetQuickNavigationDesktopViewMode`.
    pub(crate) fn set_quick_navigation_desktop_view_mode(
        &mut self,
        mode: QuickNavigationDesktopViewMode,
    ) {
        if self.navigation_settings.desktop_view_mode == mode {
            return;
        }
        self.navigation_settings.desktop_view_mode = mode;
        let _ = save_navigation_settings(
            &get_navigation_settings_path(),
            &self.navigation_settings,
        );
        if let Some(settings) = self.settings_window.as_mut() {
            settings.sync_navigation_settings(self.navigation_settings);
        }
        self.quick_navigation_scroll_offset = 0;
        self.quick_navigation_initial_jump_open = false;
        self.reset_quick_navigation_keyboard_target();
        self.invalidate_quick_navigation_window(false);
    }

    /// Legacy `TrySetQuickNavigationDesktopViewModeAtPoint`.
    pub(crate) fn try_set_quick_navigation_desktop_view_mode_at_point(
        &mut self,
        point: POINT,
    ) -> bool {
        if !self.get_quick_navigation_effective_search_text().is_empty()
            || self.quick_navigation_active_widget_index != usize::MAX
        {
            return false;
        }
        let button = self.get_quick_navigation_view_mode_button_rect(self.quick_navigation_rect);
        if point_in_rect(&button, point) {
            let next = quick_navigation_rules::next_quick_navigation_desktop_view_mode(
                self.navigation_settings.desktop_view_mode,
            );
            self.set_quick_navigation_desktop_view_mode(next);
            return true;
        }
        false
    }

    /// Legacy `GetQuickNavigationContentRect`.
    #[must_use]
    pub(crate) fn get_quick_navigation_content_rect(&self, overlay: RECT) -> RECT {
        if !self.get_quick_navigation_effective_search_text().is_empty() {
            return make_rect(
                overlay.left + self.quick_nav_scale(12),
                overlay.top + self.quick_nav_scale(66),
                overlay.right - self.quick_nav_scale(12),
                overlay.bottom - self.quick_nav_scale(12),
            );
        }
        make_rect(
            overlay.left + self.quick_nav_scale(12),
            overlay.top + self.quick_nav_scale(100),
            overlay.right - self.quick_nav_scale(12),
            overlay.bottom - self.quick_nav_scale(12),
        )
    }

    /// Legacy `GetQuickNavigationTabStripContentWidth`.
    #[must_use]
    pub(crate) fn get_quick_navigation_tab_strip_content_width(&self, _overlay: RECT) -> i32 {
        let n = self.quick_nav_tab_widths.len();
        if n <= 2 {
            return 0;
        }
        let gap = self.quick_nav_scale(8);
        let mut total = 0;
        for width in &self.quick_nav_tab_widths[2..] {
            total += *width + gap;
        }
        total - gap
    }

    /// Legacy `GetQuickNavigationMaxTabScrollOffset`.
    #[must_use]
    pub(crate) fn get_quick_navigation_max_tab_scroll_offset(&self, overlay: RECT) -> i32 {
        let tabs = self.get_quick_navigation_tabs_rect(overlay);
        let tabs_start = self.get_quick_navigation_tabs_start(overlay);
        let tw = &self.quick_nav_tab_widths;
        let gap = self.quick_nav_scale(8);
        let sep_gap = self.quick_nav_scale(6);
        let fixed_width = if tw.len() >= 2 {
            tw[0] + gap + tw[1]
        } else {
            0
        };
        let scroll_pad = sep_gap + self.quick_nav_scale(1) + gap;
        let scroll_left = tabs_start + fixed_width + scroll_pad;
        quick_navigation_rules::tab_strip_max_scroll_offset(
            self.get_quick_navigation_tab_strip_content_width(overlay),
            scroll_left,
            tabs.right,
        )
    }

    /// Legacy `GetQuickNavigationTabWidth`.
    #[must_use]
    pub(crate) fn get_quick_navigation_tab_width(&self) -> i32 {
        if let Some(width) = self.quick_nav_tab_widths.first() {
            return *width;
        }
        self.quick_nav_scale(72)
    }

    /// Legacy `GetQuickNavigationTabRect`.
    #[must_use]
    pub(crate) fn get_quick_navigation_tab_rect(&self, overlay: RECT, tab_index: usize) -> RECT {
        let tabs = self.get_quick_navigation_tabs_rect(overlay);
        let tabs_start = self.get_quick_navigation_tabs_start(overlay);
        let gap = self.quick_nav_scale(8);
        let sep_gap = self.quick_nav_scale(6);
        let scroll_pad = sep_gap + self.quick_nav_scale(1) + gap;
        let n = self.quick_nav_tab_widths.len();
        if n == 0 {
            return make_rect(tabs_start, tabs.top, tabs_start + self.quick_nav_scale(72), tabs.bottom);
        }
        let mut left = tabs_start;
        let mut width = self.quick_nav_scale(72);
        if tab_index == 0 {
            width = self.quick_nav_tab_widths[0];
        } else if tab_index == 1 {
            if n > 1 {
                left = tabs_start + self.quick_nav_tab_widths[0] + gap;
                width = self.quick_nav_tab_widths[1];
            }
        } else if tab_index >= 2 {
            left = tabs_start;
            if n > 1 {
                left = tabs_start
                    + self.quick_nav_tab_widths[0]
                    + gap
                    + self.quick_nav_tab_widths[1]
                    + scroll_pad;
            }
            let mut i = 2;
            while i < tab_index && i < n {
                left += self.quick_nav_tab_widths[i] + gap;
                i += 1;
            }
            left -= self.quick_navigation_tab_scroll_offset;
            if tab_index < n {
                width = self.quick_nav_tab_widths[tab_index];
            }
        }
        make_rect(left, tabs.top, left + width, tabs.bottom)
    }

    /// Legacy `GetQuickNavigationColumnCount`.
    #[must_use]
    pub(crate) fn get_quick_navigation_column_count(&self, overlay: RECT) -> i32 {
        let content = self.get_quick_navigation_content_rect(overlay);
        let cell_w = self.quick_nav_scale(crate::constants::CELL_WIDTH);
        let content_width = (content.right - content.left).max(1);
        if content_width < cell_w {
            return 1;
        }
        let mut columns = content_width / cell_w;
        if columns <= 1 {
            return 1;
        }
        let mut gap = (content_width - columns * cell_w) / (columns - 1);
        while columns > 1 && gap < self.quick_nav_scale(8) {
            columns -= 1;
            gap = (content_width - columns * cell_w) / (columns - 1);
        }
        columns.max(1)
    }

    /// Legacy `GetQuickNavigationGap`.
    #[must_use]
    pub(crate) fn get_quick_navigation_gap(&self, overlay: RECT) -> i32 {
        let content = self.get_quick_navigation_content_rect(overlay);
        let cell_w = self.quick_nav_scale(crate::constants::CELL_WIDTH);
        let columns = self.get_quick_navigation_column_count(overlay);
        if columns <= 0 {
            return 0;
        }
        let content_width = (content.right - content.left).max(1);
        let total_gaps = content_width - columns * cell_w;
        total_gaps / columns
    }

    /// Legacy `GetQuickNavigationItemRect`.
    #[must_use]
    pub(crate) fn get_quick_navigation_item_rect(&self, overlay: RECT, linear_index: usize) -> RECT {
        let model = self.build_quick_navigation_content_model();
        let rects = self.get_quick_navigation_item_rects(overlay, &model);
        if linear_index >= rects.len() {
            return make_rect(0, 0, 0, 0);
        }
        rects[linear_index]
    }

    /// Legacy `GetQuickNavigationItemRects`.
    #[must_use]
    pub(crate) fn get_quick_navigation_item_rects(
        &self,
        overlay: RECT,
        model: &crate::app::desktop_app::QuickNavigationContentModel,
    ) -> Vec<RECT> {
        let content = self.get_quick_navigation_content_rect(overlay);
        let cell_w = self.quick_nav_scale(crate::constants::CELL_WIDTH);
        let cell_h = self.quick_nav_scale(QUICK_NAVIGATION_CELL_HEIGHT);
        let row_gap = self.quick_nav_scale(QUICK_NAVIGATION_ITEM_ROW_GAP);
        let row_pitch = cell_h + row_gap;
        let columns = self.get_quick_navigation_column_count(overlay);
        let searching = !self.get_quick_navigation_effective_search_text().is_empty();
        let mut section_layouts = Vec::new();
        if !searching && model.is_sectioned() {
            let counts: Vec<usize> = model.sections.iter().map(|section| section.entry_count).collect();
            section_layouts = quick_navigation_rules::build_section_layouts(
                &counts,
                columns,
                cell_h,
                row_gap,
                self.quick_nav_scale(28),
                self.quick_nav_scale(8),
                self.quick_nav_scale(12),
            );
        }
        let gap = self.get_quick_navigation_gap(overlay);
        let half_pad = gap / 2;
        let mut result = Vec::with_capacity(model.entries.len());
        for linear_index in 0..model.entries.len() {
            let mut col = (linear_index % columns.max(1) as usize) as i32;
            let mut row = (linear_index / columns.max(1) as usize) as i32;
            let mut item_top = content.top;
            if !searching && !section_layouts.is_empty() {
                let mut cell = quick_navigation_rules::SectionItemCell::default();
                if quick_navigation_rules::try_get_section_item_cell(
                    &section_layouts,
                    linear_index,
                    columns,
                    cell_h,
                    row_gap,
                    &mut cell,
                ) {
                    col = cell.column;
                    row = cell.row;
                    item_top = content.top + cell.top - row * row_pitch;
                }
            } else if searching {
                item_top += self.quick_nav_scale(28) + self.quick_nav_scale(8);
            }
            result.push(make_rect(
                content.left + half_pad + col * (cell_w + gap),
                item_top + row * row_pitch - self.quick_navigation_scroll_offset,
                content.left + half_pad + col * (cell_w + gap) + cell_w,
                item_top + row * row_pitch + cell_h - self.quick_navigation_scroll_offset,
            ));
        }
        result
    }

    /// Legacy `HitTestQuickNavigationPointerTarget`.
    #[must_use]
    pub(crate) fn hit_test_quick_navigation_pointer_target(
        &self,
        point: POINT,
    ) -> QuickNavigationPointerTarget {
        for region in self.quick_navigation_hover_regions.iter().rev() {
            if point_in_rect(&region.bounds, point) {
                return region.target;
            }
        }
        QuickNavigationPointerTarget::default()
    }

    /// Legacy `GetQuickNavigationSectionHeaderRect`.
    #[must_use]
    pub(crate) fn get_quick_navigation_section_header_rect(
        &self,
        overlay: RECT,
        section_index: usize,
        model: &crate::app::desktop_app::QuickNavigationContentModel,
    ) -> RECT {
        let content = self.get_quick_navigation_content_rect(overlay);
        if section_index >= model.sections.len() {
            return make_rect(0, 0, 0, 0);
        }
        let counts: Vec<usize> = model.sections.iter().map(|section| section.entry_count).collect();
        let layouts = quick_navigation_rules::build_section_layouts(
            &counts,
            self.get_quick_navigation_column_count(overlay),
            self.quick_nav_scale(QUICK_NAVIGATION_CELL_HEIGHT),
            self.quick_nav_scale(QUICK_NAVIGATION_ITEM_ROW_GAP),
            self.quick_nav_scale(28),
            self.quick_nav_scale(8),
            self.quick_nav_scale(12),
        );
        if section_index >= layouts.len() {
            return make_rect(0, 0, 0, 0);
        }
        let top = content.top + layouts[section_index].header_top - self.quick_navigation_scroll_offset;
        make_rect(
            content.left + self.quick_nav_scale(8),
            top,
            content.right - self.quick_nav_scale(12),
            top + self.quick_nav_scale(28),
        )
    }

    /// Legacy `GetQuickNavigationInitialJumpBackRect`.
    #[must_use]
    pub(crate) fn get_quick_navigation_initial_jump_back_rect(&self, overlay: RECT) -> RECT {
        let content = self.get_quick_navigation_content_rect(overlay);
        make_rect(
            content.right - self.quick_nav_scale(88),
            content.top,
            content.right - self.quick_nav_scale(8),
            content.top + self.quick_nav_scale(30),
        )
    }

    /// Legacy `GetQuickNavigationInitialJumpCellRect`.
    #[must_use]
    pub(crate) fn get_quick_navigation_initial_jump_cell_rect(
        &self,
        overlay: RECT,
        bucket_index: usize,
    ) -> RECT {
        if bucket_index >= 27 {
            return make_rect(0, 0, 0, 0);
        }
        let content = self.get_quick_navigation_content_rect(overlay);
        let grid_top = content.top + self.quick_nav_scale(38);
        let available_height = (content.bottom - grid_top - self.quick_nav_scale(8)).max(1);
        let columns: i32 = if available_height >= self.quick_nav_scale(252) { 4 } else { 7 };
        let rows = (27 + columns - 1) / columns;
        let available_width = (content.right - content.left - self.quick_nav_scale(32)).max(1);
        let grid_width = available_width.min(self.quick_nav_scale(columns * 68));
        let cell_width = (grid_width / columns).max(1);
        let cell_height = (available_height / rows)
            .clamp(self.quick_nav_scale(28), self.quick_nav_scale(44));
        let grid_left = content.left
            + ((content.right - content.left) - cell_width * columns) / 2;
        let column = (bucket_index % columns as usize) as i32;
        let row = (bucket_index / columns as usize) as i32;
        make_rect(
            grid_left + column * cell_width,
            grid_top + row * cell_height,
            grid_left + (column + 1) * cell_width,
            grid_top + (row + 1) * cell_height,
        )
    }

    /// Legacy `ActivateQuickNavigationInitialJumpBucket`.
    pub(crate) fn activate_quick_navigation_initial_jump_bucket(
        &mut self,
        bucket_index: usize,
    ) -> bool {
        if bucket_index >= 27 {
            return false;
        }
        let bucket = quick_navigation_rules::initial_jump_bucket_at(bucket_index);
        let label = char::from_u32(u32::from(bucket)).map(String::from).unwrap_or_default();
        let model = self.build_quick_navigation_content_model();
        for section_index in 0..model.sections.len() {
            if model.sections[section_index].label != label {
                continue;
            }
            let header = self.get_quick_navigation_section_header_rect(
                self.quick_navigation_rect,
                section_index,
                &model,
            );
            let content = self.get_quick_navigation_content_rect(self.quick_navigation_rect);
            let max_scroll = self.get_quick_navigation_max_scroll_offset(self.quick_navigation_rect);
            self.quick_navigation_scroll_offset =
                (self.quick_navigation_scroll_offset + (header.top - content.top))
                    .clamp(0, max_scroll);
            self.quick_navigation_initial_jump_open = false;
            self.quick_navigation_initial_jump_selection = bucket_index;
            self.reset_quick_navigation_keyboard_target();
            self.invalidate_quick_navigation_window(false);
            return true;
        }
        false
    }

    /// Legacy `HandleQuickNavigationInitialJumpClick`.
    pub(crate) fn handle_quick_navigation_initial_jump_click(&mut self, point: POINT) -> bool {
        if !self.quick_navigation_initial_jump_open {
            return false;
        }
        let back = self.get_quick_navigation_initial_jump_back_rect(self.quick_navigation_rect);
        if point_in_rect(&back, point) {
            self.quick_navigation_initial_jump_open = false;
            self.invalidate_quick_navigation_window(false);
            return true;
        }
        for bucket_index in 0..27 {
            let cell = self.get_quick_navigation_initial_jump_cell_rect(
                self.quick_navigation_rect,
                bucket_index,
            );
            if !point_in_rect(&cell, point) {
                continue;
            }
            self.activate_quick_navigation_initial_jump_bucket(bucket_index);
            return true;
        }
        let content = self.get_quick_navigation_content_rect(self.quick_navigation_rect);
        point_in_rect(&content, point)
    }

    /// Legacy `HandleQuickNavigationInitialJumpKeyboardInput`.
    pub(crate) fn handle_quick_navigation_initial_jump_keyboard_input(&mut self, key: WPARAM) -> bool {
        if !self.quick_navigation_initial_jump_open {
            return false;
        }
        let key_code = key.0 as u32;
        if key_code == VK_ESCAPE.0 as u32 {
            self.quick_navigation_initial_jump_open = false;
            self.invalidate_quick_navigation_window(false);
            return true;
        }
        let model = self.build_quick_navigation_content_model();
        let mut available = [false; 27];
        for section in &model.sections {
            let mut chars = section.label.chars();
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                if (ch as u32) < 128 {
                    available[quick_navigation_rules::initial_jump_bucket_index(ch as u16)] = true;
                }
            }
        }
        if key_code == VK_RETURN.0 as u32 {
            return self.activate_quick_navigation_initial_jump_bucket(
                self.quick_navigation_initial_jump_selection,
            );
        }
        if key_code != VK_LEFT.0 as u32
            && key_code != VK_RIGHT.0 as u32
            && key_code != VK_UP.0 as u32
            && key_code != VK_DOWN.0 as u32
        {
            return false;
        }
        let current_rect = self.get_quick_navigation_initial_jump_cell_rect(
            self.quick_navigation_rect,
            self.quick_navigation_initial_jump_selection,
        );
        let current_x = (i64::from(current_rect.left) + i64::from(current_rect.right)) / 2;
        let current_y = (i64::from(current_rect.top) + i64::from(current_rect.bottom)) / 2;
        let mut best_score = i64::MAX;
        let mut best = usize::MAX;
        for (bucket_index, bucket_available) in available.iter().enumerate() {
            if !*bucket_available || bucket_index == self.quick_navigation_initial_jump_selection {
                continue;
            }
            let candidate = self.get_quick_navigation_initial_jump_cell_rect(
                self.quick_navigation_rect,
                bucket_index,
            );
            let x = (i64::from(candidate.left) + i64::from(candidate.right)) / 2;
            let y = (i64::from(candidate.top) + i64::from(candidate.bottom)) / 2;
            let dx = x - current_x;
            let dy = y - current_y;
            let in_direction = (key_code == VK_LEFT.0 as u32 && dx < 0)
                || (key_code == VK_RIGHT.0 as u32 && dx > 0)
                || (key_code == VK_UP.0 as u32 && dy < 0)
                || (key_code == VK_DOWN.0 as u32 && dy > 0);
            if !in_direction {
                continue;
            }
            let horizontal = key_code == VK_LEFT.0 as u32 || key_code == VK_RIGHT.0 as u32;
            let primary = if horizontal { dx.abs() } else { dy.abs() };
            let secondary = if horizontal { dy.abs() } else { dx.abs() };
            let score = primary * 4 + secondary;
            if score < best_score {
                best_score = score;
                best = bucket_index;
            }
        }
        if best < available.len() {
            self.quick_navigation_initial_jump_selection = best;
            self.invalidate_quick_navigation_window(false);
        }
        true
    }

    /// Legacy `TryGetQuickNavigationAppEntryAtPoint`.
    #[must_use]
    pub(crate) fn try_get_quick_navigation_app_entry_at_point(
        &self,
        point: POINT,
    ) -> Option<&QuickNavigationAppEntry> {
        if !self.quick_navigation_open || self.get_quick_navigation_effective_search_text().is_empty() {
            return None;
        }
        if self.quick_navigation_app_result_indices.is_empty() {
            return None;
        }
        let overlay = self.quick_navigation_rect;
        let content = self.get_quick_navigation_content_rect(overlay);
        if !point_in_rect(&content, point) {
            return None;
        }
        let columns = self.get_quick_navigation_column_count(overlay);
        let desktop_count = self.get_quick_navigation_entries().len() as i32;
        let desktop_rows = if desktop_count == 0 {
            0
        } else {
            (desktop_count + columns - 1) / columns
        };
        let header_h = self.quick_nav_scale(28);
        let gap = self.quick_nav_scale(8);
        let row_h = self.quick_nav_scale(46);
        let desktop_grid_h = quick_navigation_rows_height(
            desktop_rows,
            self.quick_nav_scale(QUICK_NAVIGATION_CELL_HEIGHT),
            self.quick_nav_scale(QUICK_NAVIGATION_ITEM_ROW_GAP),
        );
        let first_row_top = content.top + header_h + gap + desktop_grid_h + gap + header_h + gap
            - self.quick_navigation_scroll_offset;
        let visible_app_count = self.get_quick_navigation_visible_app_result_count();
        for i in 0..visible_app_count {
            let row_top = first_row_top + i as i32 * row_h;
            let item_rect = make_rect(
                content.left + self.quick_nav_scale(8),
                row_top,
                content.right - self.quick_nav_scale(12),
                row_top + row_h,
            );
            let clipped = RECT {
                top: item_rect.top.max(content.top),
                bottom: item_rect.bottom.min(content.bottom),
                ..item_rect
            };
            if clipped.bottom <= clipped.top || !point_in_rect(&clipped, point) {
                continue;
            }
            let entry_index = self.quick_navigation_app_result_indices[i];
            if entry_index >= self.quick_navigation_app_entries.len() {
                return None;
            }
            return Some(&self.quick_navigation_app_entries[entry_index]);
        }
        None
    }

    /// Legacy `FindDockItemIndexForQuickNavigationApp`.
    pub(crate) fn find_dock_item_index_for_quick_navigation_app(
        &mut self,
        entry: &QuickNavigationAppEntry,
    ) -> usize {
        let parsing_key = to_upper_invariant(&entry.parsing_name);
        if !parsing_key.is_empty() {
            if let Some(direct) = self.find_item_index_by_key(&parsing_key) {
                if direct < self.items.len() {
                    return direct;
                }
            }
            for (i, item) in self.items.iter().enumerate() {
                if to_upper_invariant(&item.parsing_name) == parsing_key {
                    return i;
                }
            }
        }

        let mut app_user_model_id = parsing_key.clone();
        const APPS_FOLDER_MARKER: &str = "APPSFOLDER\\";
        if let Some(position) = app_user_model_id.rfind(APPS_FOLDER_MARKER) {
            app_user_model_id = app_user_model_id[position + APPS_FOLDER_MARKER.len()..].to_owned();
        }

        let mut candidates = Vec::new();
        self.candidates_for_dock_item(&mut candidates);
        for item_index in self.get_frequent_dock_item_indices() {
            if !candidates.contains(&item_index) {
                candidates.push(item_index);
            }
        }

        let mut name_match = usize::MAX;
        let mut name_match_ambiguous = false;
        for i in candidates {
            let identity = self.resolve_dock_app_identity(i);
            if identity.kind == crate::app::desktop_app::DockAppIdentityKind::Applications
                && !app_user_model_id.is_empty()
                && identity.app_user_model_id == app_user_model_id
            {
                return i;
            }
            if identity.kind != crate::app::desktop_app::DockAppIdentityKind::None
                && !entry.name.is_empty()
                && self.items[i].name.eq_ignore_ascii_case(&entry.name)
            {
                if name_match != usize::MAX {
                    name_match_ambiguous = true;
                }
                name_match = i;
            }
        }
        if name_match_ambiguous {
            usize::MAX
        } else {
            name_match
        }
    }

    fn candidates_for_dock_item(&self, candidates: &mut Vec<usize>) {
        for dock_entry in &self.dock_entries {
            if dock_entry.entry_type != DockEntryType::DesktopItem {
                continue;
            }
            if let Some(item_index) = self.find_item_index_by_key(&dock_entry.reference) {
                if item_index < self.items.len() {
                    candidates.push(item_index);
                }
            }
        }
    }

    /// Legacy `LaunchQuickNavigationAppEntry`.
    pub(crate) fn launch_quick_navigation_app_entry(
        &mut self,
        entry: &QuickNavigationAppEntry,
    ) -> bool {
        if entry.absolute_pidl.get().is_null() {
            return false;
        }
        let launch_pidl = crate::types::Pidl::new(unsafe { ILClone(entry.absolute_pidl.get()) });
        if launch_pidl.get().is_null() {
            return false;
        }
        let dock_item_index = self.find_dock_item_index_for_quick_navigation_app(entry);
        let was_closed = dock_item_index < self.items.len()
            && self.get_dock_window_visual_state(dock_item_index) == DockWindowVisualState::Closed;
        let mut sei = windows::Win32::UI::Shell::SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<windows::Win32::UI::Shell::SHELLEXECUTEINFOW>() as u32,
            fMask: windows::Win32::UI::Shell::SEE_MASK_IDLIST,
            lpIDList: launch_pidl.get().cast(),
            nShow: windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: `sei` is fully initialized and the PIDL stays alive.
        if unsafe { windows::Win32::UI::Shell::ShellExecuteExW(&mut sei) }.is_err() {
            return false;
        }
        if dock_item_index < self.items.len() {
            self.record_dock_item_usage(dock_item_index);
            if was_closed {
                self.start_dock_launch_bounce(dock_item_index);
            }
        }
        true
    }

    /// Legacy `CloseQuickNavigationThenLaunchApp`.
    pub(crate) fn close_quick_navigation_then_launch_app(
        &mut self,
        entry: &QuickNavigationAppEntry,
    ) -> bool {
        if entry.absolute_pidl.get().is_null() {
            return false;
        }
        let cloned = unsafe { ILClone(entry.absolute_pidl.get()) };
        if cloned.is_null() {
            return false;
        }
        let pending = QuickNavigationAppEntry {
            name: entry.name.clone(),
            parsing_name: entry.parsing_name.clone(),
            absolute_pidl: crate::types::Pidl::new(cloned),
            system_icon_index: entry.system_icon_index,
        };
        self.close_quick_navigation_then(Box::new(move |app| {
            let _ = app.launch_quick_navigation_app_entry(&pending);
        }));
        true
    }

    /// Legacy `GetQuickNavigationVisibleAppResultCount`.
    #[must_use]
    pub(crate) fn get_quick_navigation_visible_app_result_count(&self) -> usize {
        if self.quick_navigation_apps_expanded {
            return self.quick_navigation_app_result_indices.len();
        }
        self.quick_navigation_app_result_indices
            .len()
            .min(QUICK_NAVIGATION_APP_COLLAPSED_RESULT_COUNT)
    }

    /// Legacy `HasQuickNavigationAppExpandButton`.
    #[must_use]
    pub(crate) fn has_quick_navigation_app_expand_button(&self) -> bool {
        !self.quick_navigation_apps_expanded
            && self.quick_navigation_app_result_indices.len() > QUICK_NAVIGATION_APP_COLLAPSED_RESULT_COUNT
    }

    /// Legacy `TryExpandQuickNavigationAppsAtPoint`.
    pub(crate) fn try_expand_quick_navigation_apps_at_point(&mut self, point: POINT) -> bool {
        if !self.quick_navigation_open
            || self.get_quick_navigation_effective_search_text().is_empty()
            || !self.has_quick_navigation_app_expand_button()
        {
            return false;
        }
        let overlay = self.quick_navigation_rect;
        let content = self.get_quick_navigation_content_rect(overlay);
        if !point_in_rect(&content, point) {
            return false;
        }
        let columns = self.get_quick_navigation_column_count(overlay);
        let desktop_count = self.get_quick_navigation_entries().len() as i32;
        let desktop_rows = if desktop_count == 0 {
            0
        } else {
            (desktop_count + columns - 1) / columns
        };
        let header_h = self.quick_nav_scale(28);
        let gap = self.quick_nav_scale(8);
        let row_h = self.quick_nav_scale(46);
        let desktop_grid_h = quick_navigation_rows_height(
            desktop_rows,
            self.quick_nav_scale(QUICK_NAVIGATION_CELL_HEIGHT),
            self.quick_nav_scale(QUICK_NAVIGATION_ITEM_ROW_GAP),
        );
        let button_top = content.top + header_h + gap + desktop_grid_h + gap + header_h + gap
            + self.get_quick_navigation_visible_app_result_count() as i32 * row_h
            - self.quick_navigation_scroll_offset;
        let button_rect = make_rect(
            content.left + self.quick_nav_scale(8),
            button_top,
            content.right - self.quick_nav_scale(12),
            button_top + row_h,
        );
        let clipped = RECT {
            top: button_rect.top.max(content.top),
            bottom: button_rect.bottom.min(content.bottom),
            ..button_rect
        };
        if clipped.bottom <= clipped.top || !point_in_rect(&clipped, point) {
            return false;
        }
        self.quick_navigation_apps_expanded = true;
        let max_scroll = self.get_quick_navigation_max_scroll_offset(self.quick_navigation_rect);
        self.quick_navigation_scroll_offset = self.quick_navigation_scroll_offset.clamp(0, max_scroll);
        self.invalidate_quick_navigation_window(false);
        true
    }

    /// Legacy `HasQuickNavigationEverythingLoadMoreButton`.
    #[must_use]
    pub(crate) fn has_quick_navigation_everything_load_more_button(&self) -> bool {
        self.everything_search_available
            && self.quick_navigation_everything_has_more
            && !self.quick_navigation_everything_results.is_empty()
            && !self.get_quick_navigation_effective_search_text().is_empty()
    }

    /// Legacy `TryLoadMoreQuickNavigationEverythingResultsAtPoint`.
    pub(crate) fn try_load_more_quick_navigation_everything_results_at_point(
        &mut self,
        point: POINT,
    ) -> bool {
        if !self.quick_navigation_open || !self.has_quick_navigation_everything_load_more_button() {
            return false;
        }
        let overlay = self.quick_navigation_rect;
        let content = self.get_quick_navigation_content_rect(overlay);
        if !point_in_rect(&content, point) {
            return false;
        }
        let columns = self.get_quick_navigation_column_count(overlay);
        let desktop_count = self.get_quick_navigation_entries().len() as i32;
        let desktop_rows = if desktop_count == 0 {
            0
        } else {
            (desktop_count + columns - 1) / columns
        };
        let header_h = self.quick_nav_scale(28);
        let gap = self.quick_nav_scale(8);
        let row_h = self.quick_nav_scale(46);
        let visible_app_count = self.get_quick_navigation_visible_app_result_count();
        let desktop_grid_h = quick_navigation_rows_height(
            desktop_rows,
            self.quick_nav_scale(QUICK_NAVIGATION_CELL_HEIGHT),
            self.quick_nav_scale(QUICK_NAVIGATION_ITEM_ROW_GAP),
        );
        let app_section_height = if self.quick_navigation_app_result_indices.is_empty() {
            0
        } else {
            header_h + gap
                + visible_app_count as i32 * row_h
                + if self.has_quick_navigation_app_expand_button() { row_h } else { 0 }
                + gap
        };
        let button_top = content.top + header_h + gap + desktop_grid_h + gap + app_section_height
            + header_h + gap
            + self.quick_navigation_everything_results.len() as i32 * row_h
            - self.quick_navigation_scroll_offset;
        let button_rect = make_rect(
            content.left + self.quick_nav_scale(8),
            button_top,
            content.right - self.quick_nav_scale(12),
            button_top + row_h,
        );
        let clipped = RECT {
            top: button_rect.top.max(content.top),
            bottom: button_rect.bottom.min(content.bottom),
            ..button_rect
        };
        if clipped.bottom <= clipped.top || !point_in_rect(&clipped, point) {
            return false;
        }
        let old_result_count = self.quick_navigation_everything_results.len() as i32;
        let button_top_before = button_rect.top;
        let max_limit = u32::MAX;
        if self.quick_navigation_everything_result_limit
            > max_limit - QUICK_NAVIGATION_EVERYTHING_RESULT_BATCH_SIZE
        {
            self.quick_navigation_everything_result_limit = max_limit;
        } else {
            self.quick_navigation_everything_result_limit += QUICK_NAVIGATION_EVERYTHING_RESULT_BATCH_SIZE;
        }
        let apps_expanded = self.quick_navigation_apps_expanded;
        self.refresh_quick_navigation_everything_results();
        self.quick_navigation_apps_expanded = apps_expanded;
        let max_scroll = self.get_quick_navigation_max_scroll_offset(self.quick_navigation_rect);
        if self.quick_navigation_everything_results.len() as i32 > old_result_count {
            let new_desktop_count = self.get_quick_navigation_entries().len() as i32;
            let new_desktop_rows = if new_desktop_count == 0 {
                0
            } else {
                (new_desktop_count + columns - 1) / columns
            };
            let new_visible_app_count = self.get_quick_navigation_visible_app_result_count();
            let new_desktop_grid_h = quick_navigation_rows_height(
                new_desktop_rows,
                self.quick_nav_scale(QUICK_NAVIGATION_CELL_HEIGHT),
                self.quick_nav_scale(QUICK_NAVIGATION_ITEM_ROW_GAP),
            );
            let new_app_section_height = if self.quick_navigation_app_result_indices.is_empty() {
                0
            } else {
                header_h + gap
                    + new_visible_app_count as i32 * row_h
                    + if self.has_quick_navigation_app_expand_button() { row_h } else { 0 }
                    + gap
            };
            let first_new_row_top = content.top + header_h + gap + new_desktop_grid_h + gap
                + new_app_section_height
                + header_h
                + gap
                + old_result_count * row_h;
            self.quick_navigation_scroll_offset =
                (first_new_row_top - button_top_before).clamp(0, max_scroll);
        } else {
            self.quick_navigation_scroll_offset = self.quick_navigation_scroll_offset.clamp(0, max_scroll);
        }
        self.invalidate_quick_navigation_window(false);
        true
    }

    /// Legacy `TryGetQuickNavigationEverythingEntryAtPoint`.
    #[must_use]
    pub(crate) fn try_get_quick_navigation_everything_entry_at_point(
        &self,
        point: POINT,
    ) -> Option<QuickNavigationEverythingEntry> {
        if !self.quick_navigation_open || self.get_quick_navigation_effective_search_text().is_empty() {
            return None;
        }
        let overlay = self.quick_navigation_rect;
        let content = self.get_quick_navigation_content_rect(overlay);
        if !point_in_rect(&content, point) {
            return None;
        }
        let columns = self.get_quick_navigation_column_count(overlay);
        let desktop_count = self.get_quick_navigation_entries().len() as i32;
        let desktop_rows = if desktop_count == 0 {
            0
        } else {
            (desktop_count + columns - 1) / columns
        };
        let header_h = self.quick_nav_scale(28);
        let gap = self.quick_nav_scale(8);
        let row_h = self.quick_nav_scale(46);
        let visible_app_count = self.get_quick_navigation_visible_app_result_count();
        let desktop_grid_h = quick_navigation_rows_height(
            desktop_rows,
            self.quick_nav_scale(QUICK_NAVIGATION_CELL_HEIGHT),
            self.quick_nav_scale(QUICK_NAVIGATION_ITEM_ROW_GAP),
        );
        let app_section_height = if self.quick_navigation_app_result_indices.is_empty() {
            0
        } else {
            header_h + gap
                + visible_app_count as i32 * row_h
                + if self.has_quick_navigation_app_expand_button() { row_h } else { 0 }
                + gap
        };
        let first_row_top = content.top + header_h + gap + desktop_grid_h + gap + app_section_height
            + header_h
            + gap
            - self.quick_navigation_scroll_offset;
        for i in 0..self.quick_navigation_everything_results.len() {
            let row_top = first_row_top + i as i32 * row_h;
            let item_rect = make_rect(
                content.left + self.quick_nav_scale(8),
                row_top,
                content.right - self.quick_nav_scale(12),
                row_top + row_h,
            );
            let clipped = RECT {
                top: item_rect.top.max(content.top),
                bottom: item_rect.bottom.min(content.bottom),
                ..item_rect
            };
            if clipped.bottom <= clipped.top || !point_in_rect(&clipped, point) {
                continue;
            }
            return Some(self.quick_navigation_everything_results[i].clone());
        }
        None
    }

    /// Legacy `GetQuickNavigationKeyboardTargets`.
    #[must_use]
    pub(crate) fn get_quick_navigation_keyboard_targets(&self) -> Vec<QuickNavigationKeyboardTarget> {
        let mut targets = Vec::new();
        if !self.quick_navigation_open {
            return targets;
        }
        let overlay = self.quick_navigation_rect;
        let content = self.get_quick_navigation_content_rect(overlay);
        let entries = self.get_quick_navigation_entries();
        targets.reserve(
            entries.len()
                + self.get_quick_navigation_visible_app_result_count()
                + self.quick_navigation_everything_results.len()
                + 2,
        );
        for i in 0..entries.len() {
            targets.push(QuickNavigationKeyboardTarget {
                kind: QuickNavigationKeyboardTargetKind::Item,
                index: i,
                rect: self.get_quick_navigation_item_rect(overlay, i),
            });
        }
        if self.get_quick_navigation_effective_search_text().is_empty() {
            return targets;
        }
        let columns = self.get_quick_navigation_column_count(overlay).max(1);
        let desktop_rows = if entries.is_empty() {
            0
        } else {
            (entries.len() as i32 + columns - 1) / columns
        };
        let header_height = self.quick_nav_scale(28);
        let gap = self.quick_nav_scale(8);
        let row_height = self.quick_nav_scale(46);
        let desktop_grid_height = quick_navigation_rows_height(
            desktop_rows,
            self.quick_nav_scale(QUICK_NAVIGATION_CELL_HEIGHT),
            self.quick_nav_scale(QUICK_NAVIGATION_ITEM_ROW_GAP),
        );
        let app_header_top = content.top + header_height + gap + desktop_grid_height + gap
            - self.quick_navigation_scroll_offset;
        let mut everything_header_top = app_header_top;
        if !self.quick_navigation_app_result_indices.is_empty() {
            let visible_app_count = self.get_quick_navigation_visible_app_result_count();
            let app_rows_top = app_header_top + header_height + gap;
            for i in 0..visible_app_count {
                let top = app_rows_top + i as i32 * row_height;
                targets.push(QuickNavigationKeyboardTarget {
                    kind: QuickNavigationKeyboardTargetKind::App,
                    index: i,
                    rect: make_rect(
                        content.left + self.quick_nav_scale(8),
                        top,
                        content.right - self.quick_nav_scale(12),
                        top + row_height,
                    ),
                });
            }
            let mut app_rows_height = visible_app_count as i32 * row_height;
            if self.has_quick_navigation_app_expand_button() {
                let top = app_rows_top + app_rows_height;
                targets.push(QuickNavigationKeyboardTarget {
                    kind: QuickNavigationKeyboardTargetKind::ExpandApps,
                    index: 0,
                    rect: make_rect(
                        content.left + self.quick_nav_scale(8),
                        top,
                        content.right - self.quick_nav_scale(12),
                        top + row_height,
                    ),
                });
                app_rows_height += row_height;
            }
            everything_header_top = app_rows_top + app_rows_height + gap;
        }
        let everything_rows_top = everything_header_top + header_height + gap;
        for i in 0..self.quick_navigation_everything_results.len() {
            let top = everything_rows_top + i as i32 * row_height;
            targets.push(QuickNavigationKeyboardTarget {
                kind: QuickNavigationKeyboardTargetKind::Everything,
                index: i,
                rect: make_rect(
                    content.left + self.quick_nav_scale(8),
                    top,
                    content.right - self.quick_nav_scale(12),
                    top + row_height,
                ),
            });
        }
        if self.has_quick_navigation_everything_load_more_button() {
            let top = everything_rows_top
                + self.quick_navigation_everything_results.len() as i32 * row_height;
            targets.push(QuickNavigationKeyboardTarget {
                kind: QuickNavigationKeyboardTargetKind::LoadMoreEverything,
                index: 0,
                rect: make_rect(
                    content.left + self.quick_nav_scale(8),
                    top,
                    content.right - self.quick_nav_scale(12),
                    top + row_height,
                ),
            });
        }
        targets
    }

    /// Legacy `IsQuickNavigationKeyboardTarget`.
    #[must_use]
    pub(crate) fn is_quick_navigation_keyboard_target(
        &self,
        kind: QuickNavigationKeyboardTargetKind,
        index: usize,
    ) -> bool {
        self.quick_navigation_keyboard_target_kind == kind
            && self.quick_navigation_keyboard_target_index == index
    }

    /// Legacy `ResetQuickNavigationKeyboardTarget`.
    pub(crate) fn reset_quick_navigation_keyboard_target(&mut self) {
        self.quick_navigation_keyboard_target_kind = QuickNavigationKeyboardTargetKind::None;
        self.quick_navigation_keyboard_target_index = 0;
    }

    /// Legacy `EnsureQuickNavigationKeyboardTargetVisible`.
    pub(crate) fn ensure_quick_navigation_keyboard_target_visible(&mut self, target_rect: RECT) {
        let content = self.get_quick_navigation_content_rect(self.quick_navigation_rect);
        let margin = self.quick_nav_scale(4);
        if target_rect.top < content.top + margin {
            self.quick_navigation_scroll_offset -= content.top + margin - target_rect.top;
        } else if target_rect.bottom > content.bottom - margin {
            self.quick_navigation_scroll_offset += target_rect.bottom - (content.bottom - margin);
        }
        let max_scroll = self.get_quick_navigation_max_scroll_offset(self.quick_navigation_rect);
        self.quick_navigation_scroll_offset = self.quick_navigation_scroll_offset.clamp(0, max_scroll);
    }

    /// Legacy `HandleQuickNavigationKeyboardInput`.
    pub(crate) fn handle_quick_navigation_keyboard_input(&mut self, key: WPARAM) -> bool {
        if self.quick_navigation_initial_jump_open {
            return self.handle_quick_navigation_initial_jump_keyboard_input(key);
        }
        let key_code = key.0 as u32;
        let direction_key = key_code == VK_LEFT.0 as u32
            || key_code == VK_RIGHT.0 as u32
            || key_code == VK_UP.0 as u32
            || key_code == VK_DOWN.0 as u32;
        if !self.quick_navigation_open || (!direction_key && key_code != VK_RETURN.0 as u32) {
            return false;
        }
        let mut targets = self.get_quick_navigation_keyboard_targets();
        if targets.is_empty() {
            return true;
        }
        fn find_current(
            app: &DesktopApp,
            targets: &[QuickNavigationKeyboardTarget],
        ) -> usize {
            for (i, target) in targets.iter().enumerate() {
                if app.is_quick_navigation_keyboard_target(target.kind, target.index) {
                    return i;
                }
            }
            usize::MAX
        }
        let mut current = find_current(self, &targets);
        if key_code == VK_RETURN.0 as u32 {
            if current >= targets.len() {
                current = 0;
            }
            self.quick_navigation_keyboard_target_kind = targets[current].kind;
            self.quick_navigation_keyboard_target_index = targets[current].index;
            self.ensure_quick_navigation_keyboard_target_visible(targets[current].rect);
            targets = self.get_quick_navigation_keyboard_targets();
            current = find_current(self, &targets);
            if current >= targets.len() {
                return true;
            }
            let rect = targets[current].rect;
            let point = POINT {
                x: (rect.left + rect.right) / 2,
                y: (rect.top + rect.bottom) / 2,
            };
            self.reset_quick_navigation_keyboard_target();
            return self.handle_quick_navigation_click(point);
        }
        let next = if current >= targets.len() {
            if key_code == VK_LEFT.0 as u32 || key_code == VK_UP.0 as u32 {
                targets.len() - 1
            } else {
                0
            }
        } else {
            let current_rect = targets[current].rect;
            let current_x = (i64::from(current_rect.left) + i64::from(current_rect.right)) / 2;
            let current_y = (i64::from(current_rect.top) + i64::from(current_rect.bottom)) / 2;
            let mut best_score = i64::MAX;
            let mut best = usize::MAX;
            for (i, target) in targets.iter().enumerate() {
                if i == current {
                    continue;
                }
                let candidate_rect = target.rect;
                let candidate_x = (i64::from(candidate_rect.left) + i64::from(candidate_rect.right)) / 2;
                let candidate_y = (i64::from(candidate_rect.top) + i64::from(candidate_rect.bottom)) / 2;
                let dx = candidate_x - current_x;
                let dy = candidate_y - current_y;
                let in_direction = (key_code == VK_LEFT.0 as u32 && dx < 0)
                    || (key_code == VK_RIGHT.0 as u32 && dx > 0)
                    || (key_code == VK_UP.0 as u32 && dy < 0)
                    || (key_code == VK_DOWN.0 as u32 && dy > 0);
                if !in_direction {
                    continue;
                }
                let horizontal = key_code == VK_LEFT.0 as u32 || key_code == VK_RIGHT.0 as u32;
                let primary = if horizontal { dx.abs() } else { dy.abs() };
                let secondary = if horizontal { dy.abs() } else { dx.abs() };
                if primary * 2 < secondary {
                    continue;
                }
                let score = primary * 4 + secondary;
                if score < best_score {
                    best_score = score;
                    best = i;
                }
            }
            let mut next = current;
            if best < targets.len() {
                next = best;
            } else if (key_code == VK_LEFT.0 as u32 || key_code == VK_UP.0 as u32) && current > 0 {
                next = current - 1;
            } else if (key_code == VK_RIGHT.0 as u32 || key_code == VK_DOWN.0 as u32)
                && current + 1 < targets.len()
            {
                next = current + 1;
            }
            next
        };
        self.quick_navigation_keyboard_target_kind = targets[next].kind;
        self.quick_navigation_keyboard_target_index = targets[next].index;
        self.ensure_quick_navigation_keyboard_target_visible(targets[next].rect);
        self.invalidate_quick_navigation_window(false);
        true
    }

    /// Legacy `GetQuickNavigationContentHeight`.
    #[must_use]
    pub(crate) fn get_quick_navigation_content_height(&self, overlay: RECT) -> i32 {
        let content = self.get_quick_navigation_content_rect(overlay);
        let columns = self.get_quick_navigation_column_count(overlay);
        let model = self.build_quick_navigation_content_model();
        let desktop_count = model.entries.len() as i32;
        let desktop_rows = if desktop_count == 0 {
            0
        } else {
            (desktop_count + columns - 1) / columns
        };
        if self.get_quick_navigation_effective_search_text().is_empty() {
            if model.is_sectioned() {
                let counts: Vec<usize> = model.sections.iter().map(|section| section.entry_count).collect();
                let layouts = quick_navigation_rules::build_section_layouts(
                    &counts,
                    columns,
                    self.quick_nav_scale(QUICK_NAVIGATION_CELL_HEIGHT),
                    self.quick_nav_scale(QUICK_NAVIGATION_ITEM_ROW_GAP),
                    self.quick_nav_scale(28),
                    self.quick_nav_scale(8),
                    self.quick_nav_scale(12),
                );
                return quick_navigation_rules::sectioned_content_height(
                    &layouts,
                    self.quick_nav_scale(12),
                );
            }
            let rows = if desktop_count == 0 { 1 } else { desktop_rows };
            return quick_navigation_rows_height(
                rows,
                self.quick_nav_scale(QUICK_NAVIGATION_CELL_HEIGHT),
                self.quick_nav_scale(QUICK_NAVIGATION_ITEM_ROW_GAP),
            );
        }
        let header_h = self.quick_nav_scale(28);
        let gap = self.quick_nav_scale(8);
        let row_h = self.quick_nav_scale(46);
        let desktop_grid_h = quick_navigation_rows_height(
            desktop_rows,
            self.quick_nav_scale(QUICK_NAVIGATION_CELL_HEIGHT),
            self.quick_nav_scale(QUICK_NAVIGATION_ITEM_ROW_GAP),
        );
        let mut height = header_h + gap + desktop_grid_h + gap;
        if !self.quick_navigation_app_result_indices.is_empty() {
            height += header_h
                + gap
                + self.get_quick_navigation_visible_app_result_count() as i32 * row_h
                + if self.has_quick_navigation_app_expand_button() { row_h } else { 0 }
                + gap;
        }
        height += header_h + gap
            + self.quick_navigation_everything_results.len() as i32 * row_h
            + if self.has_quick_navigation_everything_load_more_button() { row_h } else { 0 }
            + self.quick_nav_scale(8);
        height.max((content.bottom - content.top).max(1))
    }

    /// Legacy `GetQuickNavigationMaxScrollOffset`.
    #[must_use]
    pub(crate) fn get_quick_navigation_max_scroll_offset(&self, overlay: RECT) -> i32 {
        let content = self.get_quick_navigation_content_rect(overlay);
        let content_height = self.get_quick_navigation_content_height(overlay);
        let visible_height = (content.bottom - content.top).max(1);
        (content_height - visible_height).max(0)
    }

    /// Legacy `GetQuickNavigationScrollbarGeometry`.
    pub(crate) fn get_quick_navigation_scrollbar_geometry(
        &self,
        overlay: RECT,
    ) -> Option<(RECT, RECT, i32, i32)> {
        let content = self.get_quick_navigation_content_rect(overlay);
        let content_height = self.get_quick_navigation_content_height(overlay);
        let visible_height = (content.bottom - content.top).max(1);
        if content_height <= visible_height {
            return Some((RECT::default(), RECT::default(), 0, content_height));
        }
        let track_w = self.quick_nav_scale(5);
        let track = make_rect(
            content.right - track_w - self.quick_nav_scale(2),
            content.top + self.quick_nav_scale(4),
            content.right - self.quick_nav_scale(2),
            content.bottom - self.quick_nav_scale(4),
        );
        let track_h = (track.bottom - track.top).max(1);
        let thumb_h = (visible_height * track_h / content_height)
            .clamp(self.quick_nav_scale(20), track_h);
        let max_scroll = (content_height - visible_height).max(1);
        let thumb_top = track.top
            + self.quick_navigation_scroll_offset * (track_h - thumb_h) / max_scroll;
        let thumb = make_rect(track.left, thumb_top, track.right, thumb_top + thumb_h);
        Some((track, thumb, max_scroll, content_height))
    }
}
