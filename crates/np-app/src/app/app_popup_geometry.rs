//! Port of the legacy `app_popup_geometry.cpp` module: collection-popup and
//! Dock folder popup model lookup, geometry and animation-cache preparation.

use windows::Win32::Foundation::{POINT, RECT};

use crate::app::desktop_app::DesktopApp;
use crate::collection_popup_layout::{preferred_column_count, required_row_count};
use crate::constants::{
    CELL_WIDTH, COLLECTION_POPUP_BOTTOM_PADDING, COLLECTION_POPUP_GAP_X, COLLECTION_POPUP_GAP_Y,
    COLLECTION_POPUP_HEADER_HEIGHT, COLLECTION_POPUP_PADDING_X, MIN_CELL_HEIGHT,
};
use crate::types::{DesktopWidget, DesktopWidgetType};
use crate::utils::make_rect;

fn pt_in_rect(rect: &RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

impl DesktopApp {
    /// Legacy `GetPopupItemKeys`.
    #[must_use]
    pub(crate) fn get_popup_item_keys(widget: &DesktopWidget) -> Vec<String> {
        if widget.widget_type == DesktopWidgetType::Collection {
            widget.item_keys.clone()
        } else {
            Vec::new()
        }
    }

    /// Runtime container pointer that owns `widgets[widget_index]`.
    #[must_use]
    pub(crate) fn widget_container_ptr_for_widget_index(
        &self,
        widget_index: usize,
    ) -> Option<crate::core::container::ContainerPtr> {
        let widget = self.widgets.get(widget_index)?;
        let data_ptr = widget as *const DesktopWidget as *mut DesktopWidget;
        self.widget_container_ptrs
            .iter()
            .copied()
            .find(|&container| {
                !container.is_null()
                    && self
                        .container_widget_data
                        .get(&((container as *mut ()) as usize))
                        .is_some_and(|&data| std::ptr::addr_eq(data, data_ptr))
            })
    }

    /// Legacy `GetOpenPopupWidget`.
    #[must_use]
    pub(crate) fn get_open_popup_widget(&self) -> Option<&DesktopWidget> {
        if self.dock_folder_popup_open {
            return Some(&self.dock_folder_popup_widget);
        }
        self.widgets.get(self.popup_widget_index)
    }

    /// Mutable open popup widget.
    pub(crate) fn get_open_popup_widget_mut(&mut self) -> Option<&mut DesktopWidget> {
        if self.dock_folder_popup_open {
            return Some(&mut self.dock_folder_popup_widget);
        }
        self.widgets.get_mut(self.popup_widget_index)
    }

    /// Legacy `GetPopupItemCount`.
    #[must_use]
    pub(crate) fn get_popup_item_count(widget: &DesktopWidget) -> usize {
        if widget.widget_type == DesktopWidgetType::FolderMapping {
            widget.folder_entries.len()
        } else {
            Self::get_popup_item_keys(widget).len()
        }
    }

    /// Legacy `GetCollectionPopupRect`.
    #[must_use]
    pub(crate) fn get_collection_popup_rect(&self, widget: &DesktopWidget) -> RECT {
        let target_page_id = if self.popup_page_id.is_empty() {
            widget.grid_cell.page_id.clone()
        } else {
            self.popup_page_id.clone()
        };
        let mut page = self
            .grid_pages
            .iter()
            .find(|page| page.id == target_page_id);
        if page.is_none() && self.popup_has_anchor {
            page = self
                .grid_pages
                .iter()
                .find(|page| pt_in_rect(&page.bounds, self.popup_anchor_point));
        }
        if page.is_none() {
            page = self.grid_pages.first();
        }

        let work = page.map_or(self.layout_work_area, |page| page.work_area);
        let work_width = (work.right - work.left).max(1);
        let work_height = (work.bottom - work.top).max(1);
        let cell_w = self.get_collection_popup_cell_width();
        let cell_h = self.get_collection_popup_cell_height();
        let available_width = (work_width - 24).max(1);
        let max_width = 560.min(available_width);
        let popup_content_width = (max_width - COLLECTION_POPUP_PADDING_X * 2).max(1);
        let max_columns = ((popup_content_width + COLLECTION_POPUP_GAP_X)
            / (cell_w + COLLECTION_POPUP_GAP_X).max(1))
        .max(1);
        let item_count = Self::get_popup_item_count(widget);
        let mut columns = preferred_column_count(item_count, max_columns);
        let mut rows = required_row_count(item_count, columns);
        let max_height = (work_height - 24).max(1);
        let popup_width_for_columns = |column_count: i32| {
            COLLECTION_POPUP_PADDING_X * 2
                + column_count * cell_w
                + (column_count - 1).max(0) * COLLECTION_POPUP_GAP_X
        };
        let popup_height_for_rows = |row_count: i32| {
            COLLECTION_POPUP_HEADER_HEIGHT
                + row_count * cell_h
                + (row_count - 1).max(0) * COLLECTION_POPUP_GAP_Y
                + COLLECTION_POPUP_BOTTOM_PADDING
        };
        let mut width = popup_width_for_columns(columns);
        let mut height = popup_height_for_rows(rows);
        if item_count > 0 && height > max_height && columns < max_columns {
            columns = max_columns;
            rows = required_row_count(item_count, columns);
            width = popup_width_for_columns(columns);
            height = popup_height_for_rows(rows);
        }
        width = width.min(available_width);
        height = height.min(max_height);

        let mut left = work.left + (work_width - width) / 2;
        let mut top = work.top + (work_height - height) / 2;
        if self.popup_has_anchor {
            if self.popup_anchored_to_dock {
                match self.popup_dock_position {
                    crate::dock_settings::DockPosition::Top => {
                        left = self.popup_anchor_point.x - width / 2;
                        top = self.popup_anchor_point.y + 12;
                    }
                    crate::dock_settings::DockPosition::Left => {
                        left = self.popup_anchor_point.x + 12;
                        top = self.popup_anchor_point.y - height / 2;
                    }
                    crate::dock_settings::DockPosition::Right => {
                        left = self.popup_anchor_point.x - width - 12;
                        top = self.popup_anchor_point.y - height / 2;
                    }
                    crate::dock_settings::DockPosition::Bottom => {
                        left = self.popup_anchor_point.x - width / 2;
                        top = self.popup_anchor_point.y - height - 12;
                    }
                }
            } else {
                left = self.popup_anchor_point.x + 12;
                top = self.popup_anchor_point.y + 12;
            }
            left = left.clamp(
                work.left + 12,
                (work.left + 12).max(work.right - width - 12),
            );
            top = top.clamp(
                work.top + 12,
                (work.top + 12).max(work.bottom - height - 12),
            );
        }
        make_rect(left, top, left + width, top + height)
    }

    /// Legacy `GetCollectionPopupContentRect`.
    #[must_use]
    pub(crate) fn get_collection_popup_content_rect(popup: RECT) -> RECT {
        make_rect(
            popup.left + COLLECTION_POPUP_PADDING_X,
            popup.top + COLLECTION_POPUP_HEADER_HEIGHT,
            popup.right - COLLECTION_POPUP_PADDING_X,
            popup.bottom - COLLECTION_POPUP_BOTTOM_PADDING,
        )
    }

    /// Legacy `GetDockFolderPopupSortButtonRect`.
    #[must_use]
    pub(crate) fn get_dock_folder_popup_sort_button_rect(popup: RECT) -> RECT {
        let width = 104.min(72.max((popup.right - popup.left) / 3));
        make_rect(
            popup.right - 16 - width,
            popup.top + 11,
            popup.right - 16,
            popup.top + 45,
        )
    }

    /// Legacy `GetCollectionPopupColumnCount`.
    #[must_use]
    pub(crate) fn get_collection_popup_column_count(&self, popup: RECT) -> i32 {
        let content = Self::get_collection_popup_content_rect(popup);
        let cell_w = self.get_collection_popup_cell_width();
        (((content.right - content.left) + COLLECTION_POPUP_GAP_X)
            / (cell_w + COLLECTION_POPUP_GAP_X).max(1))
        .max(1)
    }

    /// Legacy `GetCollectionPopupCellWidth`.
    #[must_use]
    pub(crate) fn get_collection_popup_cell_width(&self) -> i32 {
        let mut cell_w = CELL_WIDTH;
        if let Some(page) = self
            .grid_pages
            .iter()
            .find(|page| page.id == self.popup_page_id)
        {
            cell_w = page.cell_width;
        }
        cell_w.clamp(64, CELL_WIDTH)
    }

    /// Legacy `GetCollectionPopupCellHeight`.
    #[must_use]
    pub(crate) fn get_collection_popup_cell_height(&self) -> i32 {
        let mut cell_h = MIN_CELL_HEIGHT;
        if let Some(page) = self
            .grid_pages
            .iter()
            .find(|page| page.id == self.popup_page_id)
        {
            cell_h = page.cell_height;
        }
        cell_h.clamp(84, MIN_CELL_HEIGHT)
    }

    /// Legacy `GetCollectionPopupRowCount`.
    #[must_use]
    pub(crate) fn get_collection_popup_row_count(
        &self,
        widget: &DesktopWidget,
        popup: RECT,
    ) -> i32 {
        let columns = self.get_collection_popup_column_count(popup);
        let item_count = i32::try_from(Self::get_popup_item_count(widget).max(1)).unwrap_or(1);
        (item_count + columns - 1) / columns
    }

    /// Legacy `GetCollectionPopupMaxScrollOffset`.
    #[must_use]
    pub(crate) fn get_collection_popup_max_scroll_offset(
        &self,
        widget: &DesktopWidget,
        popup: RECT,
    ) -> i32 {
        let content = Self::get_collection_popup_content_rect(popup);
        let cell_h = self.get_collection_popup_cell_height();
        let rows = self.get_collection_popup_row_count(widget, popup);
        let visible_height = (content.bottom - content.top).max(1);
        let content_height = rows * cell_h.max(1) + (rows - 1).max(0) * COLLECTION_POPUP_GAP_Y;
        (content_height - visible_height).max(0)
    }

    /// Legacy `GetCollectionPopupItemRect`.
    #[must_use]
    pub(crate) fn get_collection_popup_item_rect(&self, popup: RECT, linear_index: usize) -> RECT {
        let content = Self::get_collection_popup_content_rect(popup);
        let cell_w = self.get_collection_popup_cell_width();
        let cell_h = self.get_collection_popup_cell_height();
        let columns = self.get_collection_popup_column_count(popup).max(1);
        let column = i32::try_from(linear_index).unwrap_or(i32::MAX) % columns;
        let row = i32::try_from(linear_index).unwrap_or(i32::MAX) / columns;
        make_rect(
            content.left + column * (cell_w + COLLECTION_POPUP_GAP_X),
            content.top + row * (cell_h + COLLECTION_POPUP_GAP_Y) - self.popup_scroll_offset,
            content.left + column * (cell_w + COLLECTION_POPUP_GAP_X) + cell_w,
            content.top + row * (cell_h + COLLECTION_POPUP_GAP_Y) - self.popup_scroll_offset
                + cell_h,
        )
    }

    /// Legacy `IsCollectionPopupInteractive`.
    #[must_use]
    pub(crate) fn is_collection_popup_interactive(&self) -> bool {
        self.get_open_popup_widget().is_some() && self.popup_animation.is_interactive()
    }

    /// Legacy `DockFolderPopupSourceId` over the open popup source.
    #[must_use]
    pub(crate) fn dock_folder_popup_source_id(&self) -> Option<String> {
        if self.dock_folder_popup_open && !self.dock_folder_popup_source_id.is_empty() {
            Some(self.dock_folder_popup_source_id.clone())
        } else {
            None
        }
    }

    pub(crate) fn is_dock_folder_popup_open(&self) -> bool {
        self.dock_folder_popup_open && self.popup_animation.is_interactive()
    }

    /// Legacy `IsPointInsideOpenPopup`.
    #[must_use]
    pub(crate) fn is_point_inside_open_popup(&self, point: POINT) -> bool {
        if !self.is_collection_popup_interactive() {
            return false;
        }
        let Some(widget) = self.get_open_popup_widget() else {
            return false;
        };
        let popup = self.get_collection_popup_rect(widget);
        pt_in_rect(&popup, point)
    }

    /// Legacy `IsPointOccludedByOpenPopup`.
    #[must_use]
    pub(crate) fn is_point_occluded_by_open_popup(&self, point: POINT) -> bool {
        if self.popup_animation.is_hidden() {
            return false;
        }
        let Some(widget) = self.get_open_popup_widget() else {
            return false;
        };
        let popup = self.get_collection_popup_rect(widget);
        pt_in_rect(&popup, point)
    }

    /// Legacy `ResetCollectionPopupAnimationCache`.
    pub(crate) fn reset_collection_popup_animation_cache(&mut self) {
        if self.popup_animation_completion_token != 0 {
            self.scheduler.cancel(self.popup_animation_completion_token);
        }
        self.popup_animation_completion_token = 0;
        self.popup_animation_compositor_driven = false;
        DesktopApp::reset_composition_animation_overlay(&mut self.popup_animation_overlay);
        self.popup_animation_render_cache.reset();
        self.popup_animation_cache_rect = RECT::default();
    }

    /// Legacy `PrepareCollectionPopupAnimationCache`.
    pub(crate) fn prepare_collection_popup_animation_cache(&mut self) {
        self.reset_collection_popup_animation_cache();
        let Some(popup_rect) = self
            .get_open_popup_widget()
            .map(|open_widget| self.get_collection_popup_rect(open_widget))
        else {
            return;
        };
        let Some(device) = self.d2d_device.clone() else {
            return;
        };

        self.popup_rect = popup_rect;
        let mut cache_rect = self.popup_rect;
        crate::app::app_rename_editor::inflate_rect(&mut cache_rect, 4, 4);
        let width = (cache_rect.right - cache_rect.left).max(1) as u32;
        let height = (cache_rect.bottom - cache_rect.top).max(1) as u32;
        let app_ptr = self.self_ptr.get();
        let mut cache = std::mem::take(&mut self.popup_animation_render_cache);
        let ready = cache.ensure(
            Some(&device),
            windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U { width, height },
            1,
            Some(&|cache_context| {
                // SAFETY: `self_ptr` is set once after boxing and never moves.
                unsafe {
                    cache_context.SetTransform(&windows_numerics::Matrix3x2::translation(
                        -cache_rect.left as f32,
                        -cache_rect.top as f32,
                    ));
                }
                if !app_ptr.is_null() {
                    // SAFETY: the app owns this frame; the closure runs
                    // synchronously while the cache draw is active.
                    unsafe { (*app_ptr).draw_collection_popup(cache_context, false) };
                }
            }),
        );
        self.popup_animation_render_cache = cache;
        if !ready {
            self.popup_animation_cache_rect = RECT::default();
        } else if !self.floating_dock_visible {
            let _ = DesktopApp::prepare_composition_animation_overlay(
                &mut self.popup_animation_overlay,
                self.dcomp_device.as_ref(),
                self.dcomp_visual.as_ref(),
                &self.popup_animation_render_cache,
                cache_rect,
            );
        }

        // The off-screen draw switches the shared brush cache to its context.
        // Restore lazy creation for the next desktop/floating-Dock frame.
        self.brush_cache.borrow_mut().clear();
        self.brush_cache_context.set(0);
        if ready {
            self.popup_animation_cache_rect = cache_rect;
        }
    }
}
