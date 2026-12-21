//! Port of the legacy `src/app/app_selection_interaction.cpp`.

use windows::Win32::Foundation::{POINT, RECT};

use crate::app::desktop_app::DesktopApp;
use crate::core::item::Item;
use crate::types::DesktopWidgetType;
use crate::utils::to_upper_invariant;
use crate::widgets::widget_base::WidgetInstance;

fn rects_intersect(a: &RECT, b: &RECT) -> bool {
    a.left.max(b.left) < a.right.min(b.right) && a.top.max(b.top) < a.bottom.min(b.bottom)
}

fn normalize_rect(a: POINT, b: POINT) -> RECT {
    RECT {
        left: a.x.min(b.x),
        top: a.y.min(b.y),
        right: a.x.max(b.x),
        bottom: a.y.max(b.y),
    }
}

impl DesktopApp {
    /// Legacy `ClearSelection`.
    pub(crate) fn clear_selection(&mut self) {
        self.selection_controller.clear_all(
            &mut self.items,
            &mut self.dock_entries,
            &mut self.dock_unpinned_running_apps,
            &mut self.widgets,
        );
        self.keyboard_nav_inside_widget = false;
        self.keyboard_nav_widget_index = usize::MAX;
        self.keyboard_nav_member_index = -1;
        self.keyboard_nav_collection_group_tabs = false;
        self.keyboard_nav_file_group_category_tabs = false;
    }

    /// Legacy `SyncKeyboardNavFromSelection`.
    pub(crate) fn sync_keyboard_nav_from_selection(&mut self) {
        self.keyboard_nav_collection_group_tabs = false;
        self.keyboard_nav_file_group_category_tabs = false;
        for widget_index in 0..self.widgets.len() {
            if self.is_grouped_widget(&self.widgets[widget_index]) {
                continue;
            }
            let widget_type = self.widgets[widget_index].widget_type;
            if widget_type == DesktopWidgetType::CollectionGroup {
                let child_ids = self.widgets[widget_index].child_widget_ids.clone();
                for (member_index, child_id) in child_ids.iter().enumerate() {
                    if let Some(child_index) = self.find_widget_index_by_id(child_id) {
                        if self.widgets[child_index].selected {
                            self.keyboard_nav_inside_widget = true;
                            self.keyboard_nav_widget_index = widget_index;
                            self.keyboard_nav_member_index = member_index as i32;
                            self.keyboard_nav_collection_group_tabs = true;
                            return;
                        }
                    }
                }
            }
            let keys = self.widgets[widget_index].item_keys.clone();
            for (member_index, key) in keys.iter().enumerate() {
                if let Some(item_index) = self.find_item_index_by_key(key) {
                    if self.items[item_index].selected {
                        self.keyboard_nav_inside_widget = true;
                        self.keyboard_nav_widget_index = widget_index;
                        self.keyboard_nav_member_index = member_index as i32;
                        return;
                    }
                }
            }
            let folder_count = self.widgets[widget_index].folder_entries.len();
            for member_index in 0..folder_count {
                if self.widgets[widget_index].folder_entries[member_index].selected {
                    self.keyboard_nav_inside_widget = true;
                    self.keyboard_nav_widget_index = widget_index;
                    self.keyboard_nav_member_index = member_index as i32;
                    return;
                }
            }
            if widget_type == DesktopWidgetType::CollectionGroup {
                let child_ids = self.widgets[widget_index].child_widget_ids.clone();
                for (member_index, child_id) in child_ids.iter().enumerate() {
                    if let Some(child_index) = self.find_widget_index_by_id(child_id) {
                        if self.widgets[child_index].selected {
                            self.keyboard_nav_inside_widget = true;
                            self.keyboard_nav_widget_index = widget_index;
                            self.keyboard_nav_member_index = member_index as i32;
                            self.keyboard_nav_collection_group_tabs = true;
                            return;
                        }
                    }
                }
            }
        }
        self.keyboard_nav_inside_widget = false;
        self.keyboard_nav_widget_index = usize::MAX;
        self.keyboard_nav_member_index = -1;
        self.keyboard_nav_collection_group_tabs = false;
        self.keyboard_nav_file_group_category_tabs = false;
    }

