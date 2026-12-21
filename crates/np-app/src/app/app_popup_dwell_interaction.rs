//! Port of the legacy `app_popup_dwell_interaction.cpp` module: hover-dwell
//! activation for collection popups and collection/file-group tabs.
//!
//! Dock-folder-popup context menus, sorting and grouping live in
//! `app_dock_folder_popup.rs`.

use windows::Win32::Foundation::POINT;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

use crate::app::desktop_app::DesktopApp;
use crate::constants::{
    COLLECTION_GROUP_TAB_DWELL_DELAY_MS, COLLECTION_GROUP_TAB_DWELL_INTERVAL_MS,
    COLLECTION_GROUP_TAB_DWELL_TIMER_ID, COLLECTION_POPUP_DWELL_DELAY_MS,
    COLLECTION_POPUP_DWELL_INTERVAL_MS, COLLECTION_POPUP_DWELL_TIMER_ID,
};
use crate::types::{DesktopWidgetType, DockEntryType};
use crate::utils::is_rect_empty_rect;
use crate::widgets::widget_base::WidgetInstance;

fn point_in_rect(rect: &windows::Win32::Foundation::RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

impl DesktopApp {
    /// Legacy `UpdateCollectionPopupDwell`.
    pub(crate) fn update_collection_popup_dwell(&mut self, point: POINT) {
        self.last_mouse_point = point;
        let (drag_active, has_collection_entries, has_file_group_entries) = {
            let source_list = self.drag_session.source_list();
            (
                self.drag_session.is_active(),
                source_list.has_collection_group_entries,
                source_list.has_file_group_entries,
            )
        };
        if !drag_active
            || self.suppress_desktop_widget_drag_targets()
            || has_collection_entries
            || has_file_group_entries
        {
            self.popup_dwell_controller.reset();
            self.kill_popup_dwell_timer();
            return;
        }

        // The popup is rendered above Dock and desktop widgets. Do not let its
        // contents start a dwell timer for an opener tile hidden underneath it.
        if self
            .popup_dwell_controller
            .cancel_if_occluded(self.is_point_inside_open_popup(point))
        {
            self.kill_popup_dwell_timer();
            return;
        }

        let mut hovered_collection = usize::MAX;
        if let Some(dock_ptr) = self.get_dock_container_at_point(point) {
            // SAFETY: dock containers live in the app-owned runtime tree.
            let dock = unsafe { &mut *dock_ptr };
            if let Some(entry) = dock.entry_at_point(point) {
                // SAFETY: the entry item is cached by the dock container.
                if unsafe { (*entry).entry_type() } == DockEntryType::Collection {
                    let reference = unsafe { (*entry).reference() };
                    if let Some(widget_index) = self.find_widget_index_by_id(&reference) {
                        hovered_collection = widget_index;
                    }
                }
            }
        }

        if hovered_collection == usize::MAX {
            for widget_index in 0..self.widgets.len() {
                if self.desktop_icons_hidden && !self.widgets[widget_index].keep_when_desktop_hidden
                {
                    continue;
                }
                if self.widgets[widget_index].widget_type != DesktopWidgetType::Collection {
                    continue;
                }
                let Some(instance_index) = self.widget_instance_index_for_data(widget_index) else {
                    continue;
                };
                let button_rect = match &*self.widget_instances[instance_index] {
                    WidgetInstance::Collection(collection) => collection.all_button_rect(),
                    _ => continue,
                };
                if is_rect_empty_rect(&button_rect) || !point_in_rect(&button_rect, point) {
                    continue;
                }
                hovered_collection = widget_index;
                break;
            }
        }

        if hovered_collection == usize::MAX || hovered_collection == self.popup_widget_index {
            self.popup_dwell_controller.reset();
            self.kill_popup_dwell_timer();
            return;
        }

        // SAFETY: reads the system tick counter.
        let now = unsafe { GetTickCount() };
        if self.popup_dwell_controller.track(hovered_collection, now) {
            if !self.hwnd.0.is_null() {
                // SAFETY: installs the dwell timer on the overlay window.
                unsafe {
                    let _ = SetTimer(
                        Some(self.hwnd),
                        COLLECTION_POPUP_DWELL_TIMER_ID,
                        COLLECTION_POPUP_DWELL_INTERVAL_MS,
                        None,
                    );
                }
            }
            return;
        }

        self.try_open_dwell_collection_popup(now);
    }

    /// Legacy `TryOpenDwellCollectionPopup`.
    pub(crate) fn try_open_dwell_collection_popup(&mut self, now: u32) -> bool {
        if self.suppress_desktop_widget_drag_targets() {
            return false;
        }
        // Recheck at timer delivery so a candidate captured before another
        // popup opened cannot replace it through the foreground popup.
        if self
            .popup_dwell_controller
            .cancel_if_occluded(self.is_point_inside_open_popup(self.last_mouse_point))
        {
            return false;
        }
        let candidate = self.popup_dwell_controller.candidate();
        if candidate >= self.widgets.len() {
            return false;
        }
        if self.desktop_icons_hidden && !self.widgets[candidate].keep_when_desktop_hidden {
            return false;
        }
        if candidate == self.popup_widget_index {
            return false;
        }
        if !self
            .popup_dwell_controller
            .is_ready(now, COLLECTION_POPUP_DWELL_DELAY_MS)
        {
            return false;
        }

        self.open_collection_popup_at(candidate, self.last_mouse_point);
        if !self.hwnd.0.is_null() {
            // SAFETY: synchronously paints the freshly opened popup.
            let _ = unsafe { windows::Win32::Graphics::Gdi::UpdateWindow(self.hwnd) };
        }
        true
    }

    /// Legacy `UpdateCollectionGroupTabDwell`.
    pub(crate) fn update_collection_group_tab_dwell(&mut self, point: POINT) {
        let (drag_ok, has_desktop_icons) = {
            let source_list = self.drag_session.source_list();
            (
                self.drag_session.is_active()
                    && (source_list.has_desktop_icons
                        || source_list.has_folder_entries
                        || source_list.has_external_files)
                    && !source_list.has_collection_group_entries
                    && !source_list.has_file_group_entries,
                source_list.has_desktop_icons,
            )
        };
        if !drag_ok || self.is_point_inside_open_popup(point) {
            self.clear_collection_group_tab_dwell();
            return;
        }

        let mut hovered_group = usize::MAX;
        let mut hovered_id = String::new();
        for instance_index in (0..self.widget_instances.len()).rev() {
            let candidate = match &*self.widget_instances[instance_index] {
                WidgetInstance::CollectionGroup(group) => {
                    if !has_desktop_icons {
                        continue;
                    }
                    let id = group.category_id_at_point(point);
                    if id.is_empty() || id == group.get_active_collection_id() {
                        continue;
                    }
                    group
                        .widget_data_ptr()
                        .and_then(|data| self.widget_index_for_data_ptr(data))
                        .map(|index| (index, id))
                }
                WidgetInstance::FileGroup(group) => {
                    let source_id = group.source_id_at_point(point);
                    let id = if !source_id.is_empty() && source_id != group.active_source_id() {
                        format!("source:{source_id}")
                    } else {
                        let category_id = group.group_category_id_at_point(point);
                        let active_category = group
                            .active_source_data_ptr()
                            .map_or_else(String::new, |data| unsafe {
                                (*data).active_category_id.clone()
                            });
                        if category_id.is_empty() || category_id == active_category {
                            continue;
                        }
                        format!("category:{category_id}")
                    };
                    group
                        .widget_data_ptr()
                        .and_then(|data| self.widget_index_for_data_ptr(data))
                        .map(|index| (index, id))
                }
                _ => None,
            };
            if let Some((widget_index, id)) = candidate {
                hovered_group = widget_index;
                hovered_id = id;
                break;
            }
        }

        if hovered_group >= self.widgets.len() || hovered_id.is_empty() {
            self.clear_collection_group_tab_dwell();
            return;
        }

        if self.collection_group_tab_dwell_widget_index != hovered_group
            || self.collection_group_tab_dwell_id != hovered_id
        {
            self.collection_group_tab_dwell_widget_index = hovered_group;
            self.collection_group_tab_dwell_id = hovered_id;
            // SAFETY: reads the system tick counter.
            self.collection_group_tab_dwell_tick = unsafe { GetTickCount() };
            if !self.hwnd.0.is_null() {
                // SAFETY: installs the dwell timer on the overlay window.
                unsafe {
                    let _ = SetTimer(
                        Some(self.hwnd),
                        COLLECTION_GROUP_TAB_DWELL_TIMER_ID,
                        COLLECTION_GROUP_TAB_DWELL_INTERVAL_MS,
                        None,
                    );
                }
            }
        }
    }

    /// Legacy `TryActivateCollectionGroupTab`.
    pub(crate) fn try_activate_collection_group_tab(&mut self, now: u32) -> bool {
        if !self.drag_session.is_active()
            || self.collection_group_tab_dwell_widget_index >= self.widgets.len()
            || self.collection_group_tab_dwell_id.is_empty()
            || now.wrapping_sub(self.collection_group_tab_dwell_tick)
                < COLLECTION_GROUP_TAB_DWELL_DELAY_MS
        {
            return false;
        }

        if self.is_point_inside_open_popup(self.last_mouse_point) {
            self.clear_collection_group_tab_dwell();
            return false;
        }

        let widget_index = self.collection_group_tab_dwell_widget_index;
        let widget_type = self.widgets[widget_index].widget_type;
        let collection_group = widget_type == DesktopWidgetType::CollectionGroup;
        let file_group = widget_type == DesktopWidgetType::FileGroup;
        if !collection_group && !file_group {
            self.collection_group_tab_dwell_widget_index = usize::MAX;
            self.collection_group_tab_dwell_id.clear();
            return false;
        }

        let dwell_id = self.collection_group_tab_dwell_id.clone();
        let child_ids = self.widgets[widget_index].child_widget_ids.clone();
        let last_mouse_point = self.last_mouse_point;
        let mut activated = false;
        if collection_group {
            let matches = self
                .collection_group_mut(widget_index)
                .is_some_and(|group| {
                    group.category_id_at_point(last_mouse_point) == dwell_id
                        && child_ids.contains(&dwell_id)
                });
            if matches {
                self.widgets[widget_index].active_category_id = dwell_id.clone();
                self.widgets[widget_index].scroll_offset = 0;
                if let Some(group) = self.collection_group_mut(widget_index) {
                    group.invalidate_filter_cache();
                }
                activated = true;
            }
        } else if let Some(id) = dwell_id.strip_prefix("source:") {
            let id = id.to_string();
            let matches = self.file_group_mut(widget_index).is_some_and(|group| {
                group.source_id_at_point(last_mouse_point) == id && child_ids.contains(&id)
            });
            if matches {
                self.widgets[widget_index].active_category_id = id.clone();
                self.widgets[widget_index].scroll_offset = 0;
                if let Some(group) = self.file_group_mut(widget_index) {
                    group.invalidate_hosted_view();
                }
                activated = true;
            }
        } else if let Some(id) = dwell_id.strip_prefix("category:") {
            let id = id.to_string();
            let active_data = self
                .file_group_mut(widget_index)
                .and_then(|group| group.active_source_data_ptr());
            let matches = self
                .file_group_mut(widget_index)
                .is_some_and(|group| group.group_category_id_at_point(last_mouse_point) == id);
            if let Some(data) = active_data {
                if matches {
                    // SAFETY: the hosted source data lives in the app model.
                    unsafe { (*data).active_category_id = id.clone() };
                    self.widgets[widget_index].scroll_offset = 0;
                    if let Some(group) = self.file_group_mut(widget_index) {
                        group.invalidate_hosted_view();
                    }
                    activated = true;
                }
            }
        }

        if !activated {
            self.collection_group_tab_dwell_widget_index = usize::MAX;
            self.collection_group_tab_dwell_id.clear();
            return false;
        }

        self.invalidate_drag_static_scene();
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }

        self.collection_group_tab_dwell_widget_index = usize::MAX;
        self.collection_group_tab_dwell_id.clear();
        self.collection_group_tab_dwell_tick = 0;
        let mods = crate::app::app_drag_target_update::current_drag_mods();
        self.refresh_drag_after_scroll(self.last_mouse_point, mods);
        true
    }

    pub(crate) fn kill_popup_dwell_timer(&self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: kills the timer owned by the overlay window.
            unsafe {
                let _ = KillTimer(Some(self.hwnd), COLLECTION_POPUP_DWELL_TIMER_ID);
            }
        }
    }

    /// Legacy `clearDwell` for the group-tab timer.
    pub(crate) fn clear_collection_group_tab_dwell(&mut self) {
        self.collection_group_tab_dwell_widget_index = usize::MAX;
        self.collection_group_tab_dwell_id.clear();
        self.collection_group_tab_dwell_tick = 0;
        if !self.hwnd.0.is_null() {
            // SAFETY: kills the timer owned by the overlay window.
            unsafe {
                let _ = KillTimer(Some(self.hwnd), COLLECTION_GROUP_TAB_DWELL_TIMER_ID);
            }
        }
    }

    pub(crate) fn widget_index_for_data_ptr(
        &self,
        data: *mut crate::types::DesktopWidget,
    ) -> Option<usize> {
        self.widgets
            .iter()
            .position(|widget| std::ptr::eq(widget, data))
    }
}
