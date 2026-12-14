//! Port of the legacy `app_rename_target.cpp` module: rename command target
//! selection and editor placement helpers.

use windows::Win32::Foundation::RECT;

use crate::app::desktop_app::DesktopApp;
use crate::app::rename_controller::RenameController;
use crate::core::item::{DesktopIcon, ItemKind};
use crate::popup_animation_rules;
use crate::types::{DesktopWidget, DesktopWidgetType};
use crate::utils::{make_rect, to_upper_invariant};

impl DesktopApp {
    /// Legacy `CanRenameWidget`.
    #[must_use]
    pub(crate) fn can_rename_widget(widget: &DesktopWidget) -> bool {
        widget.widget_type != DesktopWidgetType::LuaScript || widget.show_title
    }

    /// Legacy `ResolveRenameVisibilityWidgetIndex`.
    #[must_use]
    pub(crate) fn resolve_rename_visibility_widget_index(&self, widget_index: usize) -> usize {
        let Some(widget) = self.widgets.get(widget_index) else {
            return RenameController::INVALID_INDEX;
        };
        if widget.widget_type == DesktopWidgetType::Collection {
            if let Some(group_index) = self.find_collection_group_index_for_child(&widget.id) {
                return group_index;
            }
        }
        if matches!(
            widget.widget_type,
            DesktopWidgetType::FileCategories | DesktopWidgetType::FolderMapping
        ) {
            if let Some(group_index) = self.find_file_group_index_for_child(&widget.id) {
                return group_index;
            }
        }
        widget_index
    }

    /// Legacy `GetVisibleCollectionItemBounds`.
    ///
    /// Returns the item bounds and the widget whose visibility governs them.
    #[must_use]
    pub(crate) fn get_visible_collection_item_bounds(
        &self,
        item_index: usize,
    ) -> (RECT, usize) {
        if item_index >= self.items.len() {
            return (RECT::default(), RenameController::INVALID_INDEX);
        }
        let key = to_upper_invariant(&self.items[item_index].layout_key);

        if popup_animation_rules::should_use_popup_item_bounds(
            self.popup_widget_index < self.widgets.len(),
            self.is_collection_popup_interactive(),
        ) {
            let widget = &self.widgets[self.popup_widget_index];
            let keys = Self::get_popup_item_keys(widget);
            let popup = self.get_collection_popup_rect(widget);
            let content = Self::get_collection_popup_content_rect(popup);
            for (linear_index, popup_key) in keys.iter().enumerate() {
                if to_upper_invariant(popup_key) != key {
                    continue;
                }
                let rect = self.get_collection_popup_item_rect(popup, linear_index);
                if crate::app::app_host::rect_intersects(&rect, &content) {
                    return (
                        rect,
                        self.resolve_rename_visibility_widget_index(self.popup_widget_index),
                    );
                }
            }
        }

        let target = &self.items[item_index] as *const crate::types::DesktopItem
            as *mut crate::types::DesktopItem;
        for (instance_index, instance) in self.widget_instances.iter().enumerate() {
            let Some(container) = instance.widget_container_ref() else {
                continue;
            };
            for slot in container.cached_slots() {
                let Some(item) = slot.item() else {
                    continue;
                };
                // SAFETY: item pointers stay valid while the slot exists.
                if unsafe { (*item).kind() } != ItemKind::DesktopIcon {
                    continue;
                }
                // SAFETY: the kind check above guarantees a `DesktopIcon`.
                let icon = unsafe { &*(item as *const dyn crate::core::item::Item as *const DesktopIcon) };
                if icon.desktop_item() != target {
                    continue;
                }
                let visibility = (0..self.widgets.len())
                    .find(|&index| {
                        self.widget_instance_index_for_data(index) == Some(instance_index)
                    })
                    .map_or(RenameController::INVALID_INDEX, |index| {
                        self.resolve_rename_visibility_widget_index(index)
                    });
                return (slot.bounds(), visibility);
            }
        }
        (RECT::default(), RenameController::INVALID_INDEX)
    }

    /// Legacy `FindSingleSelectedFolderEntry`.
    #[must_use]
    pub(crate) fn find_single_selected_folder_entry(&self) -> Option<(usize, usize)> {
        let mut found_widget = usize::MAX;
        let mut found_member = usize::MAX;
        let mut count = 0;
        for (widget_index, widget) in self.widgets.iter().enumerate() {
            if widget.widget_type != DesktopWidgetType::FolderMapping {
                continue;
            }
            for (member_index, entry) in widget.folder_entries.iter().enumerate() {
                if !entry.selected {
                    continue;
                }
                found_widget = widget_index;
                found_member = member_index;
                count += 1;
            }
        }
        if count != 1 {
            return None;
        }
        Some((found_widget, found_member))
    }

    /// Legacy `GetFolderEntryRenameRect`.
    #[must_use]
    pub(crate) fn get_folder_entry_rename_rect(
        &self,
        widget_index: usize,
        member_index: usize,
    ) -> RECT {
        let Some(widget) = self.widgets.get(widget_index) else {
            return RECT::default();
        };
        if member_index >= widget.folder_entries.len() {
            return RECT::default();
        }
        let widget_id = widget.id.clone();
        let target = &widget.folder_entries[member_index] as *const crate::types::FolderEntry
            as *mut crate::types::FolderEntry;

        if let Some(file_group_index) = self.find_file_group_index_for_child(&widget_id) {
            if let Some(instance_index) = self.widget_instance_index_for_data(file_group_index) {
                if let crate::widgets::widget_base::WidgetInstance::FileGroup(group) =
                    &*self.widget_instances[instance_index]
                {
                    if group.get_active_source_id() == widget_id {
                        for slot in group.scrolling.container.cached_slots() {
                            let Some(item) = slot.item() else {
                                continue;
                            };
                            // SAFETY: item pointers stay valid while the slot exists.
                            if unsafe { (*item).kind() } != ItemKind::FolderEntryIcon {
                                continue;
                            }
                            // SAFETY: the kind check above guarantees a `FolderEntryIcon`.
                            let icon = unsafe {
                                &*(item
                                    as *const dyn crate::core::item::Item
                                    as *const crate::core::item::FolderEntryIcon)
                            };
                            if icon.folder_entry() != target {
                                continue;
                            }
                            let item_rect = slot.bounds();
                            if self.widgets[file_group_index].list_mode {
                                return list_mode_text_rect(item_rect);
                            }
                            return self.get_item_text_rect(item_rect, true);
                        }
                    }
                }
            }
        }

        if let Some(instance_index) = self.widget_instance_index_for_data(widget_index) {
            if let Some(container) = self.widget_instances[instance_index].widget_container_ref() {
                let slots = container.cached_slots();
                if member_index >= slots.len() {
                    return RECT::default();
                }
                let item_rect = slots[member_index].bounds();
                if widget.list_mode {
                    return list_mode_text_rect(item_rect);
                }
                return self.get_item_text_rect(item_rect, true);
            }
        }
        RECT::default()
    }

}

/// Legacy list-mode text rect inside one row.
fn list_mode_text_rect(item_rect: RECT) -> RECT {
    let item_height = (item_rect.bottom - item_rect.top).max(1);
    let icon_size = 32.min(item_height - 4);
    make_rect(
        item_rect.left + 4 + icon_size + 6,
        item_rect.top + 5,
        item_rect.right - 6,
        item_rect.bottom - 5,
    )
}