    /// Legacy `ClearSelectionOutsideWidget`.
    pub(crate) fn clear_selection_outside_widget(&mut self, widget_index: usize) {
        for entry in &mut self.dock_entries {
            entry.selected = false;
        }
        let mut allowed_keys = std::collections::HashSet::new();
        let mut allowed_widget_ids = std::collections::HashSet::new();
        let mut allowed_folder_widget_ids = std::collections::HashSet::new();
        if let Some(widget) = self.widgets.get(widget_index) {
            for key in &widget.item_keys {
                allowed_keys.insert(to_upper_invariant(key));
            }
            if matches!(
                widget.widget_type,
                DesktopWidgetType::CollectionGroup | DesktopWidgetType::FileGroup
            ) {
                for child_id in &widget.child_widget_ids {
                    allowed_widget_ids.insert(child_id.clone());
                }
                let child_ids = widget.child_widget_ids.clone();
                for child_id in child_ids {
                    let Some(child_index) = self.find_widget_index_by_id(&child_id) else {
                        continue;
                    };
                    let child_keys = self.widgets[child_index].item_keys.clone();
                    for key in child_keys {
                        allowed_keys.insert(to_upper_invariant(&key));
                    }
                    if self.widgets[child_index].widget_type == DesktopWidgetType::FolderMapping {
                        allowed_folder_widget_ids.insert(self.widgets[child_index].id.clone());
                    }
                }
            }
        }

        for item in &mut self.items {
            if !allowed_keys.contains(&to_upper_invariant(&item.layout_key)) {
                item.selected = false;
            }
        }
        for index in 0..self.widgets.len() {
            if !allowed_widget_ids.contains(&self.widgets[index].id) {
                self.widgets[index].selected = false;
            }
            if (index == widget_index
                && self.widgets[index].widget_type == DesktopWidgetType::FolderMapping)
                || allowed_folder_widget_ids.contains(&self.widgets[index].id)
            {
                continue;
            }
            for entry in &mut self.widgets[index].folder_entries {
                entry.selected = false;
            }
        }
    }

