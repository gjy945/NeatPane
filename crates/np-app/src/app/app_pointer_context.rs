//! Port of the legacy `src/app/app_pointer_context.cpp`: page navigation,
//! shared pointer helpers and context-menu dispatch.

use windows::Win32::Foundation::{POINT, RECT};

use crate::app::desktop_app::DesktopApp;
use crate::core::container::ContainerPtr;
use crate::core::dock::DockContainer;
use crate::core::item::{DesktopIcon, FolderEntryIcon, ItemKind};
use crate::right_click_contract::{
    resolve_container_menu, resolve_slot_item_menu, should_preserve_selection_on_right_click,
    ContextMenuKind, SlotItemKind,
};
use crate::types::{DesktopWidget, DesktopWidgetType, FolderEntry};
use crate::widgets::widget_base::{WidgetHit, WidgetInstance};

fn pt_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

/// Mutable scrolling base of a widget instance, if the type owns one.
pub(crate) fn widget_instance_scrolling_mut(
    instance: &mut WidgetInstance,
) -> Option<&mut crate::widgets::widget_base::ScrollingItemWidget> {
    match instance {
        WidgetInstance::Collection(widget) => Some(&mut widget.scrolling),
        WidgetInstance::CollectionGroup(widget) => Some(&mut widget.scrolling),
        WidgetInstance::FileGroup(widget) => Some(&mut widget.scrolling),
        WidgetInstance::FileCategories(widget) => Some(&mut widget.scrolling),
        WidgetInstance::FolderMapping(widget) => Some(&mut widget.scrolling),
        WidgetInstance::LuaScript(_) | WidgetInstance::Guide(_) => None,
    }
}

/// Search box rect of a widget instance; empty when the type has none.
pub(crate) fn widget_instance_search_box_rect(instance: &WidgetInstance) -> RECT {
    match instance {
        WidgetInstance::CollectionGroup(widget) => widget.search_box_rect(),
        WidgetInstance::FileGroup(widget) => widget.search_box_rect(),
        WidgetInstance::FileCategories(widget) => widget.search_box_rect(),
        WidgetInstance::FolderMapping(widget) => widget.search_box_rect(),
        _ => RECT::default(),
    }
}

/// Legacy virtual `WidgetContainer::HitTestWidget` dispatch.
pub(crate) fn widget_instance_hit_test(instance: &WidgetInstance, pt: POINT) -> WidgetHit {
    match instance {
        WidgetInstance::Collection(widget) => widget.collection_hit_test_widget(pt),
        WidgetInstance::CollectionGroup(widget) => widget.group_hit_test_widget(pt),
        WidgetInstance::FileGroup(widget) => widget.group_hit_test_widget(pt),
        WidgetInstance::FileCategories(widget) => widget.file_hit_test_widget(pt),
        WidgetInstance::FolderMapping(widget) => widget.folder_hit_test_widget(pt),
        WidgetInstance::Guide(widget) => widget.guide_hit_test_widget(pt),
        WidgetInstance::LuaScript(_) => WidgetHit::None,
    }
}

impl DesktopApp {
    /// Legacy `IsRetainedContainer` for widget containers.
    fn retained_widget_container(&self, container: ContainerPtr) -> bool {
        if !self.desktop_icons_hidden {
            return true;
        }
        self.container_widget_data
            .get(&((container as *mut ()) as usize))
            .copied()
            .filter(|data| !data.is_null())
            // SAFETY: the pointer comes from the app-owned widget array.
            .is_some_and(|data| unsafe { (*data).keep_when_desktop_hidden })
    }

    /// Resolves a container's owning widget index and data pointer.
    fn widget_for_container(
        &self,
        container: ContainerPtr,
    ) -> Option<(usize, *mut DesktopWidget)> {
        let data = self
            .container_widget_data
            .get(&((container as *mut ()) as usize))
            .copied()
            .filter(|data| !data.is_null())?;
        let index = self.widget_index_for_data_ptr(data)?;
        Some((index, data))
    }
}

