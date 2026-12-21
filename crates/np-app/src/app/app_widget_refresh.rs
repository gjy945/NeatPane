//! Port of the legacy `src/app/app_widget_refresh.cpp`.
//!
//! Folder-mapping enumeration and automatic file-category collection.

use std::collections::HashMap;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{FILETIME, HANDLE, SIZE};
use windows::Win32::Storage::FileSystem::{
    FindClose, FindFirstFileW, FindNextFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
    FILE_ATTRIBUTE_NORMAL, WIN32_FIND_DATAW,
};
use windows::Win32::UI::Shell::{
    SHGetFileInfoW, SHParseDisplayName, SHGFI_FLAGS, SHGFI_SYSICONINDEX,
};

use crate::app::desktop_app::{DesktopApp, IconLoadPhase, IconLoadTask, SendPidl};
use crate::folder_sort_rules::{self, SortEntry};
use crate::types::{DesktopWidgetType, FolderEntry, IconState, OwnedBitmap};
use crate::utils::{are_explorer_hidden_items_visible, to_upper_invariant};

fn wide_z(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_array(value: &[u16]) -> String {
    let len = value.iter().position(|&c| c == 0).unwrap_or(value.len());
    String::from_utf16_lossy(&value[..len])
}

impl SortEntry for FolderEntry {
    fn name(&self) -> &str {
        &self.name
    }

    fn full_path(&self) -> &str {
        &self.full_path
    }

    fn is_directory(&self) -> bool {
        self.is_directory
    }

    fn last_write_time(&self) -> FILETIME {
        self.last_write_time
    }
}

/// One cached folder icon preserved across directory enumeration.
struct OldFolderIcon {
    bitmap: Option<OwnedBitmap>,
    size: SIZE,
    sys_icon_index: i32,
    shortcut_arrow: bool,
    is_shortcut: bool,
    is_application_shortcut: bool,
    icon_state: IconState,
}

impl DesktopApp {
    /// Legacy `EnumerateFolderMappingEntries`.
    pub(crate) fn enumerate_folder_mapping_entries(
        &mut self,
        widget_index: usize,
        enqueue_icon_loads: bool,
    ) {
        if widget_index >= self.widgets.len() {
            return;
        }
        let widget = &mut self.widgets[widget_index] as *mut crate::types::DesktopWidget;
        // SAFETY: the widget lives in the app-owned model.
        let widget_id = unsafe { (*widget).id.clone() };
        self.enumerate_folder_mapping_widget_ptr(widget, &widget_id, enqueue_icon_loads);
    }

    /// Shared enumeration for model widgets and the temporary Dock folder popup widget.
    pub(crate) fn enumerate_folder_mapping_widget_ptr(
        &mut self,
        widget: *mut crate::types::DesktopWidget,
        widget_id: &str,
        enqueue_icon_loads: bool,
    ) {
        if widget.is_null() {
            return;
        }
        let show_hidden_items = are_explorer_hidden_items_visible();
        let mut old_icon_cache: HashMap<String, OldFolderIcon> = HashMap::new();
        // SAFETY: widget pointers live in the app-owned model for this call.
        let widget_ref = unsafe { &mut *widget };
        for entry in &mut widget_ref.folder_entries {
            if !entry.full_path.is_empty() {
                if let Some(bitmap) = entry.icon_bitmap.take() {
                    old_icon_cache.insert(
                        to_upper_invariant(&entry.full_path),
                        OldFolderIcon {
                            bitmap: Some(bitmap),
                            size: entry.icon_bitmap_size,
                            sys_icon_index: entry.sys_icon_index,
                            shortcut_arrow: entry.shortcut_arrow,
                            is_shortcut: entry.is_shortcut,
                            is_application_shortcut: entry.is_application_shortcut,
                            icon_state: entry.icon_state,
                        },
                    );
                }
            } else {
                entry.icon_bitmap.take();
            }
        }
        widget_ref.folder_entries.clear();

        let source_folder = widget_ref.source_folder_path.clone();
        if source_folder.is_empty() {
            return;
        }
        let search = wide_z(&format!("{source_folder}\\*"));
        let mut find_data = WIN32_FIND_DATAW::default();
        // SAFETY: valid search pattern and output buffer.
        let find = match unsafe { FindFirstFileW(PCWSTR(search.as_ptr()), &mut find_data) } {
            Ok(handle) if handle != HANDLE::default() => handle,
            _ => return,
        };

        let mut entries = Vec::new();
        loop {
            let name = wide_array(&find_data.cFileName);
            if name != "." && name != ".." {
                let always_hidden = crate::shell_item_visibility::is_always_hidden(&name);
                let hidden = (find_data.dwFileAttributes & FILE_ATTRIBUTE_HIDDEN.0) != 0;
                if !always_hidden && (show_hidden_items || !hidden) {
                    let mut entry = FolderEntry {
                        name: name.clone(),
                        full_path: format!("{source_folder}\\{name}"),
                        is_directory: (find_data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0)
                            != 0,
                        last_write_time: find_data.ftLastWriteTime,
                        ..FolderEntry::default()
                    };
                    let path_w = wide_z(&entry.full_path);
                    let mut info = windows::Win32::UI::Shell::SHFILEINFOW::default();
                    // SAFETY: file info query with a writable output.
                    unsafe {
                        SHGetFileInfoW(
                            PCWSTR(path_w.as_ptr()),
                            FILE_ATTRIBUTE_NORMAL,
                            Some(&mut info),
                            std::mem::size_of::<windows::Win32::UI::Shell::SHFILEINFOW>() as u32,
                            SHGFI_SYSICONINDEX,
                        );
                    }
                    entry.sys_icon_index = info.iIcon;

                    let upper_path = to_upper_invariant(&entry.full_path);
                    if let Some(old) = old_icon_cache.get_mut(&upper_path) {
                        if old.sys_icon_index == entry.sys_icon_index {
                            entry.icon_bitmap = old.bitmap.take();
                            entry.icon_bitmap_size = old.size;
                            entry.shortcut_arrow = old.shortcut_arrow;
                            entry.is_shortcut = old.is_shortcut;
                            entry.is_application_shortcut = old.is_application_shortcut;
                            entry.icon_state = old.icon_state;
                            old_icon_cache.remove(&upper_path);
                            if enqueue_icon_loads {
                                match entry.icon_state {
                                    IconState::IconReady => {
                                        if let Some(pidl) = parse_pidl(&entry.full_path) {
                                            self.enqueue_icon_load(IconLoadTask {
                                                serial: self.icon_load_serial,
                                                request_key: String::new(),
                                                layout_key: String::new(),
                                                widget_id: widget_id.to_owned(),
                                                absolute_pidl: SendPidl::from_pidl(pidl),
                                                sys_icon_index: entry.sys_icon_index,
                                                parsing_name: String::new(),
                                                is_desktop_item: false,
                                                folder_path: entry.full_path.clone(),
                                                phase: IconLoadPhase::Phase2,
                                            });
                                        }
                                    }
                                    IconState::Loading => {
                                        if let Some(pidl) = parse_pidl(&entry.full_path) {
                                            self.enqueue_icon_load(IconLoadTask {
                                                serial: self.icon_load_serial,
                                                request_key: String::new(),
                                                layout_key: String::new(),
                                                widget_id: widget_id.to_owned(),
                                                absolute_pidl: SendPidl::from_pidl(pidl),
                                                sys_icon_index: entry.sys_icon_index,
                                                parsing_name: entry.name.clone(),
                                                is_desktop_item: false,
                                                folder_path: entry.full_path.clone(),
                                                phase: IconLoadPhase::Phase1,
                                            });
                                        }
                                    }
                                    IconState::FullQuality => {}
                                }
                            }
                        } else {
                            old_icon_cache.remove(&upper_path);
                            entry.icon_state = IconState::Loading;
                            if enqueue_icon_loads {
                                enqueue_phase1(self, widget_id, &entry);
                            }
                        }
                    } else {
                        entry.icon_state = IconState::Loading;
                        if enqueue_icon_loads {
                            enqueue_phase1(self, widget_id, &entry);
                        }
                    }
                    entries.push(entry);
                }
            }
            // SAFETY: the find handle is open.
            if unsafe { FindNextFileW(find, &mut find_data) }.is_err() {
                break;
            }
        }
        // SAFETY: the find handle is owned here.
        let _ = unsafe { FindClose(find) };
        old_icon_cache.clear();

        entries.sort_by(|a, b| {
            if a.is_directory != b.is_directory {
                return b.is_directory.cmp(&a.is_directory);
            }
            folder_sort_rules::compare_insensitive(&a.name, &b.name).cmp(&0)
        });
        let widget = unsafe { &mut *widget };
        let mode = folder_sort_rules::normalize_mode(widget.folder_sort_mode);
        if mode != folder_sort_rules::MANUAL {
            folder_sort_rules::stable_sort(
                &mut entries,
                widget.folder_sort_mode,
                widget.folder_sort_ascending,
            );
        } else if !widget.item_keys.is_empty() {
            let mut order: HashMap<String, usize> = HashMap::new();
            for (index, key) in widget.item_keys.iter().enumerate() {
                order.insert(to_upper_invariant(key), index);
            }
            entries.sort_by(|a, b| {
                let a_index = order.get(&to_upper_invariant(&a.full_path));
                let b_index = order.get(&to_upper_invariant(&b.full_path));
                match (a_index, b_index) {
                    (Some(a_index), Some(b_index)) => a_index.cmp(b_index),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                }
            });
        }
        let mut order_keys = Vec::new();
        folder_sort_rules::rewrite_order_keys(&entries, &mut order_keys);
        widget.item_keys = order_keys;
        widget.folder_entries = entries;
    }

    /// Legacy `RefreshFolderMappingWidget`.
    pub(crate) fn refresh_folder_mapping_widget(&mut self, widget_index: usize) {
        if widget_index >= self.widgets.len() {
            return;
        }
        self.enumerate_folder_mapping_entries(widget_index, true);
    }

    /// Legacy `EnforceSingleAutoCollectFileCategory`.
    pub(crate) fn enforce_single_auto_collect_file_category(&mut self, active_widget_index: usize) {
        for (index, widget) in self.widgets.iter_mut().enumerate() {
            if index != active_widget_index
                && widget.widget_type == DesktopWidgetType::FileCategories
            {
                widget.auto_collect = false;
            }
        }
    }

    /// Legacy `CollectFileCategoryWidget`.
    pub(crate) fn collect_file_category_widget(
        &mut self,
        widget_index: usize,
        persist: bool,
    ) -> bool {
        if widget_index >= self.widgets.len()
            || self.widgets[widget_index].widget_type != DesktopWidgetType::FileCategories
        {
            return false;
        }
        let app_ptr = self.self_ptr.get();
        let widget_app: Option<crate::widgets::widget_base::WidgetAppPtr> = if app_ptr.is_null() {
            None
        } else {
            Some(app_ptr as *mut dyn crate::widgets::widget_base::WidgetApp)
        };
        let data = &mut self.widgets[widget_index] as *mut crate::types::DesktopWidget;
        let mut collector =
            crate::widgets::file_categories::FileCategories::new(Some(data), widget_app);
        let changed = collector.collect_top_level_desktop_items();
        if !changed {
            return false;
        }
        self.refresh_collected_keys_cache();
        if persist {
            self.layout_items();
            self.rebuild_containers_and_items();
            self.save_layout_slots();
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the overlay window.
                unsafe {
                    let _ =
                        windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
                }
            }
        }
        true
    }

    /// Legacy `ApplyAutoCollectFileCategoryWidgets`.
    pub(crate) fn apply_auto_collect_file_category_widgets(&mut self) {
        let mut active: Option<usize> = None;
        for index in 0..self.widgets.len() {
            if self.widgets[index].widget_type != DesktopWidgetType::FileCategories {
                continue;
            }
            let app_ptr = self.self_ptr.get();
            let widget_app: Option<crate::widgets::widget_base::WidgetAppPtr> = if app_ptr.is_null()
            {
                None
            } else {
                Some(app_ptr as *mut dyn crate::widgets::widget_base::WidgetApp)
            };
            let data = &mut self.widgets[index] as *mut crate::types::DesktopWidget;
            let mut collector =
                crate::widgets::file_categories::FileCategories::new(Some(data), widget_app);
            collector.prune_uncollectable_items();
            if self.widgets[index].auto_collect {
                if active.is_none() {
                    active = Some(index);
                } else {
                    self.widgets[index].auto_collect = false;
                }
            }
        }
        self.refresh_collected_keys_cache();
        if let Some(active) = active {
            self.collect_file_category_widget(active, false);
        }
    }
}

