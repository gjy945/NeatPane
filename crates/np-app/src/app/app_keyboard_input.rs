//! Port of the legacy `src/app/app_keyboard_input.cpp`.

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Input::Ime::{
    ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, GCS_COMPSTR, GCS_CURSORPOS,
    GCS_RESULTSTR,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_F2, VK_F5, VK_LEFT, VK_MENU,
    VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP,
};

use crate::app::desktop_app::DesktopApp;
use crate::types::DesktopWidgetType;
use crate::utils::to_upper_invariant;
use crate::widgets::widget_base::{ScrollingItemWidget, WidgetInstance};

const VK_UP_CODE: usize = 0x26;
const VK_DOWN_CODE: usize = 0x28;
const VK_LEFT_CODE: usize = 0x25;
const VK_RIGHT_CODE: usize = 0x27;

impl DesktopApp {
    fn invalidate_keyboard_window(&self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the app-owned overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    /// Feeds the key to the focused widget search box; returns whether it was
    /// consumed.
    pub(crate) fn handle_focused_search_key(&mut self, key: usize) -> bool {
        let mut consumed = false;
        for instance in &mut self.widget_instances {
            let searchable = match &mut **instance {
                WidgetInstance::Collection(widget) => Some(&mut widget.scrolling),
                WidgetInstance::CollectionGroup(widget) => Some(&mut widget.scrolling),
                WidgetInstance::FileGroup(widget) => Some(&mut widget.scrolling),
                WidgetInstance::FileCategories(widget) => Some(&mut widget.scrolling),
                WidgetInstance::FolderMapping(widget) => Some(&mut widget.scrolling),
                WidgetInstance::LuaScript(_) | WidgetInstance::Guide(_) => None,
            };
            if let Some(searchable) = searchable {
                if searchable.is_search_focused() {
                    consumed = searchable.handle_search_key(key);
                    break;
                }
            }
        }
        if consumed {
            self.invalidate_keyboard_window();
        }
        consumed
    }

    /// Legacy `AppendSearchChar` fan-out of `WM_CHAR`.
    pub(crate) fn handle_search_char(&mut self, character: char) {
        let mut appended = false;
        for instance in &mut self.widget_instances {
            let searchable = match &mut **instance {
                WidgetInstance::Collection(widget) => Some(&mut widget.scrolling),
                WidgetInstance::CollectionGroup(widget) => Some(&mut widget.scrolling),
                WidgetInstance::FileGroup(widget) => Some(&mut widget.scrolling),
                WidgetInstance::FileCategories(widget) => Some(&mut widget.scrolling),
                WidgetInstance::FolderMapping(widget) => Some(&mut widget.scrolling),
                WidgetInstance::LuaScript(_) | WidgetInstance::Guide(_) => None,
            };
            if let Some(searchable) = searchable {
                if searchable.is_search_focused() {
                    searchable.append_search_char(character);
                    appended = true;
                    break;
                }
            }
        }
        if appended {
            self.invalidate_keyboard_window();
        }
    }

    /// Returns the focused widget search box, mirroring `focusedSearchWidget`.
    fn focused_searchable_mut(&mut self) -> Option<&mut ScrollingItemWidget> {
        for instance in &mut self.widget_instances {
            let searchable = match &mut **instance {
                WidgetInstance::Collection(widget) => Some(&mut widget.scrolling),
                WidgetInstance::CollectionGroup(widget) => Some(&mut widget.scrolling),
                WidgetInstance::FileGroup(widget) => Some(&mut widget.scrolling),
                WidgetInstance::FileCategories(widget) => Some(&mut widget.scrolling),
                WidgetInstance::FolderMapping(widget) => Some(&mut widget.scrolling),
                WidgetInstance::LuaScript(_) | WidgetInstance::Guide(_) => None,
            };
            if let Some(searchable) = searchable {
                if searchable.is_search_focused() {
                    return Some(searchable);
                }
            }
        }
        None
    }

    /// Legacy `hostInputFocusCallback_`: a Lua text field took the keyboard,
    /// so every search box is blurred and the IME anchor is refreshed.
    pub(crate) fn on_host_input_focus(&mut self) {
        for instance in &mut self.widget_instances {
            let searchable = match &mut **instance {
                WidgetInstance::Collection(widget) => Some(&mut widget.scrolling),
                WidgetInstance::CollectionGroup(widget) => Some(&mut widget.scrolling),
                WidgetInstance::FileGroup(widget) => Some(&mut widget.scrolling),
                WidgetInstance::FileCategories(widget) => Some(&mut widget.scrolling),
                WidgetInstance::FolderMapping(widget) => Some(&mut widget.scrolling),
                WidgetInstance::LuaScript(_) | WidgetInstance::Guide(_) => None,
            };
            if let Some(searchable) = searchable {
                searchable.set_search_focused(false);
            }
        }
        // SAFETY: host input focus follows the desktop interaction window.
        unsafe { self.restore_interaction_input_focus() };
        // SAFETY: refreshes the IME candidate window position.
        unsafe { self.update_host_input_ime_position() };
    }

    /// Legacy `WM_IME_STARTCOMPOSITION` for the widget search box.
    pub(crate) unsafe fn handle_ime_start_composition(&mut self, _hwnd: HWND) -> bool {
        if self
            .widget_engine
            .as_mut()
            .is_some_and(|engine| engine.has_focused_host_input())
        {
            if let Some(engine) = self.widget_engine.as_mut() {
                engine.clear_host_input_composition();
            }
            unsafe { self.update_host_input_ime_position() };
            return true;
        }
        if self.focused_searchable_mut().is_none() {
            return false;
        }
        if let Some(searchable) = self.focused_searchable_mut() {
            searchable.clear_search_composition();
        }
        unsafe { self.update_host_input_ime_position() };
        true
    }

    /// Legacy `WM_IME_COMPOSITION` for the widget search box.
    pub(crate) unsafe fn handle_ime_composition(&mut self, hwnd: HWND, lparam: LPARAM) -> bool {
        if self
            .widget_engine
            .as_mut()
            .is_some_and(|engine| engine.has_focused_host_input())
        {
            // SAFETY: the window was created on this thread.
            let context = unsafe { ImmGetContext(hwnd) };
            if context.is_invalid() {
                return false;
            }
            let flags = lparam.0 as u32;
            if (flags & GCS_RESULTSTR.0) != 0 {
                let result = read_ime_composition_string(context, GCS_RESULTSTR);
                let units: Vec<u16> = result.encode_utf16().collect();
                if let Some(engine) = self.widget_engine.as_mut() {
                    engine.commit_host_input_composition(&units);
                }
            }
            if (flags & (GCS_COMPSTR.0 | GCS_CURSORPOS.0)) != 0 {
                let composition = read_ime_composition_string(context, GCS_COMPSTR);
                // SAFETY: queried through the same IME context.
                let ime_cursor = unsafe { ImmGetCompositionStringW(context, GCS_CURSORPOS, None, 0) };
                let cursor = if ime_cursor >= 0 {
                    ime_cursor as usize
                } else {
                    composition.len()
                };
                let units: Vec<u16> = composition.encode_utf16().collect();
                if let Some(engine) = self.widget_engine.as_mut() {
                    engine.set_host_input_composition(&units, cursor);
                }
            } else if flags == 0 {
                if let Some(engine) = self.widget_engine.as_mut() {
                    engine.clear_host_input_composition();
                }
            }
            // SAFETY: balances `ImmGetContext`.
            let _ = unsafe { ImmReleaseContext(hwnd, context) };
            unsafe { self.update_host_input_ime_position() };
            self.invalidate_keyboard_window();
            return true;
        }
        if self.focused_searchable_mut().is_none() {
            return false;
        }
        // SAFETY: the window was created on this thread.
        let context = unsafe { ImmGetContext(hwnd) };
        if context.is_invalid() {
            return false;
        }

        let flags = lparam.0 as u32;
        if (flags & GCS_RESULTSTR.0) != 0 {
            let result = read_ime_composition_string(context, GCS_RESULTSTR);
            if let Some(searchable) = self.focused_searchable_mut() {
                searchable.commit_search_composition(&result);
            }
        }
        if (flags & (GCS_COMPSTR.0 | GCS_CURSORPOS.0)) != 0 {
            let composition = read_ime_composition_string(context, GCS_COMPSTR);
            // SAFETY: queried through the same IME context.
            let ime_cursor = unsafe { ImmGetCompositionStringW(context, GCS_CURSORPOS, None, 0) };
            let cursor = if ime_cursor >= 0 {
                ime_cursor as usize
            } else {
                composition.chars().count()
            };
            if let Some(searchable) = self.focused_searchable_mut() {
                searchable.set_search_composition(&composition, cursor);
            }
        } else if flags == 0 {
            if let Some(searchable) = self.focused_searchable_mut() {
                searchable.clear_search_composition();
            }
        }
        // SAFETY: balances `ImmGetContext`.
        let _ = unsafe { ImmReleaseContext(hwnd, context) };
        unsafe { self.update_host_input_ime_position() };
        self.invalidate_keyboard_window();
        true
    }

    /// Legacy `WM_IME_ENDCOMPOSITION` for the widget search box.
    pub(crate) unsafe fn handle_ime_end_composition(&mut self, _hwnd: HWND) -> bool {
        if self
            .widget_engine
            .as_mut()
            .is_some_and(|engine| engine.has_focused_host_input())
        {
            if let Some(engine) = self.widget_engine.as_mut() {
                engine.clear_host_input_composition();
            }
            unsafe { self.update_host_input_ime_position() };
            self.invalidate_keyboard_window();
            return true;
        }
        if self.focused_searchable_mut().is_none() {
            return false;
        }
        if let Some(searchable) = self.focused_searchable_mut() {
            searchable.clear_search_composition();
        }
        unsafe { self.update_host_input_ime_position() };
        self.invalidate_keyboard_window();
        true
    }

    /// Legacy `Escape` cascade for the ported subsystems.
    fn handle_escape_key(&mut self) {
        if !self.lua_widget_panel_request.widget_id.is_empty() {
            let widget_id = self.lua_widget_panel_request.widget_id.clone();
            self.close_lua_widget_panel(&widget_id, "escape");
        } else if self.is_collection_popup_interactive() {
            self.close_collection_popup(true);
        } else if self.keyboard_nav_inside_widget {
            self.exit_widget();
        } else {
            self.clear_selection();
            self.invalidate_keyboard_window();
        }
    }

    /// Legacy `VK_RETURN` / `VK_ESCAPE` cascade.
    fn handle_enter_key(&mut self) {
        if self.keyboard_nav_inside_widget {
            let widget_index = self.keyboard_nav_widget_index;
            if widget_index < self.widgets.len() {
                let widget_type = self.widgets[widget_index].widget_type;
                let on_tabs = (widget_type == DesktopWidgetType::CollectionGroup
                    && self.keyboard_nav_collection_group_tabs)
                    || (widget_type == DesktopWidgetType::FileGroup
                        && (self.keyboard_nav_collection_group_tabs
                            || self.keyboard_nav_file_group_category_tabs));
                if on_tabs {
                    self.navigate_widget_members(VK_DOWN_CODE);
                } else {
                    self.open_widget_member(widget_index, self.keyboard_nav_member_index);
                }
            }
        } else if self.widgets.iter().any(|widget| widget.selected) {
            self.enter_widget();
        } else {
            self.open_selected_desktop_item();
        }
    }

    /// Selects every desktop icon that is not collected into a widget.
    fn select_all_desktop_items(&mut self) {
        self.clear_selection();
        for item in &mut self.items {
            if item.name.is_empty() {
                continue;
            }
            if self
                .collected_keys_cache
                .contains(&to_upper_invariant(&item.layout_key))
            {
                continue;
            }
            item.selected = true;
        }
        self.invalidate_keyboard_window();
    }

    /// Legacy `OnKeyDown`.
    pub(crate) fn on_key_down(&mut self, key: usize) {
        if key == VK_CONTROL.0 as usize
            || key == VK_MENU.0 as usize
            || key == VK_SHIFT.0 as usize
        {
            self.refresh_drag_hint_from_keyboard();
            return;
        }

        if !self.rename_edit.is_invalid() {
            return;
        }

        if self.handle_focused_search_key(key) {
            return;
        }

        // SAFETY: plain key-state queries.
        let ctrl = (unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000) != 0;
        let shift = (unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) } as u16 & 0x8000) != 0;