impl DesktopApp {
    /// Legacy `HandlePageNavClick`.
    pub(crate) fn handle_page_nav_click(&mut self, point: POINT) -> bool {
        if self.grid_pages.is_empty() || self.max_page_offset() <= 0 {
            return false;
        }
        let has_prev = self.page_offset > 0;
        let has_next = self.page_offset < self.max_page_offset();
        let (prev_rect, next_rect) = self.get_nav_button_rects();
        let delta = if pt_in_rect(&prev_rect, point) {
            -1
        } else if pt_in_rect(&next_rect, point) {
            1
        } else {
            0
        };
        if delta != 0 && !((delta == -1 && has_prev) || (delta == 1 && has_next)) {
            return true;
        }
        if delta == 0 {
            return false;
        }
        let new_offset = self.next_non_empty_offset(self.page_offset, delta);
        if new_offset == self.page_offset {
            return false;
        }

        let was_dragging = self.drag_session.is_active();
        let old_group_origin = POINT {
            x: self.drag_group_origin_x,
            y: self.drag_group_origin_y,
        };
        self.page_offset = new_offset;
        self.apply_page_mapping();
        if was_dragging {
            self.migrate_selected_items_to_last_monitor_page();
        }
        self.layout_items();
        if was_dragging && !self.drag_session.is_active() {
            self.mouse_down_hit = None;
            self.mouse_down = false;
        }
        let still_dragging = was_dragging && self.drag_session.is_active();
        if still_dragging {
            self.invalidate_drag_static_scene();
            self.update_drag_group_origin();
            self.drag_session.adjust_for_group_origin_change(
                old_group_origin,
                POINT {
                    x: self.drag_group_origin_x,
                    y: self.drag_group_origin_y,
                },
            );
        }
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ =
                    windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
            }
        }
        true
    }

    /// Dock container whose interactive area contains `pt`.
    pub(crate) fn get_dock_container_at_point(
        &self,
        pt: POINT,
    ) -> Option<*mut DockContainer> {
        for container in &self.dock_container_ptrs {
            if container.is_null() {
                continue;
            }
            // SAFETY: dock containers live in the app-owned runtime tree.
            let dock = unsafe { &**container }
                as *const dyn crate::core::container::Container
                as *const DockContainer;
            let dock = unsafe { &*dock };
            let floating = self.floating_dock_visible
                && !self.floating_dock_container.is_null()
                && std::ptr::eq(dock as *const DockContainer, self.floating_dock_container);
            if self.desktop_icons_hidden
                && !self.dock_settings.keep_when_desktop_hidden
                && !floating
            {
                continue;
            }
            if dock.contains_interactive_point(pt) {
                return Some(dock as *const DockContainer as *mut DockContainer);
            }
        }
        None
    }

}

fn point_from_lparam(lparam: isize) -> POINT {
    let x = (lparam as u32 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lparam as u32 >> 16) & 0xFFFF) as u16 as i16 as i32;
    POINT { x, y }
}

impl DesktopApp {
    /// Legacy `OnRightButtonUp`.
    pub(crate) fn on_right_button_up(&mut self, lparam: isize) {
        use crate::core::item::Item;
        use crate::types::DockEntryType;

        let point = point_from_lparam(lparam);
        let mut screen_point = point;
        // SAFETY: the overlay window is owned by this thread.
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(self.hwnd, &mut screen_point);
        }

