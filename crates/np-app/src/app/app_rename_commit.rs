//! Port of the legacy `app_rename_commit.cpp` module: rename commit
//! operations for folder entries, widgets and desktop items.

use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{DeleteObject, InvalidateRect, HGDIOBJ};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    ILCombine, ILFree, IShellFolder, SHBindToParent, SHGetSpecialFolderPathW, SHParseDisplayName,
    SHGDN_FORPARSING, SHGDN_NORMAL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, GetWindowTextLengthW, GetWindowTextW, MB_ICONWARNING,
};

use crate::app::desktop_app::{wide_z, DesktopApp};
use crate::types::{DesktopWidgetType, LayoutRecord};
use crate::utils::{paths_equal_insensitive, str_ret_to_string, to_upper_invariant};

/// Combines a folder path and a file name the way `PathCombineW` does.
fn combine_path(folder_path: &str, name: &str) -> String {
    if folder_path.is_empty() {
        return name.to_owned();
    }
    Path::new(folder_path)
        .join(name)
        .to_string_lossy()
        .into_owned()
}

/// Whether the path exists on disk.
fn path_exists(path: &str) -> bool {
    let wide = wide_z(path);
    // SAFETY: NUL-terminated path buffer.
    unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) != INVALID_FILE_ATTRIBUTES }
}

/// Whether the existing path is a directory.
fn path_is_directory(path: &str) -> bool {
    let wide = wide_z(path);
    // SAFETY: NUL-terminated path buffer.
    let attributes = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0
}

/// Legacy `MakeUniqueFileName`.
#[must_use]
pub(crate) fn make_unique_file_name(folder_path: &str, desired_name: &str) -> String {
    if !path_exists(&combine_path(folder_path, desired_name)) {
        return desired_name.to_owned();
    }

    let is_directory = path_is_directory(&combine_path(folder_path, desired_name));
    let mut stem = desired_name.to_owned();
    let mut extension = String::new();
    if !is_directory {
        let desired = Path::new(desired_name);
        if let Some(file_stem) = desired.file_stem() {
            stem = file_stem.to_string_lossy().into_owned();
        } else {
            stem.clear();
        }
        if let Some(ext) = desired.extension() {
            extension = format!(".{}", ext.to_string_lossy());
        }
    }

    for index in 2..1000 {
        let candidate = format!("{stem} ({index}){extension}");
        if !path_exists(&combine_path(folder_path, &candidate)) {
            return candidate;
        }
    }
    format!("{stem} (1000){extension}")
}

impl DesktopApp {
    /// Legacy `CommitFolderEntryRename`.
    pub(crate) fn commit_folder_entry_rename(&mut self, new_name: &str, cancel: bool) {
        let widget_index = self.rename_controller.owner_index();
        let member_index = self.rename_controller.index();
        let dock_popup_entry = self.rename_controller.is_dock_folder_entry();
        self.rename_controller.reset();

        let (old_path, old_name) = if dock_popup_entry {
            if !self.dock_folder_popup_open
                || member_index >= self.dock_folder_popup_widget.folder_entries.len()
            {
                return;
            }
            let entry = &self.dock_folder_popup_widget.folder_entries[member_index];
            (entry.full_path.clone(), entry.name.clone())
        } else {
            if widget_index >= self.widgets.len()
                || self.widgets[widget_index].widget_type != DesktopWidgetType::FolderMapping
                || member_index >= self.widgets[widget_index].folder_entries.len()
            {
                return;
            }
            let entry = &self.widgets[widget_index].folder_entries[member_index];
            (entry.full_path.clone(), entry.name.clone())
        };
        if cancel || new_name.is_empty() || new_name == old_name {
            return;
        }

        let old_path_wide = wide_z(&old_path);
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: the path is NUL-terminated and the PIDL is freed below.
        if unsafe { SHParseDisplayName(PCWSTR(old_path_wide.as_ptr()), None, &mut pidl, 0, None) }
            .is_err()
            || pidl.is_null()
        {
            // SAFETY: plain notification beep.
            unsafe {
                let _ = MessageBeep(MB_ICONWARNING);
            }
            return;
        }

        let mut child: *mut ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: the parent folder keeps the child PIDL alive.
        let parent: Result<IShellFolder, _> = unsafe { SHBindToParent(pidl, Some(&mut child)) };
        let mut renamed_path = String::new();
        let mut succeeded = false;
        if let Ok(parent_folder) = parent {
            let folder_path = Path::new(&old_path)
                .parent()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default();
            let unique_name = make_unique_file_name(&folder_path, new_name);
            renamed_path = combine_path(&folder_path, &unique_name);
            let unique_wide = wide_z(&unique_name);
            let mut new_child: *mut ITEMIDLIST = std::ptr::null_mut();
            // SAFETY: live parent folder, valid child PIDL and name buffer.
            succeeded = unsafe {
                parent_folder
                    .SetNameOf(
                        Some(self.shell_dialog_owner_hwnd()),
                        child,
                        PCWSTR(unique_wide.as_ptr()),
                        SHGDN_NORMAL,
                        Some(&mut new_child),
                    )
                    .is_ok()
            };
            if !new_child.is_null() {
                // SAFETY: the shell allocated the returned child PIDL.
                unsafe { ILFree(Some(new_child.cast_const())) };
            }
        }
        // SAFETY: the shell allocated the parsed PIDL.
        unsafe { ILFree(Some(pidl.cast_const())) };

        if !succeeded {
            // SAFETY: plain notification beep.
            unsafe {
                let _ = MessageBeep(MB_ICONWARNING);
            }
            return;
        }

        if !renamed_path.is_empty() {
            for widget in &mut self.widgets {
                if widget.widget_type == DesktopWidgetType::FolderMapping {
                    for key in &mut widget.item_keys {
                        if paths_equal_insensitive(key, &old_path) {
                            *key = renamed_path.clone();
                        }
                    }
                }
            }
            for key in &mut self.dock_folder_popup_widget.item_keys {
                if paths_equal_insensitive(key, &old_path) {
                    *key = renamed_path.clone();
                }
            }
        }
        for index in 0..self.widgets.len() {
            if self.widgets[index].widget_type == DesktopWidgetType::FolderMapping {
                self.refresh_folder_mapping_widget(index);
            }
        }
        self.reload_items();
        if self.dock_folder_popup_open {
            self.refresh_dock_folder_popup();
        }
        self.rebuild_containers_and_items();
        self.save_layout_slots();
        self.invalidate_rename_window();
    }

