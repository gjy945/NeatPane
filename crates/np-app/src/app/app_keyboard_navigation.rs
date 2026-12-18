//! Port of the legacy `src/app/app_keyboard_navigation.cpp`.

use std::collections::HashSet;

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

use crate::app::desktop_app::DesktopApp;
use crate::core::drop_model::DropAction;
use crate::core::item::Item;
use crate::types::{DesktopWidget, DesktopWidgetType};
use crate::utils::{is_rect_empty_rect, to_upper_invariant};
use crate::widgets::widget_base::WidgetInstance;

const VK_UP_CODE: usize = 0x26;
const VK_DOWN_CODE: usize = 0x28;
const VK_LEFT_CODE: usize = 0x25;
const VK_RIGHT_CODE: usize = 0x27;

fn point_in_rect(rect: &RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

fn spans_overlap(a: i32, len_a: i32, b: i32, len_b: i32) -> bool {
    a < b + len_b && b < a + len_a
}

/// One navigable target of `NavigateDesktopGrid`.
struct GridTarget {
    is_widget: bool,
    index: usize,
    column: i32,
    row: i32,
    col_span: i32,
    row_span: i32,
    page_id: String,
}

impl DesktopApp {
    /// Marks the overlay window for repaint.
    fn invalidate_navigation_window(&self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the app-owned overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    /// Returns the runtime widget instance backing `widget_index`.
    pub(crate) fn widget_instance_index_for_data(&self, widget_index: usize) -> Option<usize> {
        let data = &self.widgets[widget_index] as *const DesktopWidget as *mut DesktopWidget;
        self.widget_instances
            .iter()
            .position(|instance| Item::widget_data(&**instance) == Some(data))
    }

    pub(crate) fn file_group_mut(
        &mut self,
        widget_index: usize,
    ) -> Option<&mut crate::widgets::file_group::FileGroup> {
        let instance_index = self.widget_instance_index_for_data(widget_index)?;
        match &mut *self.widget_instances[instance_index] {
            WidgetInstance::FileGroup(group) => Some(group),
            _ => None,
        }
    }

    pub(crate) fn collection_group_mut(
        &mut self,
        widget_index: usize,
    ) -> Option<&mut crate::widgets::collection_group::CollectionGroup> {
        let instance_index = self.widget_instance_index_for_data(widget_index)?;
        match &mut *self.widget_instances[instance_index] {
            WidgetInstance::CollectionGroup(group) => Some(group),
            _ => None,
        }
    }

    /// Legacy `RefreshDragHintFromKeyboard`.
    pub(crate) fn refresh_drag_hint_from_keyboard(&mut self) {
        if !self.drag_session.is_active() && !self.drag_drop_controller.is_transport_active() {
            return;
        }

        // SAFETY: plain key-state queries.
        let mut mods = 0;
        if (unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000) != 0 {
            mods |= 0x0008;
        }
        if (unsafe { GetAsyncKeyState(VK_MENU.0 as i32) } as u16 & 0x8000) != 0 {
            mods |= 0x0020;
        }
        if (unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) } as u16 & 0x8000) != 0 {
            mods |= 0x0004;
        }
        if self.drag_session.is_active() {
            let default_action = if self.drag_drop_controller.is_external_drag_active() {
                DropAction::Copy
            } else {
                DropAction::Move
            };
            self.drag_session
                .update_action_from_mods(mods, default_action);
        }

        let current_point = self.drag_session.current_point();
        let mut hint = self.get_dock_drag_out_removal_hint(current_point);
        if hint.is_empty() {
            hint = self.ole_drag_hint(
                self.drag_session.target_container(),
                self.drag_session.target_slot(),
                self.drag_session.target_region(),
                true,
                mods,
            );
        }

        if self.drag_drop_controller.is_transport_active() {
            let mut screen_point = current_point;
            // SAFETY: plain client-to-screen mapping.
            let _ = unsafe {
                windows::Win32::Graphics::Gdi::ClientToScreen(self.hwnd, &mut screen_point)
            };
            self.show_drag_hint_window_screen(screen_point, &hint);
            // SAFETY: synchronous repaint of the current frame.
            unsafe { self.on_paint(None) };
            self.invalidate_floating_dock_window(true);
        } else {
            self.show_drag_hint_window(current_point, &hint);
            self.invalidate_navigation_window();
        }
    }

    /// Legacy `InvokeSelectedShellVerb`.
    pub(crate) fn invoke_selected_shell_verb(&mut self, verb: &str) {
        use windows::Win32::UI::Shell::IContextMenu;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let mut pidls = Vec::new();
        for item in &self.items {
            if item.selected && !item.child_pidl.get().is_null() {
                pidls.push(item.child_pidl.get().cast_const());
            }
        }
        if pidls.is_empty() {
            return;
        }
        let Some(desktop_folder) = self.desktop_folder.as_ref() else {
            return;
        };

        let verb_ansi: Vec<u8> = verb.bytes().chain(std::iter::once(0)).collect();
        let verb_wide: Vec<u16> = verb.encode_utf16().chain(std::iter::once(0)).collect();
        let info = windows::Win32::UI::Shell::CMINVOKECOMMANDINFOEX {
            cbSize: std::mem::size_of::<windows::Win32::UI::Shell::CMINVOKECOMMANDINFOEX>()
                as u32,
            fMask: 0x0000_4000 | 0x0000_0002, // CMIC_MASK_UNICODE | CMIC_MASK_HWND
            hwnd: self.shell_dialog_owner_hwnd(),
            lpVerb: windows::core::PCSTR(verb_ansi.as_ptr()),
            lpVerbW: windows::core::PCWSTR(verb_wide.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: the child PIDLs belong to the shell desktop folder and live
        // for the duration of the call.
        let Ok(context_menu) =
            (unsafe { desktop_folder.GetUIObjectOf::<IContextMenu>(self.hwnd, &pidls, None) })
        else {
            return;
        };
        let succeeded = crate::crashlog::safe_invoke_command(&context_menu, &info);
        if succeeded {
            self.reload_items();
        }
    }

    /// Legacy `NavigateDesktopGrid`.
    pub(crate) fn navigate_desktop_grid(&mut self, arrow_key: usize) {
        if self.items.is_empty() && self.widgets.is_empty() {
            return;
        }

        let mut visible_page_ids: HashSet<String> = HashSet::new();
        for page in &self.grid_pages {
            if !page.id.is_empty() {
                visible_page_ids.insert(page.id.clone());
            }
        }
        let has_visible_pages = !visible_page_ids.is_empty();

        let mut targets: Vec<GridTarget> = Vec::new();
        for (index, item) in self.items.iter().enumerate() {
            if item.name.is_empty() {
                continue;
            }
            if is_rect_empty_rect(&item.bounds) {
                continue;
            }
            if self
                .collected_keys_cache
                .contains(&to_upper_invariant(&item.layout_key))
            {
                continue;
            }
            if has_visible_pages && !visible_page_ids.contains(&item.grid_cell.page_id) {
                continue;
            }
            targets.push(GridTarget {
                is_widget: false,
                index,
                column: item.grid_cell.column,
                row: item.grid_cell.row,
                col_span: item.grid_span.columns,
                row_span: item.grid_span.rows,
                page_id: item.grid_cell.page_id.clone(),
            });
        }
        for (index, widget) in self.widgets.iter().enumerate() {
            if self.is_grouped_widget(widget) {
                continue;
            }
            if has_visible_pages && !visible_page_ids.contains(&widget.grid_cell.page_id) {
                continue;
            }
            targets.push(GridTarget {
                is_widget: true,
                index,
                column: widget.grid_cell.column,
                row: widget.grid_cell.row,
                col_span: widget.grid_span.columns,
                row_span: widget.grid_span.rows,
                page_id: widget.grid_cell.page_id.clone(),
            });
        }
        if targets.is_empty() {
            return;
        }

        targets.sort_by(|a, b| {
            if a.column != b.column {
                return a.column.cmp(&b.column);
            }
            a.row.cmp(&b.row)
        });

        let mut current_index: Option<usize> = None;
        for (index, target) in targets.iter().enumerate() {
            let selected = if target.is_widget {
                self.widgets[target.index].selected
            } else {
                self.items[target.index].selected
            };
            if selected {
                current_index = Some(index);
                break;
            }
        }

        let Some(current_index) = current_index else {
            // No selection: pick the first target on the page under the mouse.
            self.clear_selection();
            let mut mouse_page_id = String::new();
            let mut screen_point = POINT::default();
            // SAFETY: plain cursor query.
            if unsafe { GetCursorPos(&mut screen_point) }.is_ok() {
                for page in &self.grid_pages {
                    if !page.id.is_empty() && point_in_rect(&page.work_area, screen_point) {
                        mouse_page_id = page.id.clone();
                        break;
                    }
                }
            }
            let mut first_idx = 0usize;
            if !mouse_page_id.is_empty() {
                match targets.iter().position(|target| target.page_id == mouse_page_id) {
                    Some(index) => first_idx = index,
                    None => first_idx = 0,
                }
            }
            let first = &targets[first_idx];
            if first.is_widget {
                self.widgets[first.index].selected = true;
            } else {
                self.items[first.index].selected = true;
            }
            self.invalidate_navigation_window();
            return;
        };

        let current = &targets[current_index];
        let mut next_index: Option<usize> = None;

        match arrow_key {
            VK_UP_CODE => {
                let mut best_row = -1;
                for (index, target) in targets.iter().enumerate() {
                    if index == current_index {
                        continue;
                    }
                    if target.page_id == current.page_id
                        && spans_overlap(
                            current.column,
                            current.col_span,
                            target.column,
                            target.col_span,
                        )
                        && target.row < current.row
                        && target.row > best_row
                    {
                        best_row = target.row;
                        next_index = Some(index);
                    }
                }
            }
            VK_DOWN_CODE => {
                let mut best_row = -1;
                for (index, target) in targets.iter().enumerate() {
                    if index == current_index {
                        continue;
                    }
                    if target.page_id == current.page_id
                        && spans_overlap(
                            current.column,
                            current.col_span,
                            target.column,
                            target.col_span,
                        )
                        && target.row > current.row
                        && (best_row < 0 || target.row < best_row)
                    {
                        best_row = target.row;
                        next_index = Some(index);
                    }
                }
            }
            VK_LEFT_CODE => {
                let mut best_col = -1;
                for (index, target) in targets.iter().enumerate() {
                    if index == current_index {
                        continue;
                    }
                    if target.page_id == current.page_id
                        && spans_overlap(
                            current.row,
                            current.row_span,
                            target.row,
                            target.row_span,
                        )
                        && target.column < current.column
                        && target.column > best_col
                    {
                        best_col = target.column;
                        next_index = Some(index);
                    }
                }
                if next_index.is_none() {
                    let mut best_row = -1;
                    for target in &targets {
                        if target.page_id == current.page_id
                            && target.row < current.row
                            && target.row > best_row
                        {
                            best_row = target.row;
                        }
                    }
                    if best_row >= 0 {
                        let mut best_col = -1;
                        for (index, target) in targets.iter().enumerate() {
                            if target.page_id == current.page_id
                                && target.row == best_row
                                && (best_col < 0 || target.column > best_col)
                            {
                                best_col = target.column;
                                next_index = Some(index);
                            }
                        }
                    }
                }
            }
            VK_RIGHT_CODE => {
                let mut best_col = -1;
                for (index, target) in targets.iter().enumerate() {
                    if index == current_index {
                        continue;
                    }
                    if target.page_id == current.page_id
                        && spans_overlap(
                            current.row,
                            current.row_span,
                            target.row,
                            target.row_span,
                        )
                        && target.column > current.column
                        && (best_col < 0 || target.column < best_col)
                    {
                        best_col = target.column;
                        next_index = Some(index);
                    }
                }
                if next_index.is_none() {
                    let mut best_row = -1;
                    for target in &targets {
                        if target.page_id == current.page_id
                            && target.row > current.row
                            && (best_row < 0 || target.row < best_row)
                        {
                            best_row = target.row;
                        }
                    }
                    if best_row >= 0 {
                        let mut best_col = -1;
                        for (index, target) in targets.iter().enumerate() {
                            if target.page_id == current.page_id
                                && target.row == best_row
                                && (best_col < 0 || target.column < best_col)
                            {
                                best_col = target.column;
                                next_index = Some(index);
                            }
                        }
                    }
                }
            }
            _ => return,
        }

        let Some(next_index) = next_index else {
            return;
        };
        self.clear_selection();
        let next = &targets[next_index];
        if next.is_widget {
            self.widgets[next.index].selected = true;
        } else {
            self.items[next.index].selected = true;
        }
        self.invalidate_navigation_window();
    }

    /// Legacy `ScrollWidgetToMember`.
    pub(crate) fn scroll_widget_to_member(&mut self, widget_index: usize, member_index: i32) {
        if widget_index >= self.widgets.len() || member_index < 0 {
            return;
        }
        let Some(instance_index) = self.widget_instance_index_for_data(widget_index) else {
            return;
        };

        let widget_type = self.widgets[widget_index].widget_type;
        let columns = self.widgets[widget_index].grid_span.columns.max(1);
        let widget_list_mode = self.widgets[widget_index].list_mode;
        let widget_date_headers = self.widgets[widget_index].date_headers;
        let list_mode = match widget_type {
            DesktopWidgetType::CollectionGroup
            | DesktopWidgetType::FileGroup
            | DesktopWidgetType::FileCategories
            | DesktopWidgetType::FolderMapping => widget_list_mode || widget_date_headers,
            DesktopWidgetType::Collection => widget_list_mode,
            _ => false,
        };

        let mut member_count = if widget_type == DesktopWidgetType::FolderMapping {
            self.widgets[widget_index].folder_entries.len()
        } else {
            self.widgets[widget_index].item_keys.len()
        };

        let max_scroll = match &mut *self.widget_instances[instance_index] {
            WidgetInstance::Collection(collection) => {
                collection.scroll_max_offset()
            }
            WidgetInstance::CollectionGroup(group) => {
                member_count = group.slot_count();
                group.max_scroll_offset()
            }
            WidgetInstance::FileGroup(group) => {
                member_count = group.slot_count();
                group.max_scroll_offset()
            }
            WidgetInstance::FileCategories(categories) => {
                member_count = categories.slot_count();
                categories.max_scroll_offset()
            }
            WidgetInstance::FolderMapping(mapping) => {
                member_count = mapping.visible_entry_indices().len();
                mapping.max_scroll_offset()
            }
            WidgetInstance::LuaScript(_) | WidgetInstance::Guide(_) => return,
        };
        if max_scroll <= 0 || member_count <= 1 {
            return;
        }

        let members = i32::try_from(member_count).unwrap_or(i32::MAX);
        let total_rows = if list_mode {
            members
        } else {
            (members + columns - 1) / columns
        };
        let row = if list_mode {
            member_index
        } else {
            member_index / columns
        };
        let scroll = if total_rows <= 1 {
            0
        } else {
            i64::from(row) * i64::from(max_scroll) / i64::from(total_rows - 1)
        };
        let scroll = i32::try_from(scroll).unwrap_or(i32::MAX).clamp(0, max_scroll);
        if scroll == self.widgets[widget_index].scroll_offset {
            return;
        }
        self.widgets[widget_index].scroll_offset = scroll;
        match &mut *self.widget_instances[instance_index] {
            WidgetInstance::FileGroup(group) => group.invalidate_hosted_view(),
            WidgetInstance::Collection(collection) => {
                collection.scrolling.container.invalidate_slots();
            }
            WidgetInstance::CollectionGroup(group) => {
                group.scrolling.container.invalidate_slots();
            }
            WidgetInstance::FileCategories(categories) => {
                categories.scrolling.container.invalidate_slots();
            }
            WidgetInstance::FolderMapping(mapping) => {
                mapping.scrolling.container.invalidate_slots();
            }
            WidgetInstance::LuaScript(_) | WidgetInstance::Guide(_) => {}
        }
    }

    /// Legacy `focusSource` lambda of `NavigateWidgetMembers`.
    fn file_group_focus_source(
        &mut self,
        group_widget_index: usize,
        source_ids: &[String],
        index: usize,
        activate: bool,
    ) {
        if index >= source_ids.len() {
            return;
        }
        self.clear_selection();
        if activate {
            self.widgets[group_widget_index].active_category_id = source_ids[index].clone();
            self.widgets[group_widget_index].scroll_offset = 0;
            if let Some(group) = self.file_group_mut(group_widget_index) {
                group.invalidate_hosted_view();
            }
        }
        if let Some(child_index) = self.find_widget_index_by_id(&source_ids[index]) {
            if child_index < self.widgets.len() {
                self.widgets[child_index].selected = true;
            }
        }
        self.keyboard_nav_inside_widget = true;
        self.keyboard_nav_widget_index = group_widget_index;
        self.keyboard_nav_member_index = i32::try_from(index).unwrap_or(i32::MAX);
        self.keyboard_nav_collection_group_tabs = true;
        self.keyboard_nav_file_group_category_tabs = false;
        if let Some(group) = self.file_group_mut(group_widget_index) {
            group.ensure_source_tab_visible(index);
        }
        if activate {
            self.save_layout_slots();
        }
        self.invalidate_navigation_window();
    }

    /// Legacy `focusCategory` lambda of `NavigateWidgetMembers`.
    fn file_group_focus_category(
        &mut self,
        group_widget_index: usize,
        category_ids: &[String],
        active_data: Option<*mut DesktopWidget>,
        index: usize,
        activate: bool,
    ) {
        let Some(active_data) = active_data else {
            return;
        };
        if index >= category_ids.len() {
            return;
        }
        self.clear_selection();
        if activate {
            // SAFETY: the active hosted source's widget data outlives the call.
            unsafe {
                (*active_data).active_category_id = category_ids[index].clone();
            }
            self.widgets[group_widget_index].scroll_offset = 0;
            if let Some(group) = self.file_group_mut(group_widget_index) {
                group.invalidate_hosted_view();
            }
        }
        self.keyboard_nav_inside_widget = true;
        self.keyboard_nav_widget_index = group_widget_index;
        self.keyboard_nav_member_index = i32::try_from(index).unwrap_or(i32::MAX);
        self.keyboard_nav_collection_group_tabs = false;
        self.keyboard_nav_file_group_category_tabs = true;
        if activate {
            self.save_layout_slots();
        }
        self.invalidate_navigation_window();
    }

    /// Legacy `selectItem` lambda of `NavigateWidgetMembers`.
    #[allow(clippy::too_many_arguments)]
    fn file_group_select_item(
        &mut self,
        group_widget_index: usize,
        index: usize,
        group_searching: bool,
        item_keys: &[String],
        folder_indices: &[usize],
        item_count: usize,
        active_data: Option<*mut DesktopWidget>,
    ) {
        if index >= item_count {
            return;
        }
        self.clear_selection();
        if group_searching {
            let item = self
                .file_group_mut(group_widget_index)
                .and_then(|group| group.member_item(index));
            let Some(item) = item else {
                return;
            };
            // SAFETY: the member item is owned by the group's slot cache.
            unsafe {
                (*item).set_selected(true);
            }
        } else if !item_keys.is_empty() {
            let Some(item_index) = self.find_item_index_by_key(&item_keys[index]) else {
                return;
            };
            if item_index >= self.items.len() {
                return;
            }
            self.items[item_index].selected = true;
        } else if let Some(active_data) = active_data {
            let entry_index = folder_indices[index];
            // SAFETY: the active hosted source's widget data outlives the call.
            unsafe {
                let entries = &mut (*active_data).folder_entries;
                if entry_index >= entries.len() {
                    return;
                }
                entries[entry_index].selected = true;
            }
        }
        self.keyboard_nav_inside_widget = true;
        self.keyboard_nav_widget_index = group_widget_index;
        self.keyboard_nav_member_index = i32::try_from(index).unwrap_or(i32::MAX);
        self.keyboard_nav_collection_group_tabs = false;
        self.keyboard_nav_file_group_category_tabs = false;
        self.scroll_widget_to_member(group_widget_index, i32::try_from(index).unwrap_or(i32::MAX));
        self.invalidate_navigation_window();
    }

    /// Legacy `focusTab` lambda of `NavigateWidgetMembers`.
    fn collection_group_focus_tab(
        &mut self,
        group_widget_index: usize,
        child_ids: &[String],
        tab_index: usize,
        activate: bool,
    ) {
        if tab_index >= child_ids.len() {
            return;
        }
        self.clear_selection();
        if activate {
            self.widgets[group_widget_index].active_category_id = child_ids[tab_index].clone();
            self.widgets[group_widget_index].scroll_offset = 0;
            if let Some(group) = self.collection_group_mut(group_widget_index) {
                group.invalidate_filter_cache();
            }
        }
        if let Some(child_index) = self.find_widget_index_by_id(&child_ids[tab_index]) {
            if child_index < self.widgets.len() {
                self.widgets[child_index].selected = true;
            }
        }
        self.keyboard_nav_inside_widget = true;
        self.keyboard_nav_widget_index = group_widget_index;
        self.keyboard_nav_member_index = i32::try_from(tab_index).unwrap_or(i32::MAX);
        self.keyboard_nav_collection_group_tabs = true;
        if let Some(group) = self.collection_group_mut(group_widget_index) {
            group.ensure_tab_visible(tab_index);
        }
        if activate {
            self.save_layout_slots();
        }
        self.invalidate_navigation_window();
    }

    /// Legacy `NavigateWidgetMembers`.
    pub(crate) fn navigate_widget_members(&mut self, arrow_key: usize) {
        let nav_widget_index = self.keyboard_nav_widget_index;
        if nav_widget_index >= self.widgets.len() {
            return;
        }
        let widget_type = self.widgets[nav_widget_index].widget_type;

        if widget_type == DesktopWidgetType::FileGroup {
            self.navigate_file_group_members(arrow_key);
            return;
        }

        if widget_type == DesktopWidgetType::CollectionGroup {
            let child_ids = self
                .collection_group_mut(nav_widget_index)
                .map_or_else(Vec::new, |group| group.visible_collection_ids());
            let active_id = self
                .collection_group_mut(nav_widget_index)
                .map_or_else(String::new, |group| group.get_active_collection_id());
            let active_tab = child_ids
                .iter()
                .position(|id| *id == active_id)
                .unwrap_or(0);

            if self.keyboard_nav_collection_group_tabs {
                if child_ids.is_empty() {
                    return;
                }
                let current_tab = if self.keyboard_nav_member_index >= 0 {
                    usize::try_from(self.keyboard_nav_member_index)
                        .unwrap_or(0)
                        .min(child_ids.len() - 1)
                } else {
                    active_tab
                };
                if arrow_key == VK_LEFT_CODE {
                    if current_tab == 0 {
                        return;
                    }
                    self.collection_group_focus_tab(
                        nav_widget_index,
                        &child_ids,
                        current_tab - 1,
                        true,
                    );
                } else if arrow_key == VK_RIGHT_CODE {
                    if current_tab + 1 >= child_ids.len() {
                        return;
                    }
                    self.collection_group_focus_tab(
                        nav_widget_index,
                        &child_ids,
                        current_tab + 1,
                        true,
                    );
                } else if arrow_key == VK_DOWN_CODE {
                    let keys = self
                        .collection_group_mut(nav_widget_index)
                        .map_or_else(Vec::new, |group| group.visible_item_keys());
                    if keys.is_empty() {
                        return;
                    }
                    let Some(item_index) = self.find_item_index_by_key(&keys[0]) else {
                        return;
                    };
                    if item_index >= self.items.len() {
                        return;
                    }
                    self.clear_selection();
                    self.items[item_index].selected = true;
                    self.keyboard_nav_inside_widget = true;
                    self.keyboard_nav_widget_index = nav_widget_index;
                    self.keyboard_nav_member_index = 0;
                    self.keyboard_nav_collection_group_tabs = false;
                    self.scroll_widget_to_member(nav_widget_index, 0);
                    self.invalidate_navigation_window();
                }
                return;
            }

            if arrow_key == VK_UP_CODE && !child_ids.is_empty() {
                let keys = self
                    .collection_group_mut(nav_widget_index)
                    .map_or_else(Vec::new, |group| group.visible_item_keys());
                let mut current = self.keyboard_nav_member_index;
                for (index, key) in keys.iter().enumerate() {
                    let Some(item_index) = self.find_item_index_by_key(key) else {
                        continue;
                    };
                    if item_index < self.items.len() && self.items[item_index].selected {
                        current = i32::try_from(index).unwrap_or(i32::MAX);
                        break;
                    }
                }
                let columns = if self.widgets[nav_widget_index].list_mode {
                    1
                } else {
                    self.widgets[nav_widget_index].grid_span.columns.max(1)
                };
                if (0..columns).contains(&current) {
                    self.collection_group_focus_tab(nav_widget_index, &child_ids, active_tab, false);
                    return;
                }
            }
        }

        // Shared member-grid navigation.
        let (mut member_count, columns, is_list_mode) = match widget_type {
            DesktopWidgetType::CollectionGroup => {
                let mut columns = self.widgets[nav_widget_index].grid_span.columns.max(1);
                let mut is_list_mode = false;
                if self.widgets[nav_widget_index].list_mode {
                    columns = 1;
                    is_list_mode = true;
                }
                (0usize, columns, is_list_mode)
            }
            DesktopWidgetType::Collection | DesktopWidgetType::FileCategories => {
                let mut columns = self.widgets[nav_widget_index].grid_span.columns.max(1);
                let mut is_list_mode = false;
                if self.widgets[nav_widget_index].list_mode
                    || self.widgets[nav_widget_index].date_headers
                {
                    columns = 1;
                    is_list_mode = true;
                }
                (
                    self.widgets[nav_widget_index].item_keys.len(),
                    columns,
                    is_list_mode,
                )
            }
            DesktopWidgetType::FolderMapping => {
                let mut columns = self.widgets[nav_widget_index].grid_span.columns.max(1);
                let mut is_list_mode = false;
                if self.widgets[nav_widget_index].list_mode
                    || self.widgets[nav_widget_index].date_headers
                {
                    columns = 1;
                    is_list_mode = true;
                }
                (
                    self.widgets[nav_widget_index].folder_entries.len(),
                    columns,
                    is_list_mode,
                )
            }
            _ => return,
        };

        // Collection popup column override is added with the popup suite.

        let mut visible_keys: Vec<String> = Vec::new();
        let mut visible_folder_indices: Vec<usize> = Vec::new();
        match widget_type {
            DesktopWidgetType::CollectionGroup => {
                visible_keys = self
                    .collection_group_mut(nav_widget_index)
                    .map_or_else(Vec::new, |group| group.visible_item_keys());
                member_count = visible_keys.len();
                if member_count == 0 {
                    return;
                }
            }
            DesktopWidgetType::FileCategories => {
                let instance_index = self.widget_instance_index_for_data(nav_widget_index);
                if let Some(instance_index) = instance_index {
                    if let WidgetInstance::FileCategories(categories) =
                        &*self.widget_instances[instance_index]
                    {
                        visible_keys = categories.search_result_keys();
                    }
                }
                member_count = visible_keys.len();
                if member_count == 0 {
                    return;
                }
            }
            DesktopWidgetType::FolderMapping => {
                let instance_index = self.widget_instance_index_for_data(nav_widget_index);
                if let Some(instance_index) = instance_index {
                    if let WidgetInstance::FolderMapping(mapping) =
                        &*self.widget_instances[instance_index]
                    {
                        visible_folder_indices = mapping.visible_entry_indices();
                    }
                }
                member_count = visible_folder_indices.len();
                if member_count == 0 {
                    return;
                }
            }
            _ => {
                if member_count == 0 {
                    return;
                }
            }
        }

        let mut current_idx = if self.keyboard_nav_member_index < 0 {
            0usize
        } else {
            usize::try_from(self.keyboard_nav_member_index).unwrap_or(0)
        };

        if !visible_keys.is_empty() {
            let mut found: Option<usize> = None;
            for (index, key) in visible_keys.iter().enumerate() {
                if let Some(item_index) = self.find_item_index_by_key(key) {
                    if self.items[item_index].selected {
                        found = Some(index);
                        break;
                    }
                }
            }
            current_idx = found.unwrap_or(0);
        } else if !visible_folder_indices.is_empty() {
            let mut found: Option<usize> = None;
            for (index, entry_index) in visible_folder_indices.iter().enumerate() {
                if *entry_index < self.widgets[nav_widget_index].folder_entries.len()
                    && self.widgets[nav_widget_index].folder_entries[*entry_index].selected
                {
                    found = Some(index);
                    break;
                }
            }
            current_idx = found.unwrap_or(0);
        }

        let current_col = i32::try_from(current_idx).unwrap_or(0) % columns;
        let current_row = i32::try_from(current_idx).unwrap_or(0) / columns;
        let members = i32::try_from(member_count).unwrap_or(i32::MAX);
        let total_rows = (members + columns - 1) / columns;

        let mut next_row = current_row;
        let mut next_col = current_col;
        match arrow_key {
            VK_UP_CODE => {
                next_row -= 1;
                if next_row < 0 {
                    return;
                }
            }
            VK_DOWN_CODE => {
                next_row += 1;
                if next_row >= total_rows {
                    return;
                }
            }
            VK_LEFT_CODE => {
                if is_list_mode {
                    if current_idx == 0 {
                        return;
                    }
                } else {
                    next_col -= 1;
                    if next_col < 0 {
                        next_row -= 1;
                        if next_row < 0 {
                            return;
                        }
                        next_col = columns - 1;
                    }
                }
            }
            VK_RIGHT_CODE => {
                if is_list_mode {
                    if current_idx + 1 >= member_count {
                        return;
                    }
                } else {
                    next_col += 1;
                    if next_col >= columns {
                        next_row += 1;
                        if next_row >= total_rows {
                            return;
                        }
                        next_col = 0;
                    }
                }
            }
            _ => return,
        }

        let next_idx: i64 = if is_list_mode {
            let value = if arrow_key == VK_UP_CODE || arrow_key == VK_LEFT_CODE {
                i64::try_from(current_idx).unwrap_or(0) - 1
            } else {
                i64::try_from(current_idx).unwrap_or(0) + 1
            };
            if value < 0 || value >= i64::try_from(member_count).unwrap_or(0) {
                return;
            }
            value
        } else {
            let value = i64::from(next_row) * i64::from(columns) + i64::from(next_col);
            if value < 0 || value >= i64::try_from(member_count).unwrap_or(0) {
                return;
            }
            value
        };
        let next_idx = usize::try_from(next_idx).unwrap_or(0);
        if next_idx == current_idx {
            return;
        }

        // Clear the previous member selection.
        if widget_type == DesktopWidgetType::FolderMapping {
            if current_idx < visible_folder_indices.len() {
                let entry_index = visible_folder_indices[current_idx];
                if entry_index < self.widgets[nav_widget_index].folder_entries.len() {
                    self.widgets[nav_widget_index].folder_entries[entry_index].selected = false;
                }
            }
        } else if !visible_keys.is_empty() {
            for key in &visible_keys {
                if let Some(item_index) = self.find_item_index_by_key(key) {
                    self.items[item_index].selected = false;
                }
            }
        } else {
            let keys = self.widgets[nav_widget_index].item_keys.clone();
            if current_idx < keys.len() {
                if let Some(item_index) = self.find_item_index_by_key(&keys[current_idx]) {
                    self.items[item_index].selected = false;
                }
            }
        }

        // Select the new member.
        if widget_type == DesktopWidgetType::FolderMapping {
            let entry_index = visible_folder_indices[next_idx];
            if entry_index >= self.widgets[nav_widget_index].folder_entries.len() {
                return;
            }
            self.widgets[nav_widget_index].folder_entries[entry_index].selected = true;
        } else if !visible_keys.is_empty() {
            if let Some(item_index) = self.find_item_index_by_key(&visible_keys[next_idx]) {
                self.items[item_index].selected = true;
            }
        } else {
            let keys = self.widgets[nav_widget_index].item_keys.clone();
            if let Some(key) = keys.get(next_idx) {
                if let Some(item_index) = self.find_item_index_by_key(key) {
                    self.items[item_index].selected = true;
                }
            }
        }

        self.keyboard_nav_member_index = if widget_type == DesktopWidgetType::FolderMapping {
            i32::try_from(visible_folder_indices[next_idx]).unwrap_or(i32::MAX)
        } else {
            i32::try_from(next_idx).unwrap_or(i32::MAX)
        };

        self.scroll_widget_to_member(nav_widget_index, i32::try_from(next_idx).unwrap_or(i32::MAX));

        // Collection large-folder mode: an out-of-inline member opens the
        // popup; moving back inline closes it again.
        if widget_type == DesktopWidgetType::Collection
            && !self.widgets[nav_widget_index].scroll_container_mode
        {
            let columns = self.widgets[nav_widget_index].grid_span.columns.max(1);
            let rows = self.widgets[nav_widget_index].grid_span.rows.max(1);
            let inline_cap = if columns <= 1 && rows <= 1 {
                4
            } else {
                usize::try_from(columns * rows - 1).unwrap_or(0)
            };
            if next_idx >= inline_cap {
                if self.popup_widget_index != nav_widget_index {
                    let anchor = POINT {
                        x: self.widgets[nav_widget_index].bounds.left,
                        y: self.widgets[nav_widget_index].bounds.top,
                    };
                    self.open_collection_popup_at(nav_widget_index, anchor);
                }
            } else if self.popup_widget_index == nav_widget_index
                && (columns > 1 || rows > 1)
            {
                // 退回内联区域时保留刚导航选中的成员项，但仍播放关闭动画。
                self.close_collection_popup(false);
            }
        }

        // Popup scroll follow while the popup stays open.
        if self.popup_widget_index == nav_widget_index
            && self.popup_widget_index < self.widgets.len()
        {
            let popup_widget = self.widgets[nav_widget_index].clone();
            let popup = self.get_collection_popup_rect(&popup_widget);
            let popup_columns = self.get_collection_popup_column_count(popup).max(1);
            let popup_row = i32::try_from(next_idx).unwrap_or(i32::MAX) / popup_columns;
            let cell_h = self.get_collection_popup_cell_height();
            let content = Self::get_collection_popup_content_rect(popup);
            let view_height = (content.bottom - content.top).max(1);
            let target_y = popup_row * cell_h;
            let max_scroll = self.get_collection_popup_max_scroll_offset(&popup_widget, popup);
            if target_y < self.popup_scroll_offset {
                self.popup_scroll_offset = target_y;
            } else if target_y + cell_h > self.popup_scroll_offset + view_height {
                self.popup_scroll_offset = target_y + cell_h - view_height;
            }
            self.popup_scroll_offset = self.popup_scroll_offset.clamp(0, max_scroll);
            self.popup_rect = popup;
        }

        self.invalidate_navigation_window();
    }

    /// File-group branch of `NavigateWidgetMembers`.
    fn navigate_file_group_members(&mut self, arrow_key: usize) {
        let group_index = self.keyboard_nav_widget_index;
        if self.file_group_mut(group_index).is_none() {
            return;
        }

        let widget = &self.widgets[group_index];
        let show_search_box = widget.show_search_box;
        let show_file_categories = widget.show_file_categories;
        let list_mode = widget.list_mode;
        let date_headers = widget.date_headers;
        let columns = if list_mode || date_headers {
            1
        } else {
            widget.grid_span.columns.max(1)
        };

        let (
            source_ids,
            active_source,
            group_searching,
            category_ids,
            active_data,
            active_category,
            item_keys,
            folder_indices,
            item_count,
        ) = {
            let Some(group) = self.file_group_mut(group_index) else {
                return;
            };
            let source_ids = group.visible_source_ids();
            if source_ids.is_empty() {
                return;
            }
            let active_id = group.active_source_id();
            let active_source = source_ids
                .iter()
                .position(|id| *id == active_id)
                .unwrap_or(0);
            let show_category_row =
                show_file_categories && !(show_search_box && !group.scrolling.search_text().is_empty());
            let category_ids = if show_category_row {
                group.hosted_visible_category_ids()
            } else {
                Vec::new()
            };
            let active_data = group.get_active_source_container().and_then(|source| {
                if source.is_null() {
                    return None;
                }
                // SAFETY: the hosted source lives in the group's cache.
                let source = unsafe { &*source };
                match source {
                    crate::widgets::file_group::HostedSource::Categories(categories) => {
                        categories.scrolling.container.widget.data()
                    }
                    crate::widgets::file_group::HostedSource::Mapping(mapping) => {
                        mapping.scrolling.container.widget.data()
                    }
                }
            });
            let active_category = active_data.map_or(0, |data| {
                // SAFETY: the active hosted source's widget data outlives the call.
                let active_id = unsafe { (*data).active_category_id.clone() };
                category_ids
                    .iter()
                    .position(|id| *id == active_id)
                    .unwrap_or(0)
            });
            let group_searching = group.is_group_search_active();
            let item_keys = if group_searching {
                Vec::new()
            } else {
                group.hosted_visible_item_keys()
            };
            let folder_indices = if group_searching {
                Vec::new()
            } else {
                group.hosted_visible_folder_indices()
            };
            let item_count = if group_searching {
                group.slot_count()
            } else if !item_keys.is_empty() {
                item_keys.len()
            } else {
                folder_indices.len()
            };
            (
                source_ids,
                active_source,
                group_searching,
                category_ids,
                active_data,
                active_category,
                item_keys,
                folder_indices,
                item_count,
            )
        };

        if self.keyboard_nav_collection_group_tabs {
            let current = if self.keyboard_nav_member_index >= 0 {
                usize::try_from(self.keyboard_nav_member_index)
                    .unwrap_or(0)
                    .min(source_ids.len() - 1)
            } else {
                active_source
            };
            if arrow_key == VK_LEFT_CODE && current > 0 {
                self.file_group_focus_source(group_index, &source_ids, current - 1, true);
            } else if arrow_key == VK_RIGHT_CODE && current + 1 < source_ids.len() {
                self.file_group_focus_source(group_index, &source_ids, current + 1, true);
            } else if arrow_key == VK_DOWN_CODE {
                if !category_ids.is_empty() {
                    self.file_group_focus_category(
                        group_index,
                        &category_ids,
                        active_data,
                        active_category,
                        false,
                    );
                } else if item_count > 0 {
                    self.file_group_select_item(
                        group_index,
                        0,
                        group_searching,
                        &item_keys,
                        &folder_indices,
                        item_count,
                        active_data,
                    );
                }
            }
            return;
        }
        if self.keyboard_nav_file_group_category_tabs {
            if category_ids.is_empty() {
                self.file_group_focus_source(group_index, &source_ids, active_source, false);
                return;
            }
            let current = if self.keyboard_nav_member_index >= 0 {
                usize::try_from(self.keyboard_nav_member_index)
                    .unwrap_or(0)
                    .min(category_ids.len() - 1)
            } else {
                active_category
            };
            if arrow_key == VK_LEFT_CODE && current > 0 {
                self.file_group_focus_category(
                    group_index,
                    &category_ids,
                    active_data,
                    current - 1,
                    true,
                );
            } else if arrow_key == VK_RIGHT_CODE && current + 1 < category_ids.len() {
                self.file_group_focus_category(
                    group_index,
                    &category_ids,
                    active_data,
                    current + 1,
                    true,
                );
            } else if arrow_key == VK_UP_CODE {
                self.file_group_focus_source(group_index, &source_ids, active_source, false);
            } else if arrow_key == VK_DOWN_CODE && item_count > 0 {
                self.file_group_select_item(
                    group_index,
                    0,
                    group_searching,
                    &item_keys,
                    &folder_indices,
                    item_count,
                    active_data,
                );
            }
            return;
        }

        if item_count == 0 {
            if group_searching {
                return;
            }
            if !category_ids.is_empty() {
                self.file_group_focus_category(
                    group_index,
                    &category_ids,
                    active_data,
                    active_category,
                    false,
                );
            } else {
                self.file_group_focus_source(group_index, &source_ids, active_source, false);
            }
            return;
        }
        let current = if self.keyboard_nav_member_index >= 0 {
            usize::try_from(self.keyboard_nav_member_index)
                .unwrap_or(0)
                .min(item_count - 1)
        } else {
            0
        };
        if arrow_key == VK_UP_CODE && current < usize::try_from(columns).unwrap_or(1) {
            if group_searching {
                return;
            }
            if !category_ids.is_empty() {
                self.file_group_focus_category(
                    group_index,
                    &category_ids,
                    active_data,
                    active_category,
                    false,
                );
            } else {
                self.file_group_focus_source(group_index, &source_ids, active_source, false);
            }
            return;
        }
        let mut next = i64::try_from(current).unwrap_or(0);
        let columns = i64::from(columns);
        match arrow_key {
            VK_UP_CODE => next -= columns,
            VK_DOWN_CODE => next += columns,
            VK_LEFT_CODE => next -= 1,
            VK_RIGHT_CODE => next += 1,
            _ => return,
        }
        if next >= 0 && next < i64::try_from(item_count).unwrap_or(0) {
            self.file_group_select_item(
                group_index,
                usize::try_from(next).unwrap_or(0),
                group_searching,
                &item_keys,
                &folder_indices,
                item_count,
                active_data,
            );
        }
    }
}