        if let Some(dock_ptr) = self.get_dock_container_at_point(point) {
            // SAFETY: dock containers live in the app-owned runtime tree.
            let dock = unsafe { &mut *dock_ptr };
            if let Some(entry_item) = dock.entry_at_point(point) {
                // SAFETY: the entry item is cached by the dock container.
                let entry_index = unsafe { (*entry_item).entry_index() };
                if entry_index < self.dock_entries.len() {
                    self.clear_selection();
                    // SAFETY: the entry item lives in the dock container cache.
                    unsafe {
                        (*entry_item).set_selected(true);
                    }
                    let entry_bounds = dock
                        .get_element_visual_rect(unsafe { (*entry_item).bounds() }, point);
                    let entry_type = unsafe { (*entry_item).entry_type() };
                    if entry_type == DockEntryType::DesktopItem {
                        let reference = unsafe { (*entry_item).reference() };
                        if let Some(item_index) = self.find_item_index_by_key(&reference) {
                            let selected = unsafe { (*entry_item).is_selected() };
                            self.items[item_index].selected = selected;
                            self.items[item_index].bounds = entry_bounds;
                            if !self.hwnd.0.is_null() {
                                // SAFETY: plain invalidation of the overlay window.
                                unsafe {
                                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                                        Some(self.hwnd),
                                        None,
                                        false,
                                    );
                                }
                            }
                            if self.is_protected_desktop_icon(&self.items[item_index]) {
                                self.show_shell_context_menu(
                                    screen_point,
                                    item_index as i32,
                                    Some(entry_bounds),
                                    None,
                                );
                            } else {
                                let keep_on_desktop =
                                    self.dock_entries[entry_index].keep_on_desktop;
                                self.show_item_context_menu(
                                    screen_point,
                                    item_index as i32,
                                    false,
                                    Some(entry_bounds),
                                    if keep_on_desktop { Some(entry_index) } else { None },
                                    true,
                                );
                            }
                        }
                    } else {
                        let reference = unsafe { (*entry_item).reference() };
                        if let Some(widget_index) = self.find_widget_index_by_id(&reference) {
                            let selected = unsafe { (*entry_item).is_selected() };
                            self.widgets[widget_index].selected = selected;
                            if !self.hwnd.0.is_null() {
                                // SAFETY: plain invalidation of the overlay window.
                                unsafe {
                                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                                        Some(self.hwnd),
                                        None,
                                        false,
                                    );
                                }
                            }
                            self.show_widget_context_menu(
                                screen_point,
                                widget_index,
                                Some(entry_bounds),
                            );
                        }
                    }
                    return;
                }
            }

            if let Some(frequent_item) = dock.frequent_item_at_point(point) {
                // SAFETY: the frequent item is cached by the dock container.
                let item_index = unsafe { (*frequent_item).item_index() };
                if item_index < self.items.len() {
                    self.clear_selection();
                    // SAFETY: the frequent item lives in the dock container cache.
                    let bounds = unsafe {
                        (*frequent_item).set_selected(true);
                        (*frequent_item).bounds()
                    };
                    let visual = dock.get_element_visual_rect(bounds, point);
                    self.items[item_index].bounds = visual;
                    if !self.hwnd.0.is_null() {
                        // SAFETY: plain invalidation of the overlay window.
                        unsafe {
                            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                                Some(self.hwnd),
                                None,
                                false,
                            );
                        }
                    }
                    if self.is_protected_desktop_icon(&self.items[item_index]) {
                        self.show_shell_context_menu(screen_point, item_index as i32, Some(visual), None);
                    } else {
                        self.show_item_context_menu(
                            screen_point,
                            item_index as i32,
                            true,
                            Some(visual),
                            None,
                            true,
                        );
                    }
                    return;
                }
            }

            if let Some(running_item) = dock.running_item_at_point(point) {
                // SAFETY: the running item is cached by the dock container.
                let running_index = unsafe { (*running_item).running_index() };
                if running_index < self.dock_unpinned_running_apps.len() {
                    self.clear_selection();
                    self.dismiss_dock_window_preview_until_leave();
                    if !self.hwnd.0.is_null() {
                        // SAFETY: plain invalidation of the overlay window.
                        unsafe {
                            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                                Some(self.hwnd),
                                None,
                                false,
                            );
                        }
                    }
                    self.show_dock_running_app_context_menu(screen_point, running_index);
                    return;
                }
            }
            if dock.contains_interactive_point(point) {
                self.clear_selection();
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the overlay window.
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
                    }
                }
                self.show_dock_context_menu(screen_point);
                return;
            }
        }

        // A hover-only widget stays visible while any context menu opened from
        // its frame, contents, tabs, or collection popup is active.
        let popup_occludes_point = self.is_point_occluded_by_open_popup(point);
        if self.dock_folder_popup_open && popup_occludes_point {
            let popup = self.get_collection_popup_rect(&self.dock_folder_popup_widget);
            if pt_in_rect(&popup, point) {
                let content = Self::get_collection_popup_content_rect(popup);
                let entry_count = self.dock_folder_popup_widget.folder_entries.len();
                for index in 0..entry_count {
                    let mut item_rect = self.get_collection_popup_item_rect(popup, index);
                    item_rect.top = item_rect.top.max(content.top);
                    item_rect.bottom = item_rect.bottom.min(content.bottom);
                    if item_rect.bottom <= item_rect.top || !pt_in_rect(&item_rect, point) {
                        continue;
                    }
                    self.clear_selection();
                    if !self.dock_folder_popup_widget.folder_entries[index].selected {
                        for entry in &mut self.dock_folder_popup_widget.folder_entries {
                            entry.selected = false;
                        }
                        self.dock_folder_popup_widget.folder_entries[index].selected = true;
                    }
                    if !self.hwnd.0.is_null() {
                        // SAFETY: plain invalidation of the overlay window.
                        unsafe {
                            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                                Some(self.hwnd),
                                None,
                                false,
                            );
                        }
                    }
                    self.show_dock_folder_popup_context_menu(screen_point, Some(index));
                    return;
                }
                self.show_dock_folder_popup_context_menu(screen_point, None);
                return;
            }
        }
        let mut context_widget_index: Option<usize> = None;
        if self.popup_widget_index < self.widgets.len() && popup_occludes_point {
            context_widget_index = Some(self.popup_widget_index);
        }
        if let Some(widget_index) = context_widget_index {
            self.interaction_pinned_widget_id = self.widgets[widget_index].id.clone();
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                        Some(self.hwnd),
                        None,
                        false,
                    );
                }
            }
        }

        if self.popup_widget_index < self.widgets.len() && popup_occludes_point {
            let popup_widget = self.widgets[self.popup_widget_index].clone();
            let popup = self.get_collection_popup_rect(&popup_widget);
            if pt_in_rect(&popup, point) {
                let popup_keys = Self::get_popup_item_keys(&popup_widget);
                let content = Self::get_collection_popup_content_rect(popup);
                for (linear_index, key) in popup_keys.iter().enumerate() {
                    let mut item_rect = self.get_collection_popup_item_rect(popup, linear_index);
                    item_rect.top = item_rect.top.max(content.top);
                    item_rect.bottom = item_rect.bottom.min(content.bottom);
                    if item_rect.bottom <= item_rect.top || !pt_in_rect(&item_rect, point) {
                        continue;
                    }
                    if let Some(item_index) = self.find_item_index_by_key(key) {
                        if !self.items[item_index].selected {
                            self.select_only(item_index as i32);
                        }
                        if !self.hwnd.0.is_null() {
                            // SAFETY: plain invalidation of the overlay window.
                            unsafe {
                                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                                    Some(self.hwnd),
                                    None,
                                    false,
                                );
                            }
                        }
                        if self.is_protected_desktop_icon(&self.items[item_index]) {
                            self.show_shell_context_menu(
                                screen_point,
                                item_index as i32,
                                None,
                                None,
                            );
                        } else {
                            self.show_item_context_menu(
                                screen_point,
                                item_index as i32,
                                false,
                                None,
                                None,
                                false,
                            );
                        }
                        return;
                    }
                }
                // 弹窗背景（标题栏/内边距/item 间隙）的右键归属弹窗所属组件，
                // 不得穿透到被遮挡的下层元素。
                self.show_widget_context_menu(screen_point, self.popup_widget_index, None);
                return;
            }
        }
        // File-group source tabs own their context menu; do not let the
        // surrounding widget frame consume a tab right-click.
        let widget_containers: Vec<ContainerPtr> =
            self.widget_container_ptrs.iter().rev().copied().collect();
        for &container in &widget_containers {
            if !self.retained_widget_container(container) {
                continue;
            }
            let Some((group_index, widget_data)) = self.widget_for_container(container) else {
                continue;
            };
            // SAFETY: the widget data pointer is owned by the app.
            if unsafe { (*widget_data).widget_type } != DesktopWidgetType::FileGroup {
                continue;
            }
            let Some(instance_index) = self.widget_instance_index_for_data(group_index) else {
                continue;
            };
            let WidgetInstance::FileGroup(group) = &*self.widget_instances[instance_index] else {
                continue;
            };
            let child_id = group.source_id_at_point(point);
            if child_id.is_empty() {
                continue;
            }
            let Some(child_index) = self.find_widget_index_by_id(&child_id) else {
                break;
            };
            let child_ids = group.visible_source_ids();
            let tab_index = child_ids
                .iter()
                .position(|id| *id == child_id)
                .unwrap_or(0);

            self.clear_selection();
            self.widgets[group_index].active_category_id = child_id.clone();
            self.widgets[group_index].scroll_offset = 0;
            self.widgets[child_index].selected = true;
            if let Some(group) = self.file_group_mut(group_index) {
                group.invalidate_hosted_view();
                group.ensure_source_tab_visible(tab_index);
            }
            self.keyboard_nav_inside_widget = true;
            self.keyboard_nav_widget_index = group_index;
            self.keyboard_nav_member_index = i32::try_from(tab_index).unwrap_or(i32::MAX);
            self.keyboard_nav_collection_group_tabs = true;
            self.save_layout_slots();
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                        Some(self.hwnd),
                        None,
                        false,
                    );
                }
            }
            self.show_file_group_source_tab_context_menu(screen_point, group_index, &child_id);
            return;
        }

        // Collection-group tabs own their context menu.
        for &container in &widget_containers {
            if !self.retained_widget_container(container) {
                continue;
            }
            let Some((group_index, widget_data)) = self.widget_for_container(container) else {
                continue;
            };
            // SAFETY: the widget data pointer is owned by the app.
            if unsafe { (*widget_data).widget_type } != DesktopWidgetType::CollectionGroup {
                continue;
            }
            let Some(instance_index) = self.widget_instance_index_for_data(group_index) else {
                continue;
            };
            let WidgetInstance::CollectionGroup(group) = &*self.widget_instances[instance_index]
            else {
                continue;
            };
            let collection_id = group.category_id_at_point(point);
            if collection_id.is_empty() {
                continue;
            }
            let Some(child_index) = self.find_widget_index_by_id(&collection_id) else {
                break;
            };
            let child_ids = group.visible_collection_ids();
            let tab_index = child_ids
                .iter()
                .position(|id| *id == collection_id)
                .unwrap_or(0);

            self.clear_selection();
            self.widgets[group_index].active_category_id = collection_id.clone();
            self.widgets[group_index].scroll_offset = 0;
            self.widgets[child_index].selected = true;
            if let Some(group) = self.collection_group_mut(group_index) {
                group.invalidate_filter_cache();
                group.ensure_tab_visible(tab_index);
            }
            self.keyboard_nav_inside_widget = true;
            self.keyboard_nav_widget_index = group_index;
            self.keyboard_nav_member_index = i32::try_from(tab_index).unwrap_or(i32::MAX);
            self.keyboard_nav_collection_group_tabs = true;
            self.save_layout_slots();
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                        Some(self.hwnd),
                        None,
                        false,
                    );
                }
            }
            self.show_collection_group_tab_context_menu(
                screen_point,
                group_index,
                &collection_id,
            );
            return;
        }

        // Check widget member items first; otherwise the widget frame menu
        // steals member right-clicks.
        for &container in &widget_containers {
            if !self.retained_widget_container(container) {
                continue;
            }
            let Some((widget_index, widget_data)) = self.widget_for_container(container) else {
                continue;
            };
            let Some(instance_index) = self.widget_instance_index_for_data(widget_index) else {
                continue;
            };
            let instance = &*self.widget_instances[instance_index];
            let Some(widget_container) = instance.widget_container_ref() else {
                continue;
            };
            let widget_hit = widget_instance_hit_test(instance, point);
            if matches!(widget_hit, WidgetHit::MoveHandle | WidgetHit::ResizeHandle) {
                continue;
            }
            let body_rect = widget_container.body_rect();
            // SAFETY: the container pointer is owned by the app runtime tree.
            let slots = unsafe { (&mut *container).slots() };
            for slot in slots {
                let bounds = slot.bounds();
                if !pt_in_rect(&bounds, point) || !pt_in_rect(&body_rect, point) {
                    continue;
                }
                let Some(slot_item) = slot.item() else {
                    continue;
                };
                // SAFETY: the slot owns a non-owning pointer to the item.
                let kind = unsafe { (*slot_item).kind() };
                let is_desktop_icon = kind == ItemKind::DesktopIcon;
                let is_folder_icon = kind == ItemKind::FolderEntryIcon;
                let desktop_item_ptr: *mut crate::types::DesktopItem = if is_desktop_icon {
                    // SAFETY: the item kind was checked above.
                    unsafe { (*(slot_item as *mut DesktopIcon)).desktop_item() }
                } else {
                    std::ptr::null_mut()
                };
                let slot_item_kind = if is_desktop_icon {
                    SlotItemKind::DesktopItem
                } else if is_folder_icon {
                    SlotItemKind::FolderEntry
                } else {
                    SlotItemKind::None
                };
                let protected = !desktop_item_ptr.is_null()
                    // SAFETY: the desktop item pointer belongs to the model.
                    && self.is_protected_desktop_icon(unsafe { &*desktop_item_ptr });
                // SAFETY: container is owned by the app runtime tree.
                let menu_kind = resolve_slot_item_menu(
                    unsafe { (*container).slot_surface_kind() },
                    slot_item_kind,
                    protected,
                );
                if desktop_item_ptr.is_null() {
                    let entry = if is_folder_icon {
                        // SAFETY: the item kind was checked above.
                        unsafe { (*(slot_item as *mut FolderEntryIcon)).folder_entry() }
                    } else {
                        std::ptr::null_mut()
                    };
                    if entry.is_null() {
                        break;
                    }
                    if menu_kind != ContextMenuKind::FolderEntry {
                        break;
                    }
                    // FileGroup slots clone hosted entries; resolve the real
                    // source widget before matching the member index.
                    // SAFETY: the widget data pointer is owned by the app.
                    let source_data = if unsafe { (*widget_data).widget_type }
                        == DesktopWidgetType::FileGroup
                    {
                        let WidgetInstance::FileGroup(group) =
                            &*self.widget_instances[instance_index]
                        else {
                            break;
                        };
                        let Some(source) = group.source_container_for_item(slot_item) else {
                            break;
                        };
                        // SAFETY: the hosted source lives in the group cache.
                        let Some(data) = (unsafe { (*source).data_ptr() }) else {
                            break;
                        };
                        data
                    } else {
                        widget_data
                    };
                    let Some(source_widget_index) = self.widget_index_for_data_ptr(source_data)
                    else {
                        break;
                    };
                    let Some(member_index) =
                        self.widgets[source_widget_index]
                            .folder_entries
                            .iter()
                            .position(|candidate| {
                                std::ptr::eq(
                                    candidate as *const FolderEntry,
                                    entry as *const FolderEntry,
                                )
                            })
                    else {
                        break;
                    };
                    let parent_widget_index = widget_index;
                    // SAFETY: the entry belongs to the source widget.
                    if should_preserve_selection_on_right_click(unsafe { (*entry).selected }) {
                        self.clear_selection_outside_widget(parent_widget_index);
                    } else {
                        self.clear_selection();
                    }
                    self.widgets[parent_widget_index].selected = true;
                    // SAFETY: the entry lives in the source widget vector.
                    if !unsafe { (*entry).selected } {
                        self.widgets[source_widget_index].folder_entries[member_index]
                            .selected = true;
                    }
                    if !self.hwnd.0.is_null() {
                        // SAFETY: plain invalidation of the overlay window.
                        unsafe {
                            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                                Some(self.hwnd),
                                None,
                                false,
                            );
                        }
                    }
                    self.show_folder_entry_context_menu(
                        screen_point,
                        source_widget_index,
                        member_index,
                    );
                    return;
                }

                let key = unsafe { (*desktop_item_ptr).layout_key.clone() };
                let Some(item_index) = self.find_item_index_by_key(&key) else {
                    break;
                };
                if menu_kind != ContextMenuKind::DesktopItem
                    && menu_kind != ContextMenuKind::ShellDesktopItem
                {
                    break;
                }
                if !self.items[item_index].selected {
                    self.select_only(item_index as i32);
                }
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the overlay window.
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(self.hwnd),
                            None,
                            false,
                        );
                    }
                }
                if self.is_protected_desktop_icon(&self.items[item_index]) {
                    self.show_shell_context_menu(
                        screen_point,
                        item_index as i32,
                        None,
                        None,
                    );
                } else {
                    self.show_item_context_menu(
                        screen_point,
                        item_index as i32,
                        false,
                        None,
                        None,
                        false,
                    );
                }
                return;
            }
        }

        // Check widget hit after member items.
        let widget_containers_ascending: Vec<ContainerPtr> = self.widget_container_ptrs.to_vec();
        let mut hit_widget: Option<usize> = None;
        'widget_hit: for widget_index in 0..self.widgets.len() {
            if self.desktop_icons_hidden && !self.widgets[widget_index].keep_when_desktop_hidden {
                continue;
            }
            let widget_data = &self.widgets[widget_index] as *const DesktopWidget
                as *mut DesktopWidget;
            for &container in &widget_containers_ascending {
                let Some(data) = self
                    .container_widget_data
                    .get(&((container as *mut ()) as usize))
                    .copied()
                else {
                    continue;
                };
                if data.is_null() || !std::ptr::eq(data, widget_data) {
                    continue;
                }
                let Some(instance_index) = self.widget_instance_index_for_data(widget_index) else {
                    continue;
                };
                let instance = &*self.widget_instances[instance_index];
                if instance.widget_container_ref().is_none() {
                    continue;
                }
                if widget_instance_hit_test(instance, point) != WidgetHit::None {
                    hit_widget = Some(widget_index);
                    break 'widget_hit;
                }
            }
        }
        if let Some(hit_index) = hit_widget {
            let hit_data = &self.widgets[hit_index] as *const DesktopWidget as *mut DesktopWidget;
            for &container in &widget_containers_ascending {
                let Some(data) = self
                    .container_widget_data
                    .get(&((container as *mut ()) as usize))
                    .copied()
                else {
                    continue;
                };
                if data.is_null() || !std::ptr::eq(data, hit_data) {
                    continue;
                }
                // SAFETY: container is owned by the app runtime tree.
                if resolve_container_menu(unsafe { (*container).slot_surface_kind() })
                    != ContextMenuKind::Widget
                {
                    break;
                }
                self.select_widget_only(hit_index);
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the overlay window.
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(self.hwnd),
                            None,
                            false,
                        );
                    }
                }
                self.show_widget_context_menu(screen_point, hit_index, None);
                return;
            }
        }

        if let Some(widget_index) = self.hit_test_standalone_widget_index(point) {
            self.select_widget_only(widget_index);
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                        Some(self.hwnd),
                        None,
                        false,
                    );
                }
            }
            self.show_widget_context_menu(screen_point, widget_index, None);
            return;
        }

        if self.is_point_over_widget_chrome(point) {
            self.clear_selection();
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                        Some(self.hwnd),
                        None,
                        false,
                    );
                }
            }
            self.show_background_context_menu(screen_point);
            return;
        }

        let item_index = self.hit_test_item(point);
        if item_index >= 0 && !self.items[item_index as usize].selected {
            self.select_only(item_index);
        } else if item_index < 0 {
            self.clear_selection();
        }
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                    Some(self.hwnd),
                    None,
                    false,
                );
            }
        }

        if item_index >= 0 {
            let protected = self.is_protected_desktop_icon(&self.items[item_index as usize]);
            let menu_kind = resolve_slot_item_menu(
                crate::core::slot_contract::SlotSurfaceKind::Desktop,
                SlotItemKind::DesktopItem,
                protected,
            );
            if menu_kind == ContextMenuKind::ShellDesktopItem {
                self.show_shell_context_menu(screen_point, item_index, None, None);
            } else if menu_kind == ContextMenuKind::DesktopItem {
                self.show_item_context_menu(
                    screen_point,
                    item_index,
                    false,
                    None,
                    None,
                    false,
                );
            }
        } else {
            self.show_background_context_menu(screen_point);
        }
    }
}
