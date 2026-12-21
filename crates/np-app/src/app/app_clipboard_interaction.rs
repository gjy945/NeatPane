//! Port of the legacy `app_clipboard_interaction.cpp` module: folder-entry
//! clipboard, delete and paste operations.

use std::collections::HashSet;

use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::{
    IDataObject, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{
    OleGetClipboard, ReleaseStgMedium, CF_HDROP, DROPEFFECT_LINK, DROPEFFECT_MOVE,
};
use windows::Win32::UI::Shell::{
    SHGetSpecialFolderPathW, CFSTR_PREFERREDDROPEFFECT, CMINVOKECOMMANDINFOEX,
    CSIDL_DESKTOPDIRECTORY, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_WANTNUKEWARNING,
    FO_DELETE,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::app::app_shell_file_operation::ShellFileCompletion;
use crate::app::desktop_app::{wide_z, DesktopApp};
use crate::core::drop_model::{DragSourceEntry, DragSourceList, DropAction, DropSourceKind};
use crate::core::item::{Item, ItemKind};
use crate::shell_file_operation_worker::ShellFileOperationStep;
use crate::types::DesktopWidgetType;

/// Reads the clipboard preferred drop effect; `None` when unavailable.
fn clipboard_preferred_effect(clip_object: &IDataObject) -> Option<u32> {
    // SAFETY: plain clipboard medium handling; the medium is released below.
    unsafe {
        let format = FORMATETC {
            cfFormat: RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) as u16,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        let medium = clip_object.GetData(&format).ok()?;
        if medium.u.hGlobal.is_invalid() {
            return None;
        }
        let pointer = GlobalLock(medium.u.hGlobal);
        let effect = if pointer.is_null() {
            None
        } else {
            let value = *(pointer as *const u32);
            let _ = GlobalUnlock(medium.u.hGlobal);
            Some(value)
        };
        let mut medium = medium;
        ReleaseStgMedium(&mut medium);
        effect
    }
}

/// Reads every `CF_HDROP` path from the clipboard object.
fn clipboard_drop_paths(clip_object: &IDataObject) -> Vec<String> {
    let mut paths = Vec::new();
    // SAFETY: plain clipboard medium handling; the medium is released below.
    unsafe {
        let format = FORMATETC {
            cfFormat: CF_HDROP.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        let Ok(medium) = clip_object.GetData(&format) else {
            return paths;
        };
        if medium.u.hGlobal.is_invalid() {
            return paths;
        }
        let drop = windows::Win32::UI::Shell::HDROP(medium.u.hGlobal.0);
        let count = windows::Win32::UI::Shell::DragQueryFileW(drop, u32::MAX, None);
        for index in 0..count {
            let mut buffer = [0u16; 260];
            if windows::Win32::UI::Shell::DragQueryFileW(drop, index, Some(&mut buffer)) > 0 {
                let length = buffer
                    .iter()
                    .position(|unit| *unit == 0)
                    .unwrap_or(buffer.len());
                paths.push(String::from_utf16_lossy(&buffer[..length]));
            }
        }
        let mut medium = medium;
        ReleaseStgMedium(&mut medium);
    }
    paths
}

impl DesktopApp {
    /// Legacy `HasPasteableFileClipboardData`.
    #[must_use]
    pub(crate) fn has_pasteable_file_clipboard_data(&self) -> bool {
        // SAFETY: plain OLE clipboard query.
        let Ok(clipboard) = (unsafe { OleGetClipboard() }) else {
            return false;
        };
        let format = FORMATETC {
            cfFormat: CF_HDROP.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        // SAFETY: COM query on the live clipboard data object.
        unsafe { clipboard.QueryGetData(&format) }.is_ok()
    }

    /// Legacy `SuppressDesktopWidgetDragTargets`.
    #[must_use]
    pub(crate) fn suppress_desktop_widget_drag_targets(&self) -> bool {
        if !self.drag_session.is_active() {
            return false;
        }
        self.drag_session.items().iter().any(|&item| {
            if item.is_null() {
                return false;
            }
            // SAFETY: drag session item pointers are live during the drag.
            match unsafe { (*item).kind() } {
                ItemKind::DockFrequent => true,
                ItemKind::DockEntry => {
                    // SAFETY: the kind check above guarantees the adapter.
                    let dock_item = unsafe {
                        &*(item as *const dyn Item as *const crate::core::dock::DockEntryItem)
                    };
                    let index = dock_item.entry_index();
                    index < self.dock_entries.len() && self.dock_entries[index].keep_on_desktop
                }
                _ => false,
            }
        })
    }

    /// Legacy `GetDockDragOutRemovalHint`.
    #[must_use]
    pub(crate) fn get_dock_drag_out_removal_hint(&self, point: POINT) -> String {
        let Some(source_bounds) = self
            .drag_session
            .source()
            .and_then(|source| self.dock_container_for_ptr(source))
        else {
            return String::new();
        };
        if self.get_dock_container_at_point(point).is_some() {
            return String::new();
        }
        if point_in_rect(&source_bounds, point) {
            return String::new();
        }
        for &item in self.drag_session.items() {
            if item.is_null() {
                continue;
            }
            // SAFETY: drag session item pointers are live during the drag.
            match unsafe { (*item).kind() } {
                ItemKind::DockFrequent => {
                    return crate::l10n::tr("core.drag.remove_frequent");
                }
                ItemKind::DockEntry => {
                    // SAFETY: the kind check above guarantees the adapter.
                    let dock_item = unsafe {
                        &*(item as *const dyn Item as *const crate::core::dock::DockEntryItem)
                    };
                    let index = dock_item.entry_index();
                    if index < self.dock_entries.len() && self.dock_entries[index].keep_on_desktop {
                        return crate::l10n::tr("core.drag.remove_dock_map");
                    }
                }
                _ => {}
            }
        }
        String::new()
    }

    /// Bounds of the dock container addressed by `source`, when it is one.
    fn dock_container_for_ptr(&self, source: crate::core::container::ContainerPtr) -> Option<RECT> {
        let source_key = source as *mut () as usize;
        if !self
            .dock_container_ptrs
            .iter()
            .any(|candidate| (*candidate as *mut ()) as usize == source_key)
        {
            return None;
        }
        // SAFETY: the container pointer comes from the app-owned dock list.
        Some(unsafe { (*source).bounds() })
    }

    /// Legacy `GetSelectedFolderEntryPaths`.
    #[must_use]
    pub(crate) fn get_selected_folder_entry_paths(&self) -> (Vec<String>, usize) {
        if self.is_collection_popup_interactive() && self.dock_folder_popup_open {
            return (self.get_dock_folder_popup_selected_paths(), usize::MAX);
        }
        for (index, widget) in self.widgets.iter().enumerate() {
            if widget.widget_type != DesktopWidgetType::FolderMapping {
                continue;
            }
            let paths: Vec<String> = widget
                .folder_entries
                .iter()
                .filter(|entry| entry.selected && !entry.full_path.is_empty())
                .map(|entry| entry.full_path.clone())
                .collect();
            if !paths.is_empty() {
                return (paths, index);
            }
        }
        (Vec::new(), usize::MAX)
    }

    /// Legacy `FindFolderMappingShortcutTarget`.
    #[must_use]
    pub(crate) fn find_folder_mapping_shortcut_target(&self) -> usize {
        let (_, selected_entry_widget) = self.get_selected_folder_entry_paths();
        if selected_entry_widget < self.widgets.len() {
            return selected_entry_widget;
        }

        let active_file_group_mapping = |group: &crate::types::DesktopWidget| -> usize {
            if group.widget_type != DesktopWidgetType::FileGroup {
                return usize::MAX;
            }
            let Some(child_index) = self.find_widget_index_by_id(&group.active_category_id) else {
                return usize::MAX;
            };
            if self.widgets[child_index].widget_type == DesktopWidgetType::FolderMapping
                && !self.widgets[child_index].source_folder_path.is_empty()
            {
                child_index
            } else {
                usize::MAX
            }
        };
        if self.keyboard_nav_inside_widget && self.keyboard_nav_widget_index < self.widgets.len() {
            let child_index =
                active_file_group_mapping(&self.widgets[self.keyboard_nav_widget_index]);
            if child_index < self.widgets.len() {
                return child_index;
            }
        }
        for (index, widget) in self.widgets.iter().enumerate() {
            if widget.widget_type == DesktopWidgetType::FileGroup
                && point_in_rect(&widget.bounds, self.last_mouse_point)
            {
                let child_index = active_file_group_mapping(widget);
                if child_index < self.widgets.len() {
                    return child_index;
                }
            }
            if widget.widget_type != DesktopWidgetType::FolderMapping
                || widget.source_folder_path.is_empty()
            {
                continue;
            }
            if point_in_rect(&widget.bounds, self.last_mouse_point) {
                return index;
            }
        }
        for (index, widget) in self.widgets.iter().enumerate() {
            if widget.widget_type == DesktopWidgetType::FileGroup && widget.selected {
                let child_index = active_file_group_mapping(widget);
                if child_index < self.widgets.len() {
                    return child_index;
                }
            }
            if widget.widget_type == DesktopWidgetType::FolderMapping
                && widget.selected
                && !widget.source_folder_path.is_empty()
            {
                return index;
            }
        }
        usize::MAX
    }

    /// Legacy `CopyCutSelectedFolderEntries`.
    pub(crate) fn copy_cut_selected_folder_entries(&mut self, cut: bool) -> bool {
        let (paths, _) = self.get_selected_folder_entry_paths();
        if paths.is_empty() {
            return false;
        }
        let Some(data_object) = self.create_file_drop_data_object(&paths) else {
            return false;
        };

        self.cut_paths.clear();
        if cut {
            // SAFETY: plain clipboard medium ownership through `SetData`.
            unsafe {
                let format = FORMATETC {
                    cfFormat: RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) as u16,
                    ptd: std::ptr::null_mut(),
                    dwAspect: DVASPECT_CONTENT.0,
                    lindex: -1,
                    tymed: TYMED_HGLOBAL.0 as u32,
                };
                let memory = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of::<u32>());
                if let Ok(memory) = memory {
                    let medium = STGMEDIUM {
                        tymed: TYMED_HGLOBAL.0 as u32,
                        u: windows::Win32::System::Com::STGMEDIUM_0 { hGlobal: memory },
                        ..Default::default()
                    };
                    let pointer = GlobalLock(medium.u.hGlobal);
                    if !pointer.is_null() {
                        *(pointer as *mut u32) = DROPEFFECT_MOVE.0;
                        let _ = GlobalUnlock(medium.u.hGlobal);
                    }
                    let _ = data_object.SetData(&format, &medium, true);
                }
            }

            for path in &paths {
                self.cut_paths.insert(path.clone());
            }
        }

        // SAFETY: COM clipboard publication; the object is copied by OLE.
        unsafe {
            let _ = windows::Win32::System::Ole::OleSetClipboard(&data_object);
            let _ = windows::Win32::System::Ole::OleFlushClipboard();
        }
        self.update_cut_state();
        if !self.hwnd.0.is_null() {
            // SAFETY: invalidation of the app-owned overlay window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
        }
        self.invalidate_floating_dock_window(false);
        true
    }

    /// Legacy `DeleteSelectedFolderEntries`.
    pub(crate) fn delete_selected_folder_entries(&mut self, permanent_delete: bool) -> bool {
        let (paths, _) = self.get_selected_folder_entry_paths();
        if paths.is_empty() {
            return false;
        }
        for path in &paths {
            self.cut_paths.remove(path);
        }

        let flags = if permanent_delete {
            FOF_WANTNUKEWARNING
        } else {
            FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI
        };
        let steps = vec![ShellFileOperationStep {
            function: FO_DELETE,
            sources: paths,
            destination: String::new(),
            flags: flags.0 as u16,
        }];
        let completion: ShellFileCompletion = Box::new(|app, succeeded| {
            if !succeeded {
                return;
            }
            app.reload_items();
            if app.is_collection_popup_interactive() && app.dock_folder_popup_open {
                app.refresh_dock_folder_popup();
            }
        });
        self.queue_shell_file_operation(steps, Some(completion));
        true
    }

    /// Legacy keyboard `Ctrl+X`/`Ctrl+C` desktop item clipboard publication.
    pub(crate) fn copy_cut_selected_desktop_items(&mut self, cut: bool) -> bool {
        self.cut_paths.clear();
        let mut pidls: Vec<*const windows::Win32::UI::Shell::Common::ITEMIDLIST> = Vec::new();
        let mut selected_indexes: Vec<usize> = Vec::new();
        for (index, item) in self.items.iter().enumerate() {
            if !item.selected || !item.desktop_icon_clsid.is_empty() {
                continue;
            }
            pidls.push(item.child_pidl.get().cast_const());
            selected_indexes.push(index);
        }
        if pidls.is_empty() {
            return false;
        }
        let Some(desktop_folder) = self.desktop_folder.clone() else {
            return false;
        };
        // SAFETY: the child PIDLs belong to the desktop folder.
        let data_object: windows::core::Result<IDataObject> =
            unsafe { desktop_folder.GetUIObjectOf(self.hwnd, &pidls, None) };
        let Ok(data_object) = data_object else {
            return false;
        };

        if cut {
            // SAFETY: plain clipboard medium ownership through `SetData`.
            unsafe {
                let format = FORMATETC {
                    cfFormat: RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) as u16,
                    ptd: std::ptr::null_mut(),
                    dwAspect: DVASPECT_CONTENT.0,
                    lindex: -1,
                    tymed: TYMED_HGLOBAL.0 as u32,
                };
                if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of::<u32>()) {
                    let medium = STGMEDIUM {
                        tymed: TYMED_HGLOBAL.0 as u32,
                        u: windows::Win32::System::Com::STGMEDIUM_0 { hGlobal: memory },
                        ..Default::default()
                    };
                    let pointer = GlobalLock(medium.u.hGlobal);
                    if !pointer.is_null() {
                        *(pointer as *mut u32) = DROPEFFECT_MOVE.0;
                        let _ = GlobalUnlock(medium.u.hGlobal);
                    }
                    let _ = data_object.SetData(&format, &medium, true);
                }
            }
        }
        // SAFETY: COM clipboard publication; the object is copied by OLE.
        unsafe {
            let _ = windows::Win32::System::Ole::OleSetClipboard(&data_object);
            let _ = windows::Win32::System::Ole::OleFlushClipboard();
        }

        if cut {
            for index in selected_indexes {
                let mut path = [0u16; 260];
                let pidl = self.items[index].absolute_pidl.get();
                if pidl.is_null() {
                    continue;
                }
                // SAFETY: the PIDL belongs to the desktop item.
                if unsafe {
                    windows::Win32::UI::Shell::SHGetPathFromIDListW(pidl.cast_const(), &mut path)
                }
                .as_bool()
                {
                    let length = path
                        .iter()
                        .position(|unit| *unit == 0)
                        .unwrap_or(path.len());
                    self.cut_paths
                        .insert(String::from_utf16_lossy(&path[..length]));
                }
            }
            self.update_cut_state();
            if !self.hwnd.0.is_null() {
                // SAFETY: invalidation of the app-owned overlay window.
                let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
            }
        }
        true
    }

    /// Legacy keyboard `VK_DELETE` desktop item half.
    pub(crate) fn delete_selected_desktop_items(&mut self, permanent_delete: bool) {
        self.cut_paths.clear();
        let mut paths: Vec<String> = Vec::new();
        for item in &self.items {
            if !item.selected || !item.desktop_icon_clsid.is_empty() {
                continue;
            }
            let mut path = [0u16; 260];
            let pidl = item.absolute_pidl.get();
            if pidl.is_null() {
                continue;
            }
            // SAFETY: the PIDL belongs to the desktop item and the buffer is writable.
            if unsafe {
                windows::Win32::UI::Shell::SHGetPathFromIDListW(pidl.cast_const(), &mut path)
            }
            .as_bool()
            {
                let length = path
                    .iter()
                    .position(|unit| *unit == 0)
                    .unwrap_or(path.len());
                let path = String::from_utf16_lossy(&path[..length]);
                self.cut_paths.remove(&path);
                paths.push(path);
            }
        }
        if paths.is_empty() {
            return;
        }
        let flags = if permanent_delete {
            FOF_WANTNUKEWARNING
        } else {
            FOF_ALLOWUNDO | FOF_NOCONFIRMATION
        };
        let steps = vec![ShellFileOperationStep {
            function: FO_DELETE,
            sources: paths,
            destination: String::new(),
            flags: flags.0 as u16,
        }];
        let completion: ShellFileCompletion = Box::new(|app, _| {
            app.reload_items();
        });
        self.queue_shell_file_operation(steps, Some(completion));
    }

    /// Legacy `PasteClipboardToFolderMapping`.
    pub(crate) fn paste_clipboard_to_folder_mapping(&mut self, widget_index: usize) -> bool {
        let Some(widget) = self.widgets.get(widget_index) else {
            return false;
        };
        if widget.widget_type != DesktopWidgetType::FolderMapping
            || widget.source_folder_path.is_empty()
        {
            return false;
        }
        let folder_path = widget.source_folder_path.clone();
        self.paste_clipboard_to_folder_path(&folder_path)
    }

    /// Legacy `PasteClipboardToFolderPath`.
    pub(crate) fn paste_clipboard_to_folder_path(&mut self, target_folder_path: &str) -> bool {
        if target_folder_path.is_empty() {
            return false;
        }
        let target_wide = wide_z(target_folder_path);
        // SAFETY: NUL-terminated path buffer.
        let attributes = unsafe { GetFileAttributesW(PCWSTR(target_wide.as_ptr())) };
        if attributes == INVALID_FILE_ATTRIBUTES || (attributes & FILE_ATTRIBUTE_DIRECTORY.0) == 0 {
            return false;
        }

        // SAFETY: plain OLE clipboard access.
        let Ok(clip_object) = (unsafe { OleGetClipboard() }) else {
            return false;
        };
        let mut action = DropAction::Copy;
        if let Some(effect) = clipboard_preferred_effect(&clip_object) {
            if effect & DROPEFFECT_MOVE.0 != 0 {
                action = DropAction::Move;
            } else if effect & DROPEFFECT_LINK.0 != 0 {
                action = DropAction::Link;
            }
        }
        let paths = clipboard_drop_paths(&clip_object);
        if paths.is_empty() {
            return false;
        }

        let mut source_list = DragSourceList {
            has_external_files: true,
            ..Default::default()
        };
        for path in paths {
            let entry = DragSourceEntry {
                kind: DropSourceKind::ExternalFile,
                source_index: source_list.entries.len(),
                file_path: path.clone(),
                display_name: std::path::Path::new(&path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                ..DragSourceEntry::new()
            };
            source_list.entries.push(entry);
        }

        if action == DropAction::Link {
            let succeeded =
                self.materialize_files_to_folder(&source_list, target_folder_path, action, None);
            self.finish_clipboard_paste(action, succeeded);
            return true;
        }

        let completion: ShellFileCompletion = Box::new(move |app, succeeded| {
            app.finish_clipboard_paste(action, succeeded);
        });
        let queued = self.materialize_files_to_folder(
            &source_list,
            target_folder_path,
            action,
            Some(completion),
        );
        if !queued {
            self.finish_clipboard_paste(action, false);
            return false;
        }
        true
    }

    /// Legacy `PasteClipboardToDesktop`.
    pub(crate) fn paste_clipboard_to_desktop(&mut self) -> bool {
        let mut from_desktop = false;
        let mut clip_paths: HashSet<String> = HashSet::new();

        // SAFETY: plain OLE clipboard access.
        if let Ok(clip_object) = unsafe { OleGetClipboard() } {
            if let Some(effect) = clipboard_preferred_effect(&clip_object) {
                if effect & DROPEFFECT_MOVE.0 != 0 {
                    for path in clipboard_drop_paths(&clip_object) {
                        clip_paths.insert(path);
                    }
                }
            }
        }

        if !clip_paths.is_empty() {
            for item in &self.items {
                let mut path = [0u16; 260];
                let pidl = item.absolute_pidl.get();
                if pidl.is_null() {
                    continue;
                }
                // SAFETY: the PIDL belongs to the desktop item and the buffer is writable.
                if unsafe {
                    windows::Win32::UI::Shell::SHGetPathFromIDListW(pidl.cast_const(), &mut path)
                }
                .as_bool()
                {
                    let length = path
                        .iter()
                        .position(|unit| *unit == 0)
                        .unwrap_or(path.len());
                    let path = String::from_utf16_lossy(&path[..length]);
                    if clip_paths.contains(&path) {
                        from_desktop = true;
                        break;
                    }
                }
            }
        }

        if from_desktop {
            self.cut_paths.clear();
            // SAFETY: plain clipboard emptying after the desktop item moves.
            unsafe {
                if windows::Win32::System::DataExchange::OpenClipboard(Some(self.hwnd)).is_ok() {
                    let _ = windows::Win32::System::DataExchange::EmptyClipboard();
                    let _ = windows::Win32::System::DataExchange::CloseClipboard();
                }
            }
            self.update_cut_state();
            if !self.hwnd.0.is_null() {
                // SAFETY: invalidation of the app-owned overlay window.
                let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
            }
            return true;
        }

        let mut desktop_path = [0u16; 260];
        // SAFETY: fixed desktop folder query into the buffer.
        let desktop_ok = unsafe {
            SHGetSpecialFolderPathW(
                None,
                &mut desktop_path,
                i32::try_from(CSIDL_DESKTOPDIRECTORY).unwrap_or(16),
                false,
            )
        }
        .as_bool();
        if desktop_ok {
            let length = desktop_path
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(desktop_path.len());
            let desktop_path = String::from_utf16_lossy(&desktop_path[..length]);
            if self.paste_clipboard_to_folder_path(&desktop_path) {
                return true;
            }
        }

        let Some(desktop_folder) = self.desktop_folder.clone() else {
            return true;
        };
        // SAFETY: the desktop folder is live.
        let background_menu: windows::core::Result<windows::Win32::UI::Shell::IContextMenu> =
            unsafe { desktop_folder.CreateViewObject(self.hwnd) };
        if let Ok(background_menu) = background_menu {
            let info = CMINVOKECOMMANDINFOEX {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                hwnd: self.shell_dialog_owner_hwnd(),
                lpVerb: PCSTR(c"paste".as_ptr().cast::<u8>()),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            crate::crashlog::safe_invoke_command(&background_menu, &info);
            self.reload_items();
        }
        true
    }

    /// Legacy paste operation completion: moves clear the clipboard and every
    /// successful paste reloads the desktop.
    fn finish_clipboard_paste(&mut self, action: DropAction, succeeded: bool) {
        if !succeeded {
            return;
        }
        if action == DropAction::Move {
            self.cut_paths.clear();
            // SAFETY: plain clipboard emptying after a successful move.
            unsafe {
                if windows::Win32::System::DataExchange::OpenClipboard(Some(self.hwnd)).is_ok() {
                    let _ = windows::Win32::System::DataExchange::EmptyClipboard();
                    let _ = windows::Win32::System::DataExchange::CloseClipboard();
                }
            }
        }
        self.reload_items();
        if self.dock_folder_popup_open {
            self.refresh_dock_folder_popup();
        }
    }
}

fn point_in_rect(rect: &RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}