fn parse_pidl(path: &str) -> Option<crate::types::PidlAbsolute> {
    let wide = wide_z(path);
    let mut pidl: *mut windows::Win32::UI::Shell::Common::ITEMIDLIST = std::ptr::null_mut();
    // SAFETY: valid path; the returned PIDL is owned by the caller.
    let result = unsafe {
        SHParseDisplayName(
            PCWSTR(wide.as_ptr()),
            None::<&windows::Win32::System::Com::IBindCtx>,
            &mut pidl,
            0,
            None,
        )
    };
    if result.is_ok() && !pidl.is_null() {
        Some(pidl)
    } else {
        None
    }
}

fn enqueue_phase1(app: &mut DesktopApp, widget_id: &str, entry: &FolderEntry) {
    let Some(pidl) = parse_pidl(&entry.full_path) else {
        return;
    };
    app.enqueue_icon_load(IconLoadTask {
        serial: app.icon_load_serial,
        request_key: String::new(),
        layout_key: to_upper_invariant(&entry.full_path),
        widget_id: widget_id.to_owned(),
        absolute_pidl: SendPidl::from_pidl(pidl),
        sys_icon_index: entry.sys_icon_index,
        parsing_name: entry.name.clone(),
        is_desktop_item: false,
        folder_path: entry.full_path.clone(),
        phase: IconLoadPhase::Phase1,
    });
}

/// Keeps the `SHGFI_FLAGS` import used when the icon flags change.
const _: Option<SHGFI_FLAGS> = None;
