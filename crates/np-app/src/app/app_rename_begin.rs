//! Port of the legacy `app_rename_begin.cpp` module: rename command target
//! selection, editor placement and desktop item / widget entry points.

use windows::core::PCWSTR;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::UI::Shell::SHGetPathFromIDListW;

use crate::app::app_rename_editor::inflate_rect;
use crate::app::desktop_app::DesktopApp;
use crate::app::rename_controller::rename_initial_selection_end;
use crate::types::DesktopWidgetType;
use crate::utils::{is_rect_empty_rect, make_rect};
use crate::widgets::widget_base::WidgetInstance;

impl DesktopApp {
    /// Legacy `BeginRenameSelected`.
    pub(crate) fn begin_rename_selected(&mut self, dock_rename_anchor: Option<RECT>) {
        if !self.rename_edit.is_invalid() {
            return;
        }
        self.rename_commit_pending = false;

        if self.is_collection_popup_interactive() && self.dock_folder_popup_open {
            let mut selected_member = usize::MAX;
            let mut selected_count = 0usize;
            for (index, entry) in self
                .dock_folder_popup_widget
                .folder_entries
                .iter()
                .enumerate()
            {
                if !entry.selected {
                    continue;
                }
                selected_member = index;
                selected_count += 1;
            }
            if selected_count == 1 {
                self.begin_rename_dock_folder_popup_entry(selected_member);
                return;
            }
        }

        let mut selected_widget_count = 0;
        let mut selected_widget_index = usize::MAX;
        for (index, widget) in self.widgets.iter().enumerate() {
            if widget.selected {
                selected_widget_count += 1;
                selected_widget_index = index;
            }
        }
        if selected_widget_count == 1 && selected_widget_index < self.widgets.len() {
            if !Self::can_rename_widget(&self.widgets[selected_widget_index]) {
                return;
            }

            let visibility_widget_index =
                self.resolve_rename_visibility_widget_index(selected_widget_index);
            self.rename_controller.begin_widget(selected_widget_index);
            if let Some(anchor) = dock_rename_anchor {
                let title = self.widgets[selected_widget_index].title.clone();
                if !self.begin_dock_anchored_rename(&title, anchor, -1) {
                    self.rename_controller.reset();
                }
                return;
            }

            let widget_id = self.widgets[selected_widget_index].id.clone();
            let mut frame = self.widgets[selected_widget_index].bounds;
            let mut handle = frame;
            let mut found_container = false;
            let mut grouped_tab_rename = false;
            if self.is_grouped_collection(&self.widgets[selected_widget_index]) {
                if let Some(group_index) = self.find_collection_group_index_for_child(&widget_id) {
                    if let Some(tab) = self.collection_group_tab_rect(group_index, &widget_id) {
                        frame = tab;
                        handle = tab;
                        found_container = true;
                        grouped_tab_rename = true;
                    }
                }
            } else if let Some(group_index) = self.find_file_group_index_for_child(&widget_id) {
                if let Some(tab) = self.file_group_source_tab_rect(group_index, &widget_id) {
                    frame = tab;
                    handle = tab;
                    found_container = true;
                    grouped_tab_rename = true;
                }
            }
            if !found_container {
                if let Some(instance_index) =
                    self.widget_instance_index_for_data(selected_widget_index)
                {
                    if let Some(container) =
                        self.widget_instances[instance_index].widget_container_ref()
                    {
                        frame = container.frame_rect();
                        handle = container.move_handle_rect();
                        found_container = true;
                    }
                }
            }
            if !found_container
                && self.widgets[selected_widget_index].widget_type == DesktopWidgetType::LuaScript
            {
                frame = self.get_standalone_widget_frame_rect(&self.widgets[selected_widget_index]);
                handle = self
                    .get_standalone_widget_move_handle_rect(&self.widgets[selected_widget_index]);
            }
            let edit_height = if grouped_tab_rename {
                24.max(handle.bottom - handle.top)
            } else {
                40.max((handle.bottom - handle.top) * 2)
            };
            let mut rect = if grouped_tab_rename {
                make_rect(
                    frame.left + 2,
                    frame.top,
                    frame.right - 2,
                    frame.top + edit_height,
                )
            } else {
                make_rect(
                    frame.left + 4,
                    handle.top,
                    frame.right - 4,
                    handle.top + edit_height,
                )
            };
            inflate_rect(&mut rect, 2, 2);

            let style = if grouped_tab_rename {
                windows::Win32::UI::WindowsAndMessaging::WS_POPUP.0
                    | windows::Win32::UI::WindowsAndMessaging::WS_VISIBLE.0
                    | windows::Win32::UI::WindowsAndMessaging::ES_CENTER as u32
                    | windows::Win32::UI::WindowsAndMessaging::ES_AUTOHSCROLL as u32
            } else {
                windows::Win32::UI::WindowsAndMessaging::WS_POPUP.0
                    | windows::Win32::UI::WindowsAndMessaging::WS_VISIBLE.0
                    | windows::Win32::UI::WindowsAndMessaging::ES_MULTILINE as u32
                    | windows::Win32::UI::WindowsAndMessaging::ES_CENTER as u32
                    | windows::Win32::UI::WindowsAndMessaging::ES_AUTOVSCROLL as u32
                    | windows::Win32::UI::WindowsAndMessaging::ES_WANTRETURN as u32
            };
            let rename_scale = self.get_item_layout_scale(frame);
            let font_px = (self.item_font_size * rename_scale).round() as i32;
            let margin_px = (6.0 * rename_scale).round() as i32;
            let title = self.widgets[selected_widget_index].title.clone();
            if !self.create_rename_edit(rect, &title, style, font_px, margin_px, -1) {
                return;
            }
            if visibility_widget_index < self.widgets.len() {
                self.interaction_pinned_widget_id =
                    self.widgets[visibility_widget_index].id.clone();
                self.invalidate_rename_overlay(false);
            }
            return;
        }

        if let Some((folder_widget, folder_member)) = self.find_single_selected_folder_entry() {
            self.begin_rename_folder_entry(folder_widget, folder_member);
            return;
        }

        let mut selected_count = 0;
        let mut selected_index: i32 = -1;
        for (index, item) in self.items.iter().enumerate() {
            if item.selected {
                selected_count += 1;
                selected_index = index as i32;
            }
        }
        if selected_count != 1 || selected_index < 0 {
            return;
        }
        let selected_index = selected_index as usize;
        if !self.items[selected_index].desktop_icon_clsid.is_empty() {
            return;
        }

        let mut path = [0u16; 260];
        let pidl = self.items[selected_index].absolute_pidl.get();
        if pidl.is_null() {
            return;
        }
        // SAFETY: the PIDL belongs to the desktop item and the buffer is writable.
        if !unsafe { SHGetPathFromIDListW(pidl.cast_const(), &mut path) }.as_bool() {
            return;
        }
        // SAFETY: NUL-terminated path buffer.
        let attributes = unsafe { GetFileAttributesW(PCWSTR(path.as_ptr())) };
        let is_directory =
            attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0;

        self.rename_controller.begin_desktop_item(selected_index);
        let item_name = self.items[selected_index].name.clone();
        if let Some(anchor) = dock_rename_anchor {
            let selection_end = rename_initial_selection_end(&item_name, is_directory);
            if !self.begin_dock_anchored_rename(&item_name, anchor, selection_end) {
                self.rename_controller.reset();
            }
            return;
        }
        let (visible_bounds, visibility_widget_index) =
            self.get_visible_collection_item_bounds(self.rename_controller.index());
        let mut item_bounds = visible_bounds;
        if is_rect_empty_rect(&item_bounds) {
            item_bounds = self.items[selected_index].bounds;
        }
        if is_rect_empty_rect(&item_bounds) {
            self.rename_controller.reset();
            return;
        }
        let mut text_rect = self.get_item_text_rect(item_bounds, true);
        inflate_rect(&mut text_rect, 2, 2);

        let style = windows::Win32::UI::WindowsAndMessaging::WS_POPUP.0
            | windows::Win32::UI::WindowsAndMessaging::WS_VISIBLE.0
            | windows::Win32::UI::WindowsAndMessaging::ES_MULTILINE as u32
            | windows::Win32::UI::WindowsAndMessaging::ES_CENTER as u32
            | windows::Win32::UI::WindowsAndMessaging::ES_AUTOVSCROLL as u32
            | windows::Win32::UI::WindowsAndMessaging::ES_WANTRETURN as u32;
        let rename_scale = self.get_item_layout_scale(item_bounds);
        let font_px = (self.item_font_size * rename_scale).round() as i32;
        let margin_px = (6.0 * rename_scale).round() as i32;
        let selection_end = rename_initial_selection_end(&item_name, is_directory);
        if !self.create_rename_edit(
            text_rect,
            &item_name,
            style,
            font_px,
            margin_px,
            selection_end,
        ) {
            return;
        }
        if visibility_widget_index < self.widgets.len() {
            self.interaction_pinned_widget_id = self.widgets[visibility_widget_index].id.clone();
            self.invalidate_rename_overlay(false);
        }
    }

    /// Tab rect of one collection inside a collection group.
    fn collection_group_tab_rect(&self, group_index: usize, child_id: &str) -> Option<RECT> {
        let instance_index = self.widget_instance_index_for_data(group_index)?;
        match &*self.widget_instances[instance_index] {
            WidgetInstance::CollectionGroup(group) => {
                let rect = group.tab_rect_by_id(child_id);
                (!is_rect_empty_rect(&rect)).then_some(rect)
            }
            _ => None,
        }
    }

    /// Source tab rect of one source inside a file group.
    fn file_group_source_tab_rect(&self, group_index: usize, child_id: &str) -> Option<RECT> {
        let instance_index = self.widget_instance_index_for_data(group_index)?;
        match &*self.widget_instances[instance_index] {
            WidgetInstance::FileGroup(group) => {
                let rect = group.source_tab_rect_by_id(child_id);
                (!is_rect_empty_rect(&rect)).then_some(rect)
            }
            _ => None,
        }
    }

    /// Invalidates the overlay after the rename pin changes.
    fn invalidate_rename_overlay(&self, erase: bool) {
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the app-owned overlay window.
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, erase);
            }
        }
    }
}
