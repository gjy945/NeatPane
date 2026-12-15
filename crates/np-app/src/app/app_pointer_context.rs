//! Port of the legacy `src/app/app_pointer_context.cpp` (page navigation and
//! shared pointer helpers; the context-menu half lands with the menu modules).

use windows::Win32::Foundation::{POINT, RECT};

use crate::app::desktop_app::DesktopApp;
use crate::core::dock::DockContainer;

fn pt_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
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
                                    false,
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
                        self.show_shell_context_menu(screen_point, item_index as i32, false, Some(visual), None);
                    } else {
                        self.show_item_context_menu(
                            screen_point,
                            item_index as i32,
                            true,
                            false,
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
                                false,
                                None,
                                None,
                            );
                        } else {
                            self.show_item_context_menu(
                                screen_point,
                                item_index as i32,
                                false,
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
        if context_widget_index.is_none() {
            for container in self.widget_container_ptrs.iter().rev() {
                if container.is_null() {
                    continue;
                }
                let Some(widget_data) = self
                    .container_widget_data
                    .get(&((*container as *mut ()) as usize))
                    .copied()
                else {
                    continue;
                };
                if widget_data.is_null() {
                    continue;
                }
                if self.desktop_icons_hidden {
                    let retained = unsafe { &*widget_data }.keep_when_desktop_hidden;
                    if !retained {
                        continue;
                    }
                }
                let Some(widget_index) = self
                    .widgets
                    .iter()
                    .position(|widget| std::ptr::eq(widget, widget_data))
                else {
                    continue;
                };
                let Some(instance_index) = self.widget_instance_index_for_data(widget_index) else {
                    continue;
                };
                let frame = self.widget_instances[instance_index]
                    .widget_container_ref()
                    .map_or(windows::Win32::Foundation::RECT::default(), crate::widgets::widget_base::WidgetContainer::frame_rect);
                if crate::utils::is_rect_empty_rect(&frame) || !pt_in_rect(&frame, point) {
                    continue;
                }
                context_widget_index = Some(widget_index);
                if context_widget_index.is_some() {
                    break;
                }
            }
        }
        if context_widget_index.is_none() {
            context_widget_index = self.hit_test_standalone_widget_index(point);
        }
        if let Some(widget_index) = context_widget_index {
            self.interaction_pinned_widget_id = self.widgets[widget_index].id.clone();
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
                }
            }
            self.show_widget_context_menu(screen_point, widget_index, None);
        }

        let item_index = self.hit_test_item(point);
        if item_index >= 0 {
            let index = item_index as usize;
            if !self.items[index].selected {
                self.select_only(item_index);
            }
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
                }
            }
            if self.is_protected_desktop_icon(&self.items[index]) {
                self.show_shell_context_menu(screen_point, item_index, false, None, None);
            } else {
                self.show_item_context_menu(screen_point, item_index, false, false, None, None, false);
            }
            return;
        }

        self.show_background_context_menu(screen_point);
    }
}
