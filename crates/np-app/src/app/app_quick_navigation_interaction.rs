//! Port of the legacy `src/app/app_quick_navigation_interaction.cpp`.
//!
//! Quick-navigation rename, click handling, shortcuts and context menus.

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Storage::FileSystem::{GetFileAttributesW, INVALID_FILE_ATTRIBUTES};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Controls::{EM_SETMARGINS, EM_SETSEL};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::Shell::{
    IShellLinkW, SHGetPathFromIDListW, SHGetSpecialFolderPathW, SetWindowSubclass, ShellExecuteW,
    CSIDL_DESKTOPDIRECTORY,
};
use windows::Win32::Graphics::Gdi::{DeleteObject, GetStockObject};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, SendMessageW, SetWindowPos, EC_LEFTMARGIN, EC_RIGHTMARGIN, ES_AUTOHSCROLL,
    ES_CENTER, HWND_TOPMOST, SW_SHOWNORMAL, SWP_SHOWWINDOW, WM_SETFONT, WINDOW_STYLE,
    WS_EX_CLIENTEDGE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::app::app_context_commands::menu_row;
use crate::app::desktop_app::{
    DesktopApp, QuickNavigationAppEntry, QuickNavigationEverythingEntry,
};
use crate::quick_navigation_rules::initial_jump_bucket_index;
use crate::modern_menu::{IconFont, MenuItem};
use crate::navigation_settings::QuickNavigationDesktopViewMode;
use crate::types::{DesktopWidgetType, Pidl};
use crate::utils::{is_rect_empty_rect, make_rect};

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn pt_in_rect(rect: &RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

fn shell_open_path(path: &str) {
    if path.is_empty() {
        return;
    }
    let path_wide = wide_z(path);
    let operation_wide = wide_z("open");
    // SAFETY: both strings are NUL-terminated.
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR(operation_wide.as_ptr()),
            PCWSTR(path_wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn file_name_from_path(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    let name = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed);
    name.to_owned()
}

fn remove_extension(name: &str) -> String {
    match name.rfind('.') {
        Some(index) if index > 0 => name[..index].to_owned(),
        _ => name.to_owned(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum QuickNavigationMenuCommand {
    #[default]
    None,
    Open,
    Reveal,
    CreateShortcut,
    CopyPath,
}

impl From<u32> for QuickNavigationMenuCommand {
    fn from(value: u32) -> Self {
        match value {
            1 => Self::Open,
            2 => Self::Reveal,
            3 => Self::CreateShortcut,
            4 => Self::CopyPath,
            _ => Self::None,
        }
    }
}

impl DesktopApp {
    fn copy_quick_navigation_app_entry(entry: &QuickNavigationAppEntry) -> QuickNavigationAppEntry {
        let cloned = unsafe { windows::Win32::UI::Shell::ILClone(entry.absolute_pidl.get()) };
        QuickNavigationAppEntry {
            name: entry.name.clone(),
            parsing_name: entry.parsing_name.clone(),
            absolute_pidl: Pidl::new(cloned),
            system_icon_index: entry.system_icon_index,
        }
    }

    /// Legacy `BeginQuickNavigationItemRename`.
    pub(crate) fn begin_quick_navigation_item_rename(&mut self, name: &str, is_directory: bool) {
        if !self.rename_edit.is_invalid()
            || name.is_empty()
            || !self.quick_navigation_open
            || self.quick_navigation_hwnd.0.is_null()
            || unsafe { !windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.quick_navigation_hwnd)).as_bool() }
            || is_rect_empty_rect(&self.quick_navigation_rename_item_rect)
        {
            return;
        }

        let item_rect = self.quick_navigation_rename_item_rect;
        let icon_rect = self.get_quick_nav_item_icon_rect(item_rect);
        let horizontal_pad = self.quick_nav_scale(3);
        let text_top = item_rect
            .top
            .max(icon_rect.bottom + self.quick_nav_scale(2).max(1));
        let edit_rect = make_rect(
            item_rect.left + horizontal_pad,
            text_top,
            item_rect.right - horizontal_pad,
            item_rect.bottom.min(text_top + self.quick_nav_scale(32)),
        );
        if is_rect_empty_rect(&edit_rect) {
            return;
        }

        self.rename_commit_pending = false;
        self.rename_controller
            .set_quick_navigation_presentation(true);
        // The no-redirection DComp host cannot reliably display GDI child
        // controls. Match the search box: use an owned popup positioned over
        // the item's name area so the editor remains visually inside the panel.
        let class = wide_z("EDIT");
        let text = wide_z(name);
        // SAFETY: creates the owned rename editor.
        let created = unsafe {
            CreateWindowExW(
                WS_EX_CLIENTEDGE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(class.as_ptr()),
                PCWSTR(text.as_ptr()),
                WINDOW_STYLE(WS_POPUP.0 | ES_CENTER as u32 | ES_AUTOHSCROLL as u32),
                edit_rect.left + self.virtual_left,
                edit_rect.top + self.virtual_top,
                edit_rect.right - edit_rect.left,
                edit_rect.bottom - edit_rect.top,
                Some(self.quick_navigation_hwnd),
                None,
                Some(self.instance),
                None,
            )
        };
        let Ok(edit) = created else {
            self.rename_controller.reset();
            return;
        };
        self.rename_edit = edit;

        if !self.rename_font.is_invalid() {
            // SAFETY: the font is owned by this app.
            unsafe {
                let _ = DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ(self.rename_font.0));
            }
        }
        let face = wide_z("Segoe UI");
        // SAFETY: plain GDI font creation.
        self.rename_font = unsafe {
            windows::Win32::Graphics::Gdi::CreateFontW(
                -self.quick_nav_scale(13).max(1),
                0,
                0,
                0,
                windows::Win32::Graphics::Gdi::FW_NORMAL.0 as i32,
                0,
                0,
                0,
                windows::Win32::Graphics::Gdi::DEFAULT_CHARSET,
                windows::Win32::Graphics::Gdi::OUT_DEFAULT_PRECIS,
                windows::Win32::Graphics::Gdi::CLIP_DEFAULT_PRECIS,
                windows::Win32::Graphics::Gdi::CLEARTYPE_QUALITY,
                (windows::Win32::Graphics::Gdi::DEFAULT_PITCH.0 as u32)
                    | (windows::Win32::Graphics::Gdi::FF_DONTCARE.0 as u32),
                PCWSTR(face.as_ptr()),
            )
        };
        let font_handle = if self.rename_font.is_invalid() {
            // SAFETY: stock fonts are process-wide.
            windows::Win32::Graphics::Gdi::HGDIOBJ(unsafe {
                GetStockObject(windows::Win32::Graphics::Gdi::DEFAULT_GUI_FONT)
            }
            .0)
        } else {
            windows::Win32::Graphics::Gdi::HGDIOBJ(self.rename_font.0)
        };
        let margin = (self.quick_nav_scale(4).max(1) & 0xFFFF) as u32;
        let margins = (margin & 0xFFFF) | (margin << 16);
        // SAFETY: messages to the freshly created EDIT window.
        unsafe {
            let _ = SendMessageW(
                edit,
                WM_SETFONT,
                Some(WPARAM(font_handle.0 as usize)),
                Some(LPARAM(1)),
            );
            let _ = SendMessageW(
                edit,
                EM_SETMARGINS,
                Some(WPARAM(
                    (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize,
                )),
                Some(LPARAM(margins as isize)),
            );
            let _ = SetWindowSubclass(
                edit,
                Some(Self::rename_edit_subclass_proc),
                1,
                self as *mut Self as usize,
            );
            let _ = SetWindowPos(
                edit,
                Some(HWND_TOPMOST),
                edit_rect.left + self.virtual_left,
                edit_rect.top + self.virtual_top,
                edit_rect.right - edit_rect.left,
                edit_rect.bottom - edit_rect.top,
                SWP_SHOWWINDOW,
            );
        }

        let selection_end = crate::app::rename_controller::rename_initial_selection_end(
            name,
            is_directory,
        );
        // SAFETY: messages to the freshly created EDIT window.
        unsafe {
            let _ = SendMessageW(
                edit,
                EM_SETSEL,
                Some(WPARAM(0)),
                Some(LPARAM(selection_end as isize)),
            );
            let _ = SetFocus(Some(edit));
        }
    }

    /// Legacy `BeginQuickNavigationDesktopItemRename`.
    pub(crate) fn begin_quick_navigation_desktop_item_rename(&mut self, item_index: usize) {
        if item_index >= self.items.len() || !self.items[item_index].desktop_icon_clsid.is_empty() {
            return;
        }

        let mut path = [0u16; 260];
        // SAFETY: the PIDL is valid and the buffer is writable.
        if unsafe {
            !SHGetPathFromIDListW(self.items[item_index].absolute_pidl.get(), &mut path).as_bool()
        } {
            return;
        }
        let path_text = String::from_utf16_lossy(
            &path[..path.iter().position(|unit| *unit == 0).unwrap_or(path.len())],
        );
        let path_wide = wide_z(&path_text);
        // SAFETY: plain attribute query.
        let attributes = unsafe { GetFileAttributesW(PCWSTR(path_wide.as_ptr())) };
        let is_directory = attributes != INVALID_FILE_ATTRIBUTES
            && (attributes & windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY.0) != 0;

        self.rename_controller.begin_desktop_item(item_index);
        let name = self.items[item_index].name.clone();
        self.begin_quick_navigation_item_rename(&name, is_directory);
        if !self.rename_controller.is_quick_navigation_presentation() {
            self.rename_controller.reset();
        }
    }

    /// Legacy `BeginQuickNavigationFolderEntryRename`.
    pub(crate) fn begin_quick_navigation_folder_entry_rename(
        &mut self,
        widget_index: usize,
        entry_index: usize,
    ) {
        if widget_index >= self.widgets.len()
            || self.widgets[widget_index].widget_type != DesktopWidgetType::FolderMapping
            || entry_index >= self.widgets[widget_index].folder_entries.len()
        {
            return;
        }

        let entry = &self.widgets[widget_index].folder_entries[entry_index];
        let name = entry.name.clone();
        let is_directory = entry.is_directory;
        self.rename_controller
            .begin_folder_entry(widget_index, entry_index);
        self.begin_quick_navigation_item_rename(&name, is_directory);
        if !self.rename_controller.is_quick_navigation_presentation() {
            self.rename_controller.reset();
        }
    }

    /// Legacy `ToggleQuickNavigation`.
    pub(crate) fn toggle_quick_navigation(&mut self) {
        if self.quick_navigation_open {
            self.close_quick_navigation();
        } else {
            self.open_quick_navigation(crate::app::desktop_app::QuickNavigationInvocationSource::Hotkey);
        }
    }

    /// Legacy `HandleQuickNavigationClick`.
    pub(crate) fn handle_quick_navigation_click(&mut self, point: POINT) -> bool {
        if !self.quick_navigation_open {
            return false;
        }
        self.reset_quick_navigation_keyboard_target();

        let overlay = self.quick_navigation_rect;
        if !pt_in_rect(&overlay, point) {
            self.close_quick_navigation();
            // Outside dismissal is a notification, not ownership of the press:
            // the same click must still reach the Dock/desktop target.
            return false;
        }

        let searching = !self.get_quick_navigation_effective_search_text().is_empty();
        if !searching {
            if self.try_set_quick_navigation_desktop_view_mode_at_point(point) {
                return true;
            }

            let tab0_rect = self.get_quick_navigation_tab_rect(overlay, 0);
            if pt_in_rect(&tab0_rect, point) {
                self.quick_navigation_active_widget_index = usize::MAX;
                self.quick_navigation_scroll_offset = 0;
                self.quick_navigation_initial_jump_open = false;
                self.invalidate_quick_navigation_window(false);
                return true;
            }
            let tab1_rect = self.get_quick_navigation_tab_rect(overlay, 1);
            if pt_in_rect(&tab1_rect, point) {
                self.quick_navigation_active_widget_index = usize::MAX - 1;
                self.quick_navigation_scroll_offset = 0;
                self.quick_navigation_initial_jump_open = false;
                self.invalidate_quick_navigation_window(false);
                return true;
            }
        }

        let content = self.get_quick_navigation_content_rect(overlay);
        if !pt_in_rect(&content, point) {
            return true;
        }

        if self.handle_quick_navigation_initial_jump_click(point) {
            return true;
        }

        if !searching
            && self.quick_navigation_active_widget_index == usize::MAX
            && self.navigation_settings.desktop_view_mode == QuickNavigationDesktopViewMode::Initial
        {
            let model = self.build_quick_navigation_content_model();
            for section_index in 0..model.sections.len() {
                let header =
                    self.get_quick_navigation_section_header_rect(overlay, section_index, &model);
                if !pt_in_rect(&header, point) {
                    continue;
                }
                let label = &model.sections[section_index].label;
                if label.len() == 1 {
                    self.quick_navigation_initial_jump_selection = label
                        .chars()
                        .next()
                        .map(|character| initial_jump_bucket_index(character as u16))
                        .unwrap_or(0);
                    self.quick_navigation_initial_jump_open = true;
                    self.reset_quick_navigation_keyboard_target();
                    self.invalidate_quick_navigation_window(false);
                }
                return true;
            }
        }

        if !self.everything_search_available && searching {
            let entries = self.get_quick_navigation_entries();
            let on_notice = if entries.is_empty() && self.quick_navigation_everything_results.is_empty() {
                true
            } else {
                let columns = self.get_quick_navigation_column_count(overlay);
                let desktop_rows = if entries.is_empty() {
                    0
                } else {
                    (entries.len() as i32 + columns - 1) / columns
                };
                let header_h = self.quick_nav_scale(28);
                let gap = self.quick_nav_scale(8);
                let row_h = self.quick_nav_scale(46);
                let visible_app_count = self.get_quick_navigation_visible_app_result_count();
                let desktop_grid_h = crate::app::quick_navigation_helpers::quick_navigation_rows_height(
                    desktop_rows,
                    self.quick_nav_scale(crate::constants::QUICK_NAVIGATION_CELL_HEIGHT),
                    self.quick_nav_scale(crate::constants::QUICK_NAVIGATION_ITEM_ROW_GAP),
                );
                let app_section_height = if self.quick_navigation_app_result_indices.is_empty() {
                    0
                } else {
                    header_h
                        + gap
                        + visible_app_count as i32 * row_h
                        + if self.has_quick_navigation_app_expand_button() {
                            row_h
                        } else {
                            0
                        }
                        + gap
                };
                let list_header_top = content.top + header_h + desktop_grid_h + gap
                    + app_section_height
                    - self.quick_navigation_scroll_offset;
                let notice_header = make_rect(
                    content.left + self.quick_nav_scale(8),
                    list_header_top,
                    content.right - self.quick_nav_scale(12),
                    list_header_top + header_h,
                );
                pt_in_rect(&notice_header, point)
            };
            if on_notice {
                if !self.quick_navigation_apps_indexed {
                    self.start_quick_navigation_app_indexing();
                    self.invalidate_quick_navigation_window(false);
                    return true;
                }

                if let Some(everything_app) = self
                    .find_quick_navigation_everything_app_entry()
                    .and_then(|index| self.quick_navigation_app_entries.get(index))
                {
                    let entry = Self::copy_quick_navigation_app_entry(everything_app);
                    self.close_quick_navigation_then_launch_app(&entry);
                } else {
                    self.close_quick_navigation_then(Box::new(|_app| {
                        shell_open_path("https://www.voidtools.com/zh-cn/downloads/");
                    }));
                }
                return true;
            }
        }

        if self.try_expand_quick_navigation_apps_at_point(point) {
            return true;
        }

        if self.try_load_more_quick_navigation_everything_results_at_point(point) {
            return true;
        }

        let app_entry = self
            .try_get_quick_navigation_app_entry_at_point(point)
            .map(Self::copy_quick_navigation_app_entry);
        if let Some(app_entry) = app_entry {
            if !app_entry.absolute_pidl.get().is_null() {
                self.close_quick_navigation_then_launch_app(&app_entry);
                return true;
            }
        }

        if let Some(everything_entry) = self.try_get_quick_navigation_everything_entry_at_point(point)
        {
            if !everything_entry.path.is_empty() {
                let launch_path = everything_entry.path.clone();
                self.close_quick_navigation_then(Box::new(move |_app| {
                    shell_open_path(&launch_path);
                }));
                return true;
            }
        }

        let entries = self.get_quick_navigation_entries();
        for (index, entry) in entries.into_iter().enumerate() {
            let item_rect = self.get_quick_navigation_item_rect(overlay, index);
            let clipped = RECT {
                top: item_rect.top.max(content.top),
                bottom: item_rect.bottom.min(content.bottom),
                ..item_rect
            };
            if clipped.bottom <= clipped.top || !pt_in_rect(&clipped, point) {
                continue;
            }

            if entry.kind == crate::app::desktop_app::QuickNavigationEntryKind::DesktopItem
                && entry.item_index != usize::MAX
                && entry.item_index < self.items.len()
            {
                let item_index = entry.item_index;
                self.close_quick_navigation_then(Box::new(move |app| {
                    app.launch_desktop_item(item_index, true);
                }));
            } else if entry.kind
                == crate::app::desktop_app::QuickNavigationEntryKind::FolderEntry
                && !entry.path.is_empty()
            {
                let launch_path = entry.path;
                self.close_quick_navigation_then(Box::new(move |_app| {
                    shell_open_path(&launch_path);
                }));
            }
            return true;
        }

        true
    }

    /// Legacy `HandleQuickNavigationRightClick`.
    pub(crate) fn handle_quick_navigation_right_click(
        &mut self,
        point: POINT,
        screen_point: POINT,
    ) -> bool {
        if !self.quick_navigation_open {
            return false;
        }

        let app_entry = self
            .try_get_quick_navigation_app_entry_at_point(point)
            .map(Self::copy_quick_navigation_app_entry);
        if let Some(app_entry) = app_entry {
            if !app_entry.absolute_pidl.get().is_null() {
                self.show_quick_navigation_app_context_menu(&app_entry, screen_point);
                return true;
            }
        }

        if let Some(entry) = self.try_get_quick_navigation_everything_entry_at_point(point) {
            self.show_quick_navigation_everything_context_menu(&entry, screen_point);
            return true;
        }

        let overlay = self.quick_navigation_rect;
        let content = self.get_quick_navigation_content_rect(overlay);
        if !pt_in_rect(&content, point) {
            return false;
        }

        let entries = self.get_quick_navigation_entries();
        for (index, entry) in entries.into_iter().enumerate() {
            let item_rect = self.get_quick_navigation_item_rect(overlay, index);
            let clipped = RECT {
                top: item_rect.top.max(content.top),
                bottom: item_rect.bottom.min(content.bottom),
                ..item_rect
            };
            if clipped.bottom <= clipped.top || !pt_in_rect(&clipped, point) {
                continue;
            }

            self.quick_navigation_rename_item_rect = item_rect;

            if entry.kind == crate::app::desktop_app::QuickNavigationEntryKind::DesktopItem
                && entry.item_index < self.items.len()
            {
                self.select_only(entry.item_index as i32);
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the app-owned overlay.
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(self.hwnd),
                            None,
                            false,
                        );
                    }
                }
                if self.is_protected_desktop_icon(&self.items[entry.item_index]) {
                    self.show_shell_context_menu(
                        screen_point,
                        entry.item_index as i32,
                        true,
                        None,
                        None,
                    );
                } else {
                    self.show_item_context_menu(
                        screen_point,
                        entry.item_index as i32,
                        false,
                        true,
                        None,
                        None,
                        false,
                    );
                }
                return true;
            }

            if entry.kind == crate::app::desktop_app::QuickNavigationEntryKind::FolderEntry
                && entry.widget_index < self.widgets.len()
                && entry.folder_entry_index
                    < self.widgets[entry.widget_index].folder_entries.len()
            {
                self.clear_selection();
                self.widgets[entry.widget_index].folder_entries[entry.folder_entry_index].selected =
                    true;
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the app-owned overlay.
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
                    entry.widget_index,
                    entry.folder_entry_index,
                    true,
                );
                return true;
            }
            return true;
        }

        false
    }

    /// Legacy `CopyTextToClipboard`.
    pub(crate) fn copy_text_to_clipboard(&self, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        let owner = if !self.quick_navigation_hwnd.0.is_null()
            && unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.quick_navigation_hwnd)).as_bool() }
        {
            self.quick_navigation_hwnd
        } else {
            self.hwnd
        };
        crate::app::app_context_commands::copy_paths_to_clipboard(owner, &[text.to_owned()]);
        true
    }

    /// Legacy `SanitizeShortcutFileStem`.
    #[must_use]
    pub(crate) fn sanitize_shortcut_file_stem(&self, name: &str) -> String {
        let mut stem: String = name
            .chars()
            .map(|character| {
                if (character as u32) < 32 || "<>:\"/\\|?*".contains(character) {
                    '_'
                } else {
                    character
                }
            })
            .collect();
        while stem.ends_with('.') || stem.ends_with(' ') {
            stem.pop();
        }
        while stem.starts_with(' ') {
            stem.remove(0);
        }
        if stem.is_empty() {
            stem = crate::l10n::tr("widget.shortcut");
        }
        if stem.chars().count() > 80 {
            stem = stem.chars().take(80).collect();
        }
        stem
    }

    /// Legacy `CreateDesktopShortcutForShellLink`.
    fn create_desktop_shortcut_for_shell_link(
        &mut self,
        display_name: &str,
        target_pidl: *const windows::Win32::UI::Shell::Common::ITEMIDLIST,
        target_path: &str,
        working_directory: &str,
    ) -> bool {
        if target_pidl.is_null() && target_path.is_empty() {
            return false;
        }

        let mut desktop_path = [0u16; 260];
        // SAFETY: the buffer is writable and the API NUL-terminates it.
        if !unsafe { SHGetSpecialFolderPathW(None, &mut desktop_path, CSIDL_DESKTOPDIRECTORY as i32, false) }
            .as_bool()
        {
            return false;
        }
        let desktop_path = String::from_utf16_lossy(
            &desktop_path[..desktop_path
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(desktop_path.len())],
        );

        let mut stem = self.sanitize_shortcut_file_stem(display_name);
        if stem.is_empty() && !target_path.is_empty() {
            stem = self.sanitize_shortcut_file_stem(&remove_extension(&file_name_from_path(
                target_path,
            )));
        }

        let mut shortcut_path = String::new();
        for index in 1..1000 {
            let file_name = if index == 1 {
                format!("{stem}.lnk")
            } else {
                format!("{stem} ({index}).lnk")
            };
            let candidate = format!("{desktop_path}\\{file_name}");
            if !std::path::Path::new(&candidate).exists() {
                shortcut_path = candidate;
                break;
            }
        }
        if shortcut_path.is_empty() {
            shortcut_path = format!("{desktop_path}\\{stem} (1000).lnk");
        }

        // SAFETY: COM creation of an in-process shell link.
        let shell_link: windows::core::Result<IShellLinkW> = unsafe {
            CoCreateInstance(
                &crate::app::app_dock_launch::CLSID_SHELL_LINK,
                None,
                CLSCTX_INPROC_SERVER,
            )
        };
        let Ok(shell_link) = shell_link else {
            return false;
        };

        let target_wide = wide_z(target_path);
        let set_target = if !target_pidl.is_null() {
            // SAFETY: the PIDL is valid for the call.
            unsafe { shell_link.SetIDList(target_pidl) }
        } else {
            // SAFETY: the path is NUL-terminated.
            unsafe { shell_link.SetPath(PCWSTR(target_wide.as_ptr())) }
        };
        if set_target.is_err() {
            return false;
        }

        if !working_directory.is_empty() {
            let working_wide = wide_z(working_directory);
            // SAFETY: the path is NUL-terminated.
            let _ = unsafe { shell_link.SetWorkingDirectory(PCWSTR(working_wide.as_ptr())) };
        }

        let persist_file: windows::core::Result<IPersistFile> = shell_link.cast();
        let Ok(persist_file) = persist_file else {
            return false;
        };
        let shortcut_wide = wide_z(&shortcut_path);
        // SAFETY: the path is NUL-terminated and the link is live.
        if unsafe { persist_file.Save(PCWSTR(shortcut_wide.as_ptr()), true) }.is_err() {
            return false;
        }

        self.reload_items();
        true
    }

    /// Legacy `CreateDesktopShortcutForApp`.
    pub(crate) fn create_desktop_shortcut_for_app(
        &mut self,
        entry: &QuickNavigationAppEntry,
    ) -> bool {
        if entry.absolute_pidl.get().is_null() {
            return false;
        }
        let pidl = entry.absolute_pidl.get();
        self.create_desktop_shortcut_for_shell_link(&entry.name, pidl, "", "")
    }

    /// Legacy `CreateDesktopShortcutForPath`.
    pub(crate) fn create_desktop_shortcut_for_path(
        &mut self,
        path: &str,
        is_directory: bool,
        display_name: &str,
    ) -> bool {
        if path.is_empty() {
            return false;
        }

        let working_directory = if is_directory {
            path.to_owned()
        } else {
            std::path::Path::new(path)
                .parent()
                .map(|parent| parent.to_string_lossy().into_owned())
                .unwrap_or_default()
        };

        let stem = if display_name.is_empty() {
            remove_extension(&file_name_from_path(path))
        } else {
            display_name.to_owned()
        };
        self.create_desktop_shortcut_for_shell_link(
            &stem,
            std::ptr::null(),
            path,
            &working_directory,
        )
    }

    fn show_quick_navigation_menu(
        &mut self,
        items: &[MenuItem],
        screen_point: POINT,
    ) -> QuickNavigationMenuCommand {
        self.prepare_menu_appearance(screen_point);
        let result = self.show_app_menu(items, screen_point);
        self.restore_desktop_window_layer();
        QuickNavigationMenuCommand::from(result.command)
    }

    /// Legacy `ShowQuickNavigationAppContextMenu`.
    pub(crate) fn show_quick_navigation_app_context_menu(
        &mut self,
        entry: &QuickNavigationAppEntry,
        screen_point: POINT,
    ) {
        if entry.absolute_pidl.get().is_null() {
            return;
        }

        let can_reveal = crate::item_location::can_reveal(&entry.parsing_name);
        let items = vec![
            menu_row(
                1,
                &crate::l10n::tr("app.nav.open"),
                true,
                "\u{F35D}",
                IconFont::FluentRegular,
            ),
            menu_row(
                2,
                &crate::l10n::tr("app.menu.open_file_location"),
                can_reveal,
                "\u{F07C}",
                IconFont::FluentRegular,
            ),
            menu_row(
                3,
                &crate::l10n::tr("app.nav.send_to_desktop"),
                true,
                "\u{F1D8}",
                IconFont::FluentRegular,
            ),
        ];
        let command = self.show_quick_navigation_menu(&items, screen_point);

        match command {
            QuickNavigationMenuCommand::Open => {
                self.close_quick_navigation_then_launch_app(entry);
            }
            QuickNavigationMenuCommand::CreateShortcut => {
                self.create_desktop_shortcut_for_app(entry);
            }
            QuickNavigationMenuCommand::Reveal => {
                crate::item_location::reveal(self.hwnd, &entry.parsing_name);
            }
            _ => {}
        }
    }

    /// Legacy `ShowQuickNavigationEverythingContextMenu`.
    pub(crate) fn show_quick_navigation_everything_context_menu(
        &mut self,
        entry: &QuickNavigationEverythingEntry,
        screen_point: POINT,
    ) {
        if entry.path.is_empty() {
            return;
        }

        let can_reveal = crate::item_location::can_reveal(&entry.path);
        let items = vec![
            menu_row(
                1,
                &crate::l10n::tr("app.nav.open"),
                true,
                "\u{F35D}",
                IconFont::FluentRegular,
            ),
            menu_row(
                2,
                &crate::l10n::tr("app.menu.open_file_location"),
                can_reveal,
                "\u{F07C}",
                IconFont::FluentRegular,
            ),
            menu_row(
                3,
                &crate::l10n::tr("app.nav.send_to_desktop"),
                true,
                "\u{F1D8}",
                IconFont::FluentRegular,
            ),
            menu_row(
                4,
                &crate::l10n::tr("app.nav.copy_path"),
                true,
                "\u{F0C5}",
                IconFont::FluentRegular,
            ),
        ];
        let command = self.show_quick_navigation_menu(&items, screen_point);

        match command {
            QuickNavigationMenuCommand::Open => {
                let launch_path = entry.path.clone();
                self.close_quick_navigation_then(Box::new(move |_app| {
                    shell_open_path(&launch_path);
                }));
            }
            QuickNavigationMenuCommand::Reveal => {
                crate::item_location::reveal(self.hwnd, &entry.path);
            }
            QuickNavigationMenuCommand::CopyPath => {
                self.copy_text_to_clipboard(&entry.path);
            }
            QuickNavigationMenuCommand::CreateShortcut => {
                let display_name = if entry.name.is_empty() {
                    file_name_from_path(&entry.path)
                } else {
                    entry.name.clone()
                };
                self.create_desktop_shortcut_for_path(
                    &entry.path,
                    entry.is_directory,
                    &display_name,
                );
            }
            QuickNavigationMenuCommand::None => {}
        }
    }
}
