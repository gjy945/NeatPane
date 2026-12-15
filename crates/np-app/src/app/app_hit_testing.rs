//! Port of the legacy `src/app/app_hit_testing.cpp`.

use windows::Win32::Foundation::{POINT, RECT};

use crate::app::desktop_app::DesktopApp;
use crate::app::grid_geometry::find_grid_page;
use crate::personalization::PersonalizationSettings;
use crate::types::{DesktopWidget, DesktopWidgetType};
use crate::utils::{scale_widget_cu, to_upper_invariant};
use crate::widget_spacing_rules::{effective_component_edge_gap, scaled_component_inset};
use crate::widgets::widget_base::WidgetHit;
use crate::widgets::widget_chrome_rules::bottom_bar_side_inset;

fn pt_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

impl DesktopApp {
    /// Legacy `HitTestItem`: desktop item index under the point.
    #[must_use]
    pub(crate) fn hit_test_item(&self, pt: POINT) -> i32 {
        self.hit_test_icon(pt).map_or(-1, |index| index as i32)
    }

    /// Legacy `HitTestIcon`: desktop item index under the point.
    #[must_use]
    pub(crate) fn hit_test_icon(&self, pt: POINT) -> Option<usize> {
        for index in (0..self.items.len()).rev() {
            let item = &self.items[index];
            if item.bounds.right <= item.bounds.left || item.bounds.bottom <= item.bounds.top {
                continue;
            }
            if !item.layout_key.is_empty()
                && self
                    .collected_keys_cache
                    .contains(&to_upper_invariant(&item.layout_key))
            {
                continue;
            }
            let selection = self.get_item_selection_rect(item.bounds, item.selected);
            if pt_in_rect(&selection, pt) {
                return Some(index);
            }
        }
        None
    }

    /// Legacy `selectedWidgetPackageProvider_`: package id when exactly one
    /// selected widget is a Lua script.
    #[must_use]
    pub(crate) fn selected_lua_widget_package_id(&self) -> String {
        let mut selected_package_id = String::new();
        let mut selected_count = 0;
        for widget in &self.widgets {
            if !widget.selected {
                continue;
            }
            selected_count += 1;
            if widget.widget_type == DesktopWidgetType::LuaScript {
                selected_package_id = widget.package_id.clone();
            }
        }
        if selected_count == 1 {
            selected_package_id
        } else {
            String::new()
        }
    }