    /// Legacy `CommitRename`.
    pub(crate) fn commit_rename(&mut self, cancel: bool) {
        self.rename_commit_pending = false;
        if self.rename_edit.is_invalid() {
            return;
        }

        let rename_index = self.rename_controller.index();

        let edit = self.rename_edit;
        self.rename_edit = HWND::default();
        crate::app::app_rename_editor::remove_rename_subclass(edit);

        let mut new_name = String::new();
        if !cancel {
            // SAFETY: the EDIT window is alive until destroyed below.
            let length = unsafe { GetWindowTextLengthW(edit) };
            if length > 0 {
                let mut buffer = vec![0u16; usize::try_from(length).unwrap_or(0) + 1];
                // SAFETY: the buffer matches the requested length.
                let read = unsafe { GetWindowTextW(edit, &mut buffer) };
                let read = usize::try_from(read).unwrap_or(0).min(buffer.len());
                new_name = String::from_utf16_lossy(&buffer[..read]);
            }
        }

        // SAFETY: the native EDIT window is owned by this app.
        unsafe {
            let _ = DestroyWindow(edit);
        }
        if !self.rename_font.is_invalid() {
            // SAFETY: the font is owned by this app.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.rename_font.0));
            }
            self.rename_font = windows::Win32::Graphics::Gdi::HFONT::default();
        }
        self.interaction_pinned_widget_id.clear();
        self.invalidate_rename_window();

        if self.rename_controller.is_folder_entry() {
            self.commit_folder_entry_rename(&new_name, cancel);
            return;
        }

        if self.rename_controller.is_widget() {
            if !cancel && rename_index < self.widgets.len() {
                if !new_name.is_empty() {
                    self.widgets[rename_index].title = new_name.clone();
                    self.widgets[rename_index].custom_title = new_name;
                    self.widgets[rename_index].user_renamed = true;
                    self.save_layout_slots();
                } else if !self.widgets[rename_index].custom_title.is_empty() {
                    let widget = &mut self.widgets[rename_index];
                    widget.custom_title.clear();
                    widget.user_renamed = false;
                    if !widget.script_title.is_empty() {
                        widget.title = widget.script_title.clone();
                    } else if widget.widget_type == DesktopWidgetType::LuaScript {
                        widget.title =
                            crate::widget_engine::get_widget_display_name(&widget.package_id);
                    } else if widget.widget_type == DesktopWidgetType::FileCategories {
                        widget.title = crate::l10n::tr("widget.desktop_files");
                    } else if widget.widget_type == DesktopWidgetType::Guide {
                        widget.title = crate::l10n::tr("app.guide.title");
                    } else if widget.widget_type == DesktopWidgetType::Collection {
                        widget.title = crate::l10n::tr("widget.collection");
                    }
                    self.save_layout_slots();
                }
            }
            self.rename_controller.reset();
            if !self.hwnd.0.is_null() {
                // SAFETY: invalidation of the app-owned overlay window.
                let _ = unsafe { InvalidateRect(Some(self.hwnd), None, true) };
            }
            return;
        }

