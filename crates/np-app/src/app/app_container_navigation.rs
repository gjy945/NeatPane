//! Port of the legacy `src/app/app_container_navigation.cpp`.

use windows::Win32::Foundation::POINT;

use crate::app::desktop_app::DesktopApp;
use crate::core::item::{Item, ItemKind};
use crate::types::DesktopWidgetType;
use crate::widgets::file_group::HostedSource;
use crate::widgets::widget_base::WidgetInstance;

impl DesktopApp {
    fn invalidate_container_navigation_window(&self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the app-owned overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    /// Resets the keyboard navigation context and reselects the widget.
    fn fall_back_to_widget_selection(&mut self, widget_index: usize) {
        self.keyboard_nav_inside_widget = false;
        self.keyboard_nav_widget_index = usize::MAX;
        self.keyboard_nav_member_index = -1;
        self.keyboard_nav_collection_group_tabs = false;
        self.keyboard_nav_file_group_category_tabs = false;
        if widget_index < self.widgets.len() {
            self.widgets[widget_index].selected = true;
        }
        self.invalidate_container_navigation_window();
    }

    /// Legacy `EnterWidget`.
    pub(crate) fn enter_widget(&mut self) {
        let Some(found_idx) = self.widgets.iter().position(|widget| widget.selected) else {
            return;
        };
        let widget_type = self.widgets[found_idx].widget_type;
        if matches!(
            widget_type,
            DesktopWidgetType::LuaScript | DesktopWidgetType::Guide
        ) {
            return;
        }

        self.clear_selection();
        self.keyboard_nav_inside_widget = true;
        self.keyboard_nav_widget_index = found_idx;
        self.keyboard_nav_member_index = 0;
        self.keyboard_nav_collection_group_tabs = false;
        self.keyboard_nav_file_group_category_tabs = false;

        if widget_type == DesktopWidgetType::FolderMapping {
            let first_entry =
                self.widget_instance_index_for_data(found_idx)
                    .and_then(
                        |instance_index| match &*self.widget_instances[instance_index] {
                            WidgetInstance::FolderMapping(mapping) => {
                                mapping.visible_entry_indices().first().copied()
                            }
                            _ => None,
                        },
                    );
            if let Some(entry_index) = first_entry {
                if entry_index < self.widgets[found_idx].folder_entries.len() {
                    self.widgets[found_idx].folder_entries[entry_index].selected = true;
                    self.keyboard_nav_member_index = i32::try_from(entry_index).unwrap_or(i32::MAX);
                } else {
                    self.fall_back_to_widget_selection(found_idx);
                    return;
                }
            } else {
                self.fall_back_to_widget_selection(found_idx);
                return;
            }
        } else if widget_type == DesktopWidgetType::FileGroup {
            let group_state =
                self.widget_instance_index_for_data(found_idx)
                    .and_then(
                        |instance_index| match &mut *self.widget_instances[instance_index] {
                            WidgetInstance::FileGroup(group) => Some((
                                group.visible_source_ids(),
                                group.active_source_id(),
                                group.is_group_search_active(),
                                group.slot_count(),
                                group.member_item(0),
                            )),
                            _ => None,
                        },
                    );
            let Some((source_ids, active_id, searching, slot_count, first_member)) = group_state
            else {
                self.fall_back_to_widget_selection(found_idx);
                return;
            };
            if searching {
                if slot_count == 0 || first_member.is_none() {
                    self.fall_back_to_widget_selection(found_idx);
                    return;
                }
                if let Some(item) = first_member {
                    // SAFETY: the member item lives in the group's slot cache.
                    unsafe { (*item).set_selected(true) };
                }
                self.keyboard_nav_member_index = 0;
                self.keyboard_nav_collection_group_tabs = false;
                self.keyboard_nav_file_group_category_tabs = false;
            } else if source_ids.is_empty() {
                self.fall_back_to_widget_selection(found_idx);
                return;
            } else {
                let tab_index = source_ids
                    .iter()
                    .position(|id| *id == active_id)
                    .unwrap_or(0);
                self.widgets[found_idx].active_category_id = source_ids[tab_index].clone();
                if let Some(child_index) = self.find_widget_index_by_id(&source_ids[tab_index]) {
                    if child_index < self.widgets.len() {
                        self.widgets[child_index].selected = true;
                    }
                }
                self.keyboard_nav_member_index = i32::try_from(tab_index).unwrap_or(i32::MAX);
                self.keyboard_nav_collection_group_tabs = true;
                self.keyboard_nav_file_group_category_tabs = false;
                if let Some(instance_index) = self.widget_instance_index_for_data(found_idx) {
                    if let WidgetInstance::FileGroup(group) =
                        &mut *self.widget_instances[instance_index]
                    {
                        group.ensure_source_tab_visible(tab_index);
                    }
                }
            }
        } else if widget_type == DesktopWidgetType::CollectionGroup {
            let child_ids =
                self.widget_instance_index_for_data(found_idx)
                    .and_then(
                        |instance_index| match &*self.widget_instances[instance_index] {
                            WidgetInstance::CollectionGroup(group) => Some((
                                group.visible_collection_ids(),
                                group.get_active_collection_id(),
                            )),
                            _ => None,
                        },
                    );
            let Some((child_ids, active_id)) = child_ids else {
                self.fall_back_to_widget_selection(found_idx);
                return;
            };
            if child_ids.is_empty() {
                self.fall_back_to_widget_selection(found_idx);
                return;
            }
            let tab_index = child_ids
                .iter()
                .position(|id| *id == active_id)
                .unwrap_or(0);
            self.widgets[found_idx].active_category_id = child_ids[tab_index].clone();
            if let Some(child_index) = self.find_widget_index_by_id(&child_ids[tab_index]) {
                if child_index < self.widgets.len() {
                    self.widgets[child_index].selected = true;
                }
            }
            self.keyboard_nav_member_index = i32::try_from(tab_index).unwrap_or(i32::MAX);
            self.keyboard_nav_collection_group_tabs = true;
            if let Some(instance_index) = self.widget_instance_index_for_data(found_idx) {
                if let WidgetInstance::CollectionGroup(group) =
                    &mut *self.widget_instances[instance_index]
                {
                    group.ensure_tab_visible(tab_index);
                }
            }
        } else {
            let keys = self.widgets[found_idx].item_keys.clone();
            if let Some(key) = keys.first() {
                if let Some(item_index) = self.find_item_index_by_key(key) {
                    self.items[item_index].selected = true;
                }
            }
        }

        // Compact one-cell collections open their popup on entry.
        if widget_type == DesktopWidgetType::Collection
            && !self.widgets[found_idx].scroll_container_mode
        {
            let columns = self.widgets[found_idx].grid_span.columns.max(1);
            let rows = self.widgets[found_idx].grid_span.rows.max(1);
            if columns <= 1 && rows <= 1 {
                let anchor = POINT {
                    x: self.widgets[found_idx].bounds.left,
                    y: self.widgets[found_idx].bounds.top,
                };
                self.open_collection_popup_at(found_idx, anchor);
            }
        }

        self.invalidate_container_navigation_window();
    }

    /// Legacy `ExitWidget`.
    pub(crate) fn exit_widget(&mut self) {
        if !self.keyboard_nav_inside_widget {
            return;
        }
        let widget_index = self.keyboard_nav_widget_index;

        if widget_index < self.widgets.len() {
            let widget_type = self.widgets[widget_index].widget_type;
            if widget_type == DesktopWidgetType::FolderMapping {
                for entry in &mut self.widgets[widget_index].folder_entries {
                    entry.selected = false;
                }
            } else if widget_type == DesktopWidgetType::CollectionGroup {
                let child_ids = self.widgets[widget_index].child_widget_ids.clone();
                for child_id in child_ids {
                    let Some(child_index) = self.find_widget_index_by_id(&child_id) else {
                        continue;
                    };
                    self.widgets[child_index].selected = false;
                    let keys = self.widgets[child_index].item_keys.clone();
                    for key in keys {
                        if let Some(item_index) = self.find_item_index_by_key(&key) {
                            if item_index < self.items.len() {
                                self.items[item_index].selected = false;
                            }
                        }
                    }
                }
            } else if widget_type == DesktopWidgetType::FileGroup {
                let child_ids = self.widgets[widget_index].child_widget_ids.clone();
                for child_id in child_ids {
                    let Some(child_index) = self.find_widget_index_by_id(&child_id) else {
                        continue;
                    };
                    self.widgets[child_index].selected = false;
                    for entry in &mut self.widgets[child_index].folder_entries {
                        entry.selected = false;
                    }
                    let keys = self.widgets[child_index].item_keys.clone();
                    for key in keys {
                        if let Some(item_index) = self.find_item_index_by_key(&key) {
                            if item_index < self.items.len() {
                                self.items[item_index].selected = false;
                            }
                        }
                    }
                }
            } else {
                let keys = self.widgets[widget_index].item_keys.clone();
                for key in keys {
                    if let Some(item_index) = self.find_item_index_by_key(&key) {
                        self.items[item_index].selected = false;
                    }
                }
            }
        }

        self.keyboard_nav_inside_widget = false;
        self.keyboard_nav_widget_index = usize::MAX;
        self.keyboard_nav_member_index = -1;
        self.keyboard_nav_collection_group_tabs = false;
        self.keyboard_nav_file_group_category_tabs = false;

        if self.popup_widget_index == widget_index {
            self.close_collection_popup(true);
        }

        if widget_index < self.widgets.len() {
            self.widgets[widget_index].selected = true;
        }
        self.invalidate_container_navigation_window();
    }

    /// Legacy `OpenSelectedDesktopItem`.
    pub(crate) fn open_selected_desktop_item(&mut self) {
        for index in 0..self.items.len() {
            let item = &self.items[index];
            if item.selected && !item.name.is_empty() && !item.parsing_name.is_empty() {
                self.launch_desktop_item(index, false);
                break;
            }
        }
    }

    /// Legacy `OpenWidgetMember`.
    pub(crate) fn open_widget_member(&mut self, widget_index: usize, member_index: i32) {
        if widget_index >= self.widgets.len() || member_index < 0 {
            return;
        }
        let member_index = member_index as usize;
        let widget_type = self.widgets[widget_index].widget_type;

        if widget_type == DesktopWidgetType::CollectionGroup {
            let keys = self
                .widget_instance_index_for_data(widget_index)
                .and_then(
                    |instance_index| match &*self.widget_instances[instance_index] {
                        WidgetInstance::CollectionGroup(group) => Some(group.visible_item_keys()),
                        _ => None,
                    },
                )
                .unwrap_or_default();
            if member_index < keys.len() {
                if let Some(item_index) = self.find_item_index_by_key(&keys[member_index]) {
                    if item_index < self.items.len() {
                        self.launch_desktop_item(item_index, false);
                    }
                }
            }
        } else if widget_type == DesktopWidgetType::FileGroup {
            enum FileGroupTarget {
                Key(String),
                Path(String),
                SearchItem(*mut dyn Item),
            }
            let target =
                self.widget_instance_index_for_data(widget_index)
                    .and_then(
                        |instance_index| match &mut *self.widget_instances[instance_index] {
                            WidgetInstance::FileGroup(group) => {
                                if group.is_group_search_active() {
                                    let item = group.member_item(member_index)?;
                                    return Some(FileGroupTarget::SearchItem(item));
                                }
                                let keys = group.hosted_visible_item_keys();
                                if member_index < keys.len() {
                                    return Some(FileGroupTarget::Key(keys[member_index].clone()));
                                }
                                let entries = group.hosted_visible_folder_indices();
                                let active_data =
                                    group.get_active_source_container().and_then(|source| {
                                        if source.is_null() {
                                            return None;
                                        }
                                        // SAFETY: the hosted source lives in the group's cache.
                                        let source = unsafe { &*source };
                                        match source {
                                            HostedSource::Categories(categories) => {
                                                categories.scrolling.container.widget.data()
                                            }
                                            HostedSource::Mapping(mapping) => {
                                                mapping.scrolling.container.widget.data()
                                            }
                                        }
                                    });
                                if let Some(active_data) = active_data {
                                    if member_index < entries.len() {
                                        let entry_index = entries[member_index];
                                        // SAFETY: the active source data outlives the call.
                                        let folder_entries =
                                            unsafe { &(*active_data).folder_entries };
                                        if let Some(entry) = folder_entries.get(entry_index) {
                                            if !entry.full_path.is_empty() {
                                                return Some(FileGroupTarget::Path(
                                                    entry.full_path.clone(),
                                                ));
                                            }
                                        }
                                    }
                                }
                                None
                            }
                            _ => None,
                        },
                    );
            match target {
                Some(FileGroupTarget::Key(key)) => {
                    if let Some(item_index) = self.find_item_index_by_key(&key) {
                        if item_index < self.items.len() {
                            self.launch_desktop_item(item_index, false);
                        }
                    }
                }
                Some(FileGroupTarget::Path(path)) => {
                    self.open_shell_path(&path);
                }
                Some(FileGroupTarget::SearchItem(item)) => {
                    // SAFETY: the member item lives in the group's caches.
                    let kind = unsafe { (*item).kind() };
                    if kind == ItemKind::DesktopIcon {
                        let desktop = item as *mut crate::core::item::DesktopIcon;
                        // SAFETY: the kind check above guarantees the cast.
                        let source = unsafe { (*desktop).desktop_item() };
                        if !source.is_null() {
                            // SAFETY: the desktop model owns the item data.
                            let layout_key = unsafe { (*source).layout_key.clone() };
                            if let Some(item_index) = self.find_item_index_by_key(&layout_key) {
                                if item_index < self.items.len() {
                                    self.launch_desktop_item(item_index, false);
                                }
                            }
                        }
                    } else {
                        // SAFETY: the item pointer is valid for the call.
                        let path = unsafe { (*item).path() };
                        if !path.is_empty() {
                            self.open_shell_path(&path);
                        }
                    }
                }
                None => {}
            }
        } else if widget_type == DesktopWidgetType::FolderMapping {
            if let Some(entry) = self.widgets[widget_index].folder_entries.get(member_index) {
                if !entry.full_path.is_empty() {
                    let path = entry.full_path.clone();
                    self.open_shell_path(&path);
                }
            }
        } else {
            let keys = self.widgets[widget_index].item_keys.clone();
            if let Some(key) = keys.get(member_index) {
                if let Some(item_index) = self.find_item_index_by_key(key) {
                    if item_index < self.items.len()
                        && !self.items[item_index].parsing_name.is_empty()
                    {
                        self.launch_desktop_item(item_index, false);
                    }
                }
            }
        }
    }
}