    /// Legacy widget-engine invalidate callback: repaint the open Lua panel
    /// and the widget frame the script belongs to.
    pub(crate) fn invalidate_lua_widget_region(&mut self, widget_id: &str) {
        if self.hwnd.0.is_null() {
            return;
        }
        let mut invalidated = false;
        if self.lua_widget_panel_request.widget_id == widget_id
            && !self.lua_widget_panel_animation.is_hidden()
        {
            let mut dirty = self.get_lua_widget_panel_rect();
            crate::app::app_rename_editor::inflate_rect(&mut dirty, 3, 3);
            // SAFETY: plain invalidation inside the app-owned overlay.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                    Some(self.hwnd),
                    Some(&dirty),
                    false,
                );
            }
            invalidated = true;
        }
        if let Some(widget) = self
            .widgets
            .iter()
            .find(|widget| {
                widget.id == widget_id && widget.widget_type == DesktopWidgetType::LuaScript
            })
        {
            if self.custom_desktop_visible
                && (!self.desktop_icons_hidden || widget.keep_when_desktop_hidden)
            {
                let mut dirty = self.get_standalone_widget_frame_rect(widget);
                if !crate::utils::is_rect_empty_rect(&dirty) {
                    crate::app::app_rename_editor::inflate_rect(&mut dirty, 3, 3);
                    // SAFETY: plain invalidation inside the app-owned overlay.
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(self.hwnd),
                            Some(&dirty),
                            false,
                        );
                    }
                }
            }
            return;
        }
        if !invalidated && self.custom_desktop_visible {
            // SAFETY: plain invalidation of the app-owned overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    /// Legacy `GetWidgetCellScale`.
    #[must_use]
    pub(crate) fn get_widget_cell_scale(widget: &DesktopWidget) -> f32 {
        widget.cell_scale
    }

    /// Legacy `GetStandaloneWidgetFrameRect`.
    #[must_use]
    pub(crate) fn get_standalone_widget_frame_rect(&self, widget: &DesktopWidget) -> RECT {
        let mut rect = widget.bounds;
        let cell_scale = Self::get_widget_cell_scale(widget);
        if let Some(page) = find_grid_page(&self.grid_pages, &widget.grid_cell.page_id) {
            let half_gap_x = scale_widget_cu(2.0, cell_scale).max(page.gap_x / 2);
            let half_gap_y = scale_widget_cu(2.0, cell_scale).max(page.gap_y / 2);
            rect.left -= half_gap_x;
            rect.top -= half_gap_y;
            rect.right += half_gap_x;
            rect.bottom += half_gap_y;
        }
        let inset = scaled_component_inset(cell_scale, self.component_spacing_scale);
        if rect.right - rect.left > inset * 4 && rect.bottom - rect.top > inset * 4 {
            rect.left += inset;
            rect.top += inset;
            rect.right -= inset;
            rect.bottom -= inset;
        }
        rect
    }

    /// Legacy `GetStandaloneWidgetMoveHandleRect`.
    #[must_use]
    pub(crate) fn get_standalone_widget_move_handle_rect(&self, widget: &DesktopWidget) -> RECT {
        let frame = self.get_standalone_widget_frame_rect(widget);
        let cell_scale = Self::get_widget_cell_scale(widget);
        let personalization = self
            .settings_window
            .as_ref()
            .map(|window| window.personalization_.clone())
            .unwrap_or_default();
        let handle_height = scale_widget_cu(personalization.bar_height, cell_scale);
        let side_inset = bottom_bar_side_inset(
            scale_widget_cu(personalization.corner_radius, cell_scale),
            handle_height,
            scale_widget_cu(4.0, cell_scale),
            scale_widget_cu(2.0, cell_scale),
        );
        let max_side_inset = ((frame.right - frame.left - 1) / 2).max(0);
        let clamped_side_inset = side_inset.min(max_side_inset);
        RECT {
            left: frame.left + clamped_side_inset,
            top: frame
                .top
                .max(frame.bottom - handle_height - scale_widget_cu(2.0, cell_scale)),
            right: frame.right - clamped_side_inset,
            bottom: frame.bottom - scale_widget_cu(2.0, cell_scale),
        }
    }

    /// Legacy `GetStandaloneWidgetResizeHandleRect`.
    #[must_use]
    pub(crate) fn get_standalone_widget_resize_handle_rect(&self, widget: &DesktopWidget) -> RECT {
        let handle = self.get_standalone_widget_move_handle_rect(widget);
        let bar_height = self
            .settings_window
            .as_ref()
            .map_or(24.0, |window| window.personalization_.bar_height);
        let handle_width = scale_widget_cu(bar_height, Self::get_widget_cell_scale(widget));
        RECT {
            left: handle.left.max(handle.right - handle_width),
            top: handle.top,
            right: handle.right,
            bottom: handle.bottom,
        }
    }

    /// Legacy `HitTestStandaloneWidget`.
    #[must_use]
    pub(crate) fn hit_test_standalone_widget(
        &self,
        widget_index: usize,
        pt: POINT,
    ) -> WidgetHit {
        let Some(widget) = self.widgets.get(widget_index) else {
            return WidgetHit::None;
        };
        if self.desktop_icons_hidden && !widget.keep_when_desktop_hidden {
            return WidgetHit::None;
        }
        if widget.widget_type != DesktopWidgetType::LuaScript {
            return WidgetHit::None;
        }
        let frame = self.get_standalone_widget_frame_rect(widget);
        if !pt_in_rect(&frame, pt) {
            return WidgetHit::None;
        }
        let resize = self.get_standalone_widget_resize_handle_rect(widget);
        if pt_in_rect(&resize, pt) {
            return WidgetHit::ResizeHandle;
        }
        let move_handle = self.get_standalone_widget_move_handle_rect(widget);
        if pt_in_rect(&move_handle, pt) {
            return WidgetHit::MoveHandle;
        }
        WidgetHit::Content
    }

    /// Legacy `HitTestStandaloneWidgetIndex`.
    #[must_use]
    pub(crate) fn hit_test_standalone_widget_index(&self, pt: POINT) -> Option<usize> {
        (0..self.widgets.len())
            .rev()
            .find(|&index| self.hit_test_standalone_widget(index, pt) != WidgetHit::None)
    }

    /// Legacy `GetComponentEdgeMargin` predicate helper for standalone frames.
    #[must_use]
    pub(crate) fn standalone_widget_edge_margin(&self, cell_scale: f32) -> i32 {
        effective_component_edge_gap(0, 0, cell_scale, self.component_spacing_scale)
    }
}

/// Default personalization when no settings window exists.
pub(crate) fn default_personalization() -> PersonalizationSettings {
    PersonalizationSettings::default()
}