    /// Legacy `ClearSelectionOutsideDesktop`.
    pub(crate) fn clear_selection_outside_desktop(&mut self) {
        for entry in &mut self.dock_entries {
            entry.selected = false;
        }
        let hosted: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| self.is_item_in_any_widget(item))
            .map(|(index, _)| index)
            .collect();
        for index in hosted {
            self.items[index].selected = false;
        }
        for widget in &mut self.widgets {
            widget.selected = false;
            for entry in &mut widget.folder_entries {
                entry.selected = false;
            }
        }
    }

    /// Legacy `SelectOnly`.
    pub(crate) fn select_only(&mut self, index: i32) {
        self.clear_selection();
        if index >= 0 && (index as usize) < self.items.len() {
            self.selection_controller
                .select_desktop(&mut self.items, index as usize);
        }
    }

    /// Legacy `ToggleSelection`.
    pub(crate) fn toggle_selection(&mut self, index: i32) {
        if index >= 0 && (index as usize) < self.items.len() {
            self.selection_controller
                .toggle_desktop(&mut self.items, index as usize);
        }
    }

    /// Legacy `GetMarqueeScrollOffset`.
    #[must_use]
    pub(crate) fn get_marquee_scroll_offset(&self) -> i32 {
        if self.marquee_dock_folder_popup && self.dock_folder_popup_open {
            return self.popup_scroll_offset;
        }
        if self.marquee_widget_index >= self.widgets.len() {
            return 0;
        }
        if self.popup_widget_index == self.marquee_widget_index {
            return self.popup_scroll_offset;
        }
        let data_ptr = &self.widgets[self.marquee_widget_index] as *const _
            as *mut crate::types::DesktopWidget;
        for instance in &self.widget_instances {
            if instance.widget_data() != Some(data_ptr) {
                continue;
            }
            return match &**instance {
                WidgetInstance::Collection(widget) => {
                    widget.scrolling.scroll_offset(widget.scroll_max_offset())
                }
                WidgetInstance::CollectionGroup(widget) => {
                    widget.scrolling.scroll_offset(widget.max_scroll_offset())
                }
                WidgetInstance::FileGroup(widget) => {
                    widget.scrolling.scroll_offset(widget.max_scroll_offset())
                }
                WidgetInstance::FileCategories(widget) => {
                    widget.scrolling.scroll_offset(widget.max_scroll_offset())
                }
                WidgetInstance::FolderMapping(widget) => {
                    widget.scrolling.scroll_offset(widget.max_scroll_offset())
                }
                WidgetInstance::LuaScript(_) | WidgetInstance::Guide(_) => 0,
            };
        }
        0
    }

    /// Legacy `GetMarqueeViewportRect`.
    #[must_use]
    pub(crate) fn get_marquee_viewport_rect(&self) -> RECT {
        if self.marquee_dock_folder_popup && self.dock_folder_popup_open {
            let popup = self.get_collection_popup_rect(&self.dock_folder_popup_widget);
            return Self::get_collection_popup_content_rect(popup);
        }
        if self.marquee_widget_index >= self.widgets.len() {
            let mut client = RECT::default();
            if !self.hwnd.0.is_null() {
                // SAFETY: reads the overlay client rectangle.
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(
                        self.hwnd,
                        &mut client,
                    );
                }
            }
            return client;
        }
        if self.popup_widget_index == self.marquee_widget_index {
            let popup = self.get_collection_popup_rect(&self.widgets[self.popup_widget_index]);
            return Self::get_collection_popup_content_rect(popup);
        }
        let data_ptr = &self.widgets[self.marquee_widget_index] as *const _
            as *mut crate::types::DesktopWidget;
        for instance in &self.widget_instances {
            if instance.widget_data() != Some(data_ptr) {
                continue;
            }
            return match &**instance {
                WidgetInstance::Collection(widget) => widget.content_viewport_rect(),
                WidgetInstance::CollectionGroup(widget) => widget.content_viewport_rect(),
                WidgetInstance::FileGroup(widget) => widget.content_viewport_rect(),
                WidgetInstance::FileCategories(widget) => widget.content_viewport_rect(),
                WidgetInstance::FolderMapping(widget) => widget.content_viewport_rect(),
                WidgetInstance::Guide(widget) => widget.container.body_rect(),
                WidgetInstance::LuaScript(_) => RECT::default(),
            };
        }
        RECT::default()
    }

    /// Legacy `UpdateMarqueeSelection` (desktop and widget body layers).
    pub(crate) fn update_marquee_selection(&mut self, current: POINT) {
        if self.marquee_dock_folder_popup && self.dock_folder_popup_open {
            let current_scroll = self.popup_scroll_offset;
            let popup = self.get_collection_popup_rect(&self.dock_folder_popup_widget);
            let viewport = Self::get_collection_popup_content_rect(popup);
            let content_anchor = POINT {
                x: self.marquee_anchor_point.x,
                y: self.marquee_anchor_point.y + self.marquee_initial_scroll_offset,
            };
            let content_current = POINT {
                x: current.x.clamp(viewport.left, viewport.right),
                y: current.y.clamp(viewport.top, viewport.bottom) + current_scroll,
            };
            let content_selection = normalize_rect(content_anchor, content_current);
            self.marquee_rect = RECT {
                left: content_selection.left,
                right: content_selection.right,
                top: content_selection.top - current_scroll,
                bottom: content_selection.bottom - current_scroll,
            };
            let entry_count = self.dock_folder_popup_widget.folder_entries.len();
            for index in 0..entry_count {
                let mut item_rect = self.get_collection_popup_item_rect(popup, index);
                item_rect.top += current_scroll;
                item_rect.bottom += current_scroll;
                let initial_selected = self
                    .dock_folder_popup_marquee_initial_selection
                    .get(index)
                    .copied()
                    .unwrap_or(false);
                self.dock_folder_popup_widget.folder_entries[index].selected =
                    initial_selected || rects_intersect(&item_rect, &content_selection);
            }
            return;
        }
        if self.marquee_widget_index < self.widgets.len() {
            let current_scroll = self.get_marquee_scroll_offset();
            let viewport = self.get_marquee_viewport_rect();
            let content_anchor = POINT {
                x: self.marquee_anchor_point.x,
                y: self.marquee_anchor_point.y + self.marquee_initial_scroll_offset,
            };
            let content_current = POINT {
                x: current.x.clamp(viewport.left, viewport.right),
                y: current.y.clamp(viewport.top, viewport.bottom) + current_scroll,
            };
            let content_selection = normalize_rect(content_anchor, content_current);
            self.marquee_rect = RECT {
                left: content_selection.left,
                right: content_selection.right,
                top: content_selection.top - current_scroll,
                bottom: content_selection.bottom - current_scroll,
            };
            if self.popup_widget_index == self.marquee_widget_index {
                let widget = &self.widgets[self.popup_widget_index];
                let popup = self.get_collection_popup_rect(widget);
                let popup_keys = Self::get_popup_item_keys(widget);
                let mut selections = Vec::new();
                for (index, key) in popup_keys.iter().enumerate() {
                    let mut item_rect = self.get_collection_popup_item_rect(popup, index);
                    item_rect.top += current_scroll;
                    item_rect.bottom += current_scroll;
                    let Some(item_index) = self.find_item_index_by_key(key) else {
                        continue;
                    };
                    selections.push((item_index, rects_intersect(&item_rect, &content_selection)));
                }
                for (item_index, selected) in selections {
                    self.items[item_index].selected = selected;
                }
            } else {
                let data_ptr = &self.widgets[self.marquee_widget_index] as *const _
                    as *mut crate::types::DesktopWidget;
                for instance in &self.widget_instances {
                    if instance.widget_data() != Some(data_ptr) {
                        continue;
                    }
                    match &**instance {
                        WidgetInstance::Collection(widget) => {
                            widget.apply_marquee_selection(content_selection);
                        }
                        WidgetInstance::CollectionGroup(widget) => {
                            widget.apply_marquee_selection(content_selection);
                        }
                        WidgetInstance::FileGroup(widget) => {
                            widget.apply_marquee_selection(content_selection);
                        }
                        WidgetInstance::FileCategories(widget) => {
                            widget.apply_marquee_selection(content_selection);
                        }
                        WidgetInstance::FolderMapping(widget) => {
                            widget.apply_marquee_selection(content_selection);
                        }
                        WidgetInstance::LuaScript(_) | WidgetInstance::Guide(_) => {}
                    }
                    break;
                }
            }
            return;
        }

        self.marquee_rect = normalize_rect(self.marquee_anchor_point, current);
        let marquee_rect = self.marquee_rect;
        let collected = self.collected_keys_cache.clone();
        let selections: Vec<(usize, RECT)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let key = to_upper_invariant(&item.layout_key);
                if key.is_empty()
                    || collected.contains(&key)
                    || item.bounds.right <= item.bounds.left
                    || item.bounds.bottom <= item.bounds.top
                {
                    return None;
                }
                Some((index, self.get_item_selection_rect(item.bounds, false)))
            })
            .collect();
        for (index, selection_rect) in selections {
            self.items[index].selected = rects_intersect(&selection_rect, &marquee_rect);
        }
    }

    /// Legacy `SelectWidgetOnly`.
    pub(crate) fn select_widget_only(&mut self, index: usize) {
        if index >= self.widgets.len() {
            return;
        }
        self.clear_selection();
        self.selection_controller
            .select_widget(&mut self.widgets, index);
        let widget = &self.widgets[index];
        if widget.widget_type == DesktopWidgetType::LuaScript && !widget.package_id.is_empty() {
            let widget_id = widget.id.clone();
            let package_id = widget.package_id.clone();
            if let Some(engine) = self.widget_engine.as_mut() {
                if engine.ensure_widget_loaded(&widget_id, &package_id) {
                    engine.invoke_selected(&widget_id);
                }
            }
        }
    }
}