        let mut keep_layout_slots = false;
        let mut dock_usage_key_migrated = false;
        if !cancel
            && rename_index < self.items.len()
            && !new_name.is_empty()
            && new_name != self.items[rename_index].name
        {
            let old_layout_key = self.items[rename_index].layout_key.clone();
            let mut desktop_path = [0u16; 260];
            // SAFETY: fixed desktop folder query into the buffer.
            let desktop_ok = unsafe {
                SHGetSpecialFolderPathW(
                    None,
                    &mut desktop_path,
                    i32::try_from(windows::Win32::UI::Shell::CSIDL_DESKTOPDIRECTORY).unwrap_or(16),
                    false,
                )
            }
            .as_bool();
            let desktop_dir = if desktop_ok {
                let length = desktop_path
                    .iter()
                    .position(|unit| *unit == 0)
                    .unwrap_or(desktop_path.len());
                String::from_utf16_lossy(&desktop_path[..length])
            } else {
                String::new()
            };
            let unique_name = make_unique_file_name(&desktop_dir, &new_name);
            let unique_wide = wide_z(&unique_name);

            let Some(desktop_folder) = self.desktop_folder.clone() else {
                self.rename_controller.reset();
                return;
            };
            let child_pidl = self.items[rename_index].child_pidl.get();
            let mut new_child: *mut ITEMIDLIST = std::ptr::null_mut();
            // SAFETY: live desktop folder, valid child PIDL and name buffer.
            let renamed = unsafe {
                desktop_folder.SetNameOf(
                    Some(self.shell_dialog_owner_hwnd()),
                    child_pidl.cast_const(),
                    PCWSTR(unique_wide.as_ptr()),
                    SHGDN_NORMAL,
                    Some(&mut new_child),
                )
            };
            if renamed.is_ok() {
                if !new_child.is_null() {
                    let desktop_pidl = self.desktop_pidl.get();
                    // SAFETY: shell combines owned absolute PIDL with child.
                    let new_absolute = unsafe {
                        ILCombine(
                            Some(desktop_pidl.cast_const()),
                            Some(new_child.cast_const()),
                        )
                    };
                    // SAFETY: child PIDL belongs to the desktop folder.
                    let new_parsing_name = str_ret_to_string(
                        &desktop_folder,
                        new_child.cast_const(),
                        SHGDN_FORPARSING,
                    );
                    if !new_absolute.is_null() {
                        let old_normalized_key = to_upper_invariant(&old_layout_key);
                        let new_layout_key = to_upper_invariant(&Self::get_stable_layout_key(
                            new_absolute,
                            &new_parsing_name,
                            "",
                        ));
                        let record = LayoutRecord {
                            cell: self.items[rename_index].grid_cell.clone(),
                            span: self.items[rename_index].grid_span,
                            has_grid: true,
                            legacy_slot: self.items[rename_index].slot,
                        };
                        if old_normalized_key != new_layout_key {
                            self.layout_records.remove(&old_normalized_key);
                        }
                        self.layout_records.insert(new_layout_key.clone(), record);

                        crate::desktop_item_reference_migration::migrate_references(
                            &mut self.widgets,
                            &mut self.dock_entries,
                            &old_layout_key,
                            &new_layout_key,
                        );

                        if old_normalized_key != new_layout_key {
                            if let Some(migrated) =
                                self.dock_usage_stats.remove(&old_normalized_key)
                            {
                                let destination =
                                    self.dock_usage_stats.entry(new_layout_key).or_default();
                                destination.launch_count =
                                    destination.launch_count.max(migrated.launch_count);
                                destination.last_used =
                                    destination.last_used.max(migrated.last_used);
                                dock_usage_key_migrated = true;
                            }
                        }
                        keep_layout_slots = true;
                        // SAFETY: the shell allocated the combined PIDL.
                        unsafe { ILFree(Some(new_absolute.cast_const())) };
                    }
                }
                if !new_child.is_null() {
                    // SAFETY: the shell allocated the returned child PIDL.
                    unsafe { ILFree(Some(new_child.cast_const())) };
                }
            } else {
                // SAFETY: plain notification beep.
                unsafe {
                    let _ = MessageBeep(MB_ICONWARNING);
                }
            }
        }

        self.rename_controller.reset();
        self.reload_items_with_layout(!keep_layout_slots);
        if dock_usage_key_migrated {
            self.save_dock_usage_stats();
        }
    }

    /// Invalidates the overlay after rename state changes.
    fn invalidate_rename_window(&self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: invalidation of the app-owned overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
        }
    }
}