        match key {
            k if k == VK_F2.0 as usize => {
                self.begin_rename_selected(None);
            }
            k if k == b'R' as usize => {
                if ctrl {
                    self.begin_rename_selected(None);
                }
            }
            k if k == VK_F5.0 as usize => {
                self.reload_items();
            }
            k if k == VK_DELETE.0 as usize => {
                let mut handled = false;
                if let Some(dock_ptr) = self.get_dock_container() {
                    // SAFETY: the dock container is owned by the runtime tree.
                    let selected_dock_items = unsafe { &*dock_ptr }.get_selected_items();
                    if !selected_dock_items.is_empty() {
                        let mut return_cell = crate::types::GridCell::default();
                        if let Some(first_page) = self.get_first_page_grid_page() {
                            return_cell.page_id = first_page.id.clone();
                        }
                        self.move_dock_items_to_desktop(&selected_dock_items, return_cell);
                        self.save_layout_slots();
                        self.clear_selection();
                        self.invalidate_keyboard_window();
                        handled = true;
                    }
                }
                if !handled {
                    if self.delete_selected_folder_entries(shift) {
                        // handled folder entries
                    } else {
                        self.delete_selected_desktop_items(shift);
                    }
                }
            }
            k if k == b'C' as usize => {
                if ctrl && !self.copy_cut_selected_folder_entries(false) {
                    self.invoke_selected_shell_verb("copy");
                }
            }
            k if k == b'X' as usize => {
                if ctrl && !self.copy_cut_selected_folder_entries(true) {
                    self.copy_cut_selected_desktop_items(true);
                }
            }
            k if k == b'V' as usize => {
                if ctrl {
                    let popup_pasted = if self.dock_folder_popup_open
                        && self.dock_folder_popup_available
                    {
                        let folder = self
                            .dock_folder_popup_widget
                            .source_folder_path
                            .clone();
                        self.paste_clipboard_to_folder_path(&folder)
                    } else {
                        false
                    };
                    if !popup_pasted
                        && !self.paste_clipboard_to_folder_mapping(
                            self.find_folder_mapping_shortcut_target(),
                        )
                    {
                        self.paste_clipboard_to_desktop();
                    }
                }
            }
            k if k == b'A' as usize => {
                if ctrl {
                    if self.is_collection_popup_interactive() && self.dock_folder_popup_open {
                        self.clear_selection();
                        for entry in &mut self.dock_folder_popup_widget.folder_entries {
                            entry.selected = true;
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
                    } else {
                        self.select_all_desktop_items();
                    }
                }
            }
            k if k == VK_RETURN.0 as usize => {
                self.handle_enter_key();
            }
            k if k == VK_ESCAPE.0 as usize => {
                self.handle_escape_key();
            }
            k if k == VK_UP.0 as usize => {
                if self.keyboard_nav_inside_widget {
                    self.navigate_widget_members(VK_UP_CODE);
                } else {
                    self.navigate_desktop_grid(VK_UP_CODE);
                }
            }
            k if k == VK_DOWN.0 as usize => {
                if self.keyboard_nav_inside_widget {
                    self.navigate_widget_members(VK_DOWN_CODE);
                } else {
                    self.navigate_desktop_grid(VK_DOWN_CODE);
                }
            }
            k if k == VK_LEFT.0 as usize => {
                if self.keyboard_nav_inside_widget {
                    self.navigate_widget_members(VK_LEFT_CODE);
                } else {
                    self.navigate_desktop_grid(VK_LEFT_CODE);
                }
            }
            k if k == VK_RIGHT.0 as usize => {
                if self.keyboard_nav_inside_widget {
                    self.navigate_widget_members(VK_RIGHT_CODE);
                } else {
                    self.navigate_desktop_grid(VK_RIGHT_CODE);
                }
            }
            _ => {}
        }
        // Asynchronous Shell operations restore the floating input proxy after
        // the final completion. Synchronous actions can retain it now.
        let key_handled = matches!(
            key,
            k if k == VK_F2.0 as usize
                || k == b'R' as usize
                || k == VK_F5.0 as usize
                || k == VK_DELETE.0 as usize
                || k == b'C' as usize
                || k == b'X' as usize
                || k == b'V' as usize
                || k == b'A' as usize
                || k == VK_RETURN.0 as usize
                || k == VK_ESCAPE.0 as usize
                || k == VK_UP.0 as usize
                || k == VK_DOWN.0 as usize
                || k == VK_LEFT.0 as usize
                || k == VK_RIGHT.0 as usize
        );
        if key_handled && self.shell_file_operation_in_flight == 0 {
            unsafe { self.restore_interaction_input_focus() };
        }
    }
}

/// Reads one `ImmGetCompositionStringW` buffer (legacy `readCompositionString`).
fn read_ime_composition_string(
    context: windows::Win32::UI::Input::Ime::HIMC,
    index: windows::Win32::UI::Input::Ime::IME_COMPOSITION_STRING,
) -> String {
    // SAFETY: querying the required byte count with a null buffer is valid.
    let bytes = unsafe { ImmGetCompositionStringW(context, index, None, 0) };
    if bytes <= 0 {
        return String::new();
    }
    let unit_count = bytes as usize / std::mem::size_of::<u16>();
    let mut buffer = vec![0u16; unit_count];
    // SAFETY: the buffer is sized for `bytes` bytes.
    let copied = unsafe {
        ImmGetCompositionStringW(
            context,
            index,
            Some(buffer.as_mut_ptr().cast()),
            bytes as u32,
        )
    };
    if copied < 0 {
        return String::new();
    }
    buffer.truncate(copied as usize / std::mem::size_of::<u16>());
    String::from_utf16_lossy(&buffer)
}
