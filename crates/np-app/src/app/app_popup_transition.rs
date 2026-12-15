//! Port of the legacy `app_popup_transition.cpp` module: collection-popup
//! transitions and geometry refresh. The Dock-folder popup helpers in the
//! legacy file land with the Dock suite.

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

use crate::app::app_rename_editor::inflate_rect;
use crate::app::desktop_app::DesktopApp;
use crate::popup_animation_rules::{resolve_existing_source_action, ExistingSourceAction};
use crate::types::DesktopWidgetType;

impl DesktopApp {
    /// Legacy `PreserveDockFolderPopupDragSourceForTransition`. The Dock
    /// folder popup and drag session rebinding land with the Dock/drag suite.
    pub(crate) fn preserve_dock_folder_popup_drag_source_for_transition(&mut self) -> bool {
        false
    }

    /// Legacy `OpenCollectionPopupAt`.
    pub(crate) fn open_collection_popup_at(&mut self, widget_index: usize, anchor_point: POINT) {
        self.open_collection_popup_at_ex(widget_index, anchor_point, "", false);
    }

    /// Legacy `OpenCollectionPopupAt` with the optional arguments.
    pub(crate) fn open_collection_popup_at_ex(
        &mut self,
        widget_index: usize,
        anchor_point: POINT,
        category_id: &str,
        closing_started_by_current_press: bool,
    ) {
        if widget_index >= self.widgets.len()
            || self.widgets[widget_index].widget_type != DesktopWidgetType::Collection
        {
            return;
        }

        self.dismiss_active_context_menu_for_popup_transition();

        let same_popup_source = self.popup_widget_index == widget_index;
        match resolve_existing_source_action(
            same_popup_source,
            self.popup_animation.is_interactive(),
            closing_started_by_current_press,
        ) {
            ExistingSourceAction::CloseExisting => {
                self.close_collection_popup(true);
                return;
            }
            ExistingSourceAction::KeepClosing => return,
            ExistingSourceAction::ReopenExisting => {
                self.start_collection_popup_animation(true);
                self.invalidate_collection_popup_animation(true);
                return;
            }
            ExistingSourceAction::OpenAtRequestedAnchor => {}
        }

        self.preserve_dock_folder_popup_drag_source_for_transition();
        self.popup_widget_index = widget_index;
        self.popup_scroll_offset = 0;
        self.popup_has_anchor = anchor_point.x != i32::MIN || anchor_point.y != i32::MIN;
        self.popup_anchored_to_dock = false;
        self.popup_anchor_point = anchor_point;
        self.popup_category_id = category_id.to_string();
        self.popup_page_id = self.widgets[widget_index].grid_cell.page_id.clone();
        if let Some(group_index) = self.find_collection_group_index_for_child(&self.widgets[widget_index].id) {
            self.popup_page_id = self.widgets[group_index].grid_cell.page_id.clone();
        }
        // Dock-anchored positioning needs the Dock container adapters and
        // lands with the Dock suite.

        let widget = self.widgets[widget_index].clone();
        let popup_rect = self.get_collection_popup_rect(&widget);
        let max_scroll = self.get_collection_popup_max_scroll_offset(&widget, popup_rect);
        self.popup_scroll_offset = self.popup_scroll_offset.clamp(0, max_scroll);
        self.popup_rect = popup_rect;

        self.start_collection_popup_animation(false);
        if self.floating_dock_visible {
            let dock = self.get_dock_container_at_point(anchor_point);
            if let Some(dock) = dock {
                self.floating_dock_container = dock;
            } else {
                self.floating_dock_container =
                    self.select_floating_dock_container_for_monitor(self.floating_dock_monitor);
            }
            // SAFETY: the floating host and container are live.
            unsafe { self.update_floating_dock_window_bounds(false) };
            self.invalidate_floating_dock_window(true);
        }
        self.invalidate_drag_static_scene();
        if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            let mut dirty = self.popup_rect;
            inflate_rect(&mut dirty, 6, 6);
            // SAFETY: plain invalidation of the overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), Some(&dirty), false) };
        }
    }

    /// Legacy `RefreshOpenCollectionPopupGeometry`.
    pub(crate) fn refresh_open_collection_popup_geometry(&mut self) {
        if !self.floating_dock_visible
            || self.floating_dock_hwnd.0.is_null()
            || !unsafe { IsWindow(Some(self.floating_dock_hwnd)) }.as_bool()
            || !self.popup_anchored_to_dock
            || self.get_open_popup_widget().is_none()
        {
            return;
        }
        if self.popup_widget_index >= self.widgets.len() {
            return;
        }

        let widget = self.widgets[self.popup_widget_index].clone();
        let popup_rect = self.get_collection_popup_rect(&widget);
        let max_scroll = self.get_collection_popup_max_scroll_offset(&widget, popup_rect);
        self.popup_scroll_offset = self.popup_scroll_offset.clamp(0, max_scroll);
        self.popup_rect = popup_rect;
        self.invalidate_drag_static_scene();
        // SAFETY: the floating host is live.
        unsafe { self.update_floating_dock_window_bounds(false) };
        self.invalidate_floating_dock_window(true);
        if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            // SAFETY: plain invalidation of the overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, true) };
        }
    }
}
