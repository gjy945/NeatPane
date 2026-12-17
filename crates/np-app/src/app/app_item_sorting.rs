//! Port of the legacy `app_item_sorting.cpp` module: desktop and widget
//! sorting plus clipboard cut-state updates.

use std::cmp::Ordering;
use std::collections::HashSet;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::Storage::FileSystem::{
    CompareFileTime, GetFileAttributesExW, GetFileExInfoStandard, WIN32_FILE_ATTRIBUTE_DATA,
};
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{ReleaseStgMedium, CF_HDROP, DROPEFFECT_MOVE};
use windows::Win32::UI::Shell::{
    DragQueryFileW, SHGetPathFromIDListW, CFSTR_PREFERREDDROPEFFECT, HDROP,
};

use crate::app::app_desktop_reload::{are_grid_slots_marked, mark_grid_area};
use crate::folder_sort_rules;
use crate::types::{DesktopWidgetType, GridCell, GridSpan};
use crate::utils::to_upper_invariant;

/// Widens a UTF-8 string into a NUL-terminated UTF-16 buffer.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

impl crate::app::desktop_app::DesktopApp {
    /// Legacy `SortIconsByName`.
    pub(crate) fn sort_icons_by_name(&mut self, ascending: bool) {
        self.sort_icons(ascending, false);
    }

    /// Legacy `SortIconsByType`.
    pub(crate) fn sort_icons_by_type(&mut self, ascending: bool) {
        self.sort_icons(ascending, true);
    }

    /// Shared body of `SortIconsByName` / `SortIconsByType`.
    fn sort_icons(&mut self, ascending: bool, by_type: bool) {
        let first_page_id = self
            .get_first_page_grid_page()
            .map(|page| page.id.clone())
            .unwrap_or_default();
        let pages: Vec<(String, i32, i32)> = self
            .grid_pages
            .iter()
            .map(|page| (page.id.clone(), page.columns, page.rows))
            .collect();

        for (page_id, columns, rows) in pages {
            let mut order: Vec<usize> = Vec::new();
            for index in 0..self.items.len() {
                if self.items[index].name.is_empty() || self.is_item_in_any_widget(&self.items[index])
                {
                    continue;
                }
                if self.items[index].grid_cell.page_id.is_empty() {
                    self.items[index].grid_cell.page_id = first_page_id.clone();
                }
                if self.items[index].grid_cell.page_id == page_id {
                    order.push(index);
                }
            }

            let mut keys: Vec<(usize, String, String)> = order
                .iter()
                .map(|&index| {
                    (
                        index,
                        to_upper_invariant(&self.items[index].type_name),
                        to_upper_invariant(&self.items[index].name),
                    )
                })
                .collect();
            keys.sort_by(|a, b| {
                let ordering = if by_type {
                    a.1.cmp(&b.1).then_with(|| a.2.cmp(&b.2))
                } else {
                    a.2.cmp(&b.2)
                };
                if ascending {
                    ordering
                } else {
                    ordering.reverse()
                }
            });

            let mut used_slots: HashSet<String> = HashSet::new();
            let widget_areas: Vec<(GridCell, GridSpan)> = self
                .widgets
                .iter()
                .filter(|widget| {
                    !self.is_grouped_widget(widget) && widget.grid_cell.page_id == page_id
                })
                .map(|widget| (widget.grid_cell.clone(), widget.grid_span))
                .collect();
            for (cell, span) in widget_areas {
                mark_grid_area(&mut used_slots, &cell, span);
            }

            let page_rows = rows.max(1);
            let total_slots = columns * rows;
            let mut search_slot = 0;
            for (item_index, _, _) in &keys {
                let item_index = *item_index;
                let span = GridSpan {
                    columns: 1,
                    rows: 1,
                };
                self.items[item_index].grid_span = span;
                let mut placed = false;
                let mut slot = search_slot;
                while slot < total_slots {
                    let cell = GridCell {
                        page_id: page_id.clone(),
                        column: slot / page_rows,
                        row: slot % page_rows,
                    };
                    if cell.column < columns
                        && cell.row < rows
                        && !are_grid_slots_marked(&used_slots, &cell, span)
                    {
                        self.items[item_index].grid_cell = cell.clone();
                        self.items[item_index].slot = cell.column * page_rows + cell.row;
                        mark_grid_area(&mut used_slots, &cell, span);
                        search_slot = slot + 1;
                        placed = true;
                        break;
                    }
                    slot += 1;
                }
                if !placed {
                    let cell = self.items[item_index].grid_cell.clone();
                    mark_grid_area(&mut used_slots, &cell, span);
                }
            }
        }

        self.layout_items();
        self.save_layout_slots();
        if !self.hwnd.0.is_null() {
            // SAFETY: invalidates the app-owned overlay window for repaint.
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, true);
            }
        }
    }

    /// Legacy `SortWidgetContents`.
    pub(crate) fn sort_widget_contents(&mut self, widget_index: usize, mode: i32, ascending: bool) {
        let Some(widget) = self.widgets.get(widget_index) else {
            return;
        };

        if widget.widget_type == DesktopWidgetType::CollectionGroup {
            let mut active = widget.active_category_id.clone();
            if !widget.child_widget_ids.contains(&active) {
                active = widget
                    .child_widget_ids
                    .first()
                    .cloned()
                    .unwrap_or_default();
            }
            if let Some(active_index) = self.find_widget_index_by_id(&active) {
                if self.widgets[active_index].widget_type == DesktopWidgetType::Collection {
                    self.sort_widget_contents(active_index, mode, ascending);
                }
            }
            return;
        }

        let widget_type = widget.widget_type;
        if widget_type == DesktopWidgetType::FolderMapping {
            let normalized = folder_sort_rules::normalize_mode(mode);
            {
                let widget = &mut self.widgets[widget_index];
                widget.folder_sort_mode = normalized;
                widget.folder_sort_ascending = ascending;
                folder_sort_rules::stable_sort(
                    &mut widget.folder_entries,
                    widget.folder_sort_mode,
                    widget.folder_sort_ascending,
                );
                let mut keys = std::mem::take(&mut widget.item_keys);
                folder_sort_rules::rewrite_order_keys(&widget.folder_entries, &mut keys);
                widget.item_keys = keys;
            }
            self.refresh_folder_mapping_widget(widget_index);
            self.rebuild_containers_and_items();
            self.save_layout_slots();
            if !self.hwnd.0.is_null() {
                // SAFETY: invalidates the app-owned overlay window for repaint.
                unsafe {
                    let _ = InvalidateRect(Some(self.hwnd), None, true);
                }
            }
        } else if widget_type == DesktopWidgetType::FileCategories
            || widget_type == DesktopWidgetType::Collection
        {
            let mut keys: Vec<String> = Vec::new();
            let mut seen: HashSet<String> = HashSet::new();
            for raw_key in &self.widgets[widget_index].item_keys {
                let normalized_key = to_upper_invariant(raw_key);
                if seen.insert(normalized_key) {
                    keys.push(raw_key.clone());
                }
            }

            let mut rows: Vec<WidgetSortRow> = keys
                .into_iter()
                .map(|raw| {
                    let index = self.find_item_index_by_key(&raw);
                    let (name, type_name, modified) = index.map_or_else(
                        || (String::new(), String::new(), None),
                        |index| {
                            let item = &self.items[index];
                            (
                                to_upper_invariant(&item.name),
                                to_upper_invariant(&item.type_name),
                                if mode == 2 {
                                    file_modified_time(&item.parsing_name)
                                } else {
                                    None
                                },
                            )
                        },
                    );
                    WidgetSortRow {
                        raw,
                        index,
                        name,
                        type_name,
                        modified,
                    }
                })
                .collect();

            rows.sort_by(|a, b| {
                let ordering = compare_widget_rows(a, b, mode);
                if ascending {
                    ordering
                } else {
                    ordering.reverse()
                }
            });

            self.widgets[widget_index].item_keys =
                rows.into_iter().map(|row| row.raw).collect();
            self.layout_items();
            self.rebuild_containers_and_items();
            self.save_layout_slots();
            if !self.hwnd.0.is_null() {
                // SAFETY: invalidates the app-owned overlay window for repaint.
                unsafe {
                    let _ = InvalidateRect(Some(self.hwnd), None, true);
                }
            }
        }
    }

    /// Legacy `UpdateCutState`: refreshes cut flags from the clipboard
    /// `Preferred DropEffect` + `CF_HDROP` payload.
    pub(crate) fn update_cut_state(&mut self) {
        let mut clip_cut_paths: HashSet<String> = HashSet::new();

        // SAFETY: plain OLE clipboard access; every medium is released below.
        unsafe {
            if let Ok(clip_object) = windows::Win32::System::Ole::OleGetClipboard() {
                let cf_preferred = RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT);
                let format_preferred = FORMATETC {
                    cfFormat: cf_preferred as u16,
                    ptd: std::ptr::null_mut(),
                    dwAspect: DVASPECT_CONTENT.0,
                    lindex: -1,
                    tymed: TYMED_HGLOBAL.0 as u32,
                };
                let mut is_move = false;
                if let Ok(medium) = clip_object.GetData(&format_preferred) {
                    if !medium.u.hGlobal.is_invalid() {
                        let pointer = GlobalLock(medium.u.hGlobal);
                        if !pointer.is_null() {
                            let effect = *(pointer as *const u32);
                            if effect & DROPEFFECT_MOVE.0 != 0 {
                                is_move = true;
                            }
                            let _ = GlobalUnlock(medium.u.hGlobal);
                        }
                        release_medium(medium);
                    }
                }

                if is_move {
                    let format_drop = FORMATETC {
                        cfFormat: CF_HDROP.0,
                        ptd: std::ptr::null_mut(),
                        dwAspect: DVASPECT_CONTENT.0,
                        lindex: -1,
                        tymed: TYMED_HGLOBAL.0 as u32,
                    };
                    if let Ok(medium) = clip_object.GetData(&format_drop) {
                        if !medium.u.hGlobal.is_invalid() {
                            let drop = HDROP(medium.u.hGlobal.0);
                            let count = DragQueryFileW(drop, u32::MAX, None);
                            for index in 0..count {
                                let mut buffer = [0u16; 260];
                                if DragQueryFileW(drop, index, Some(&mut buffer)) > 0 {
                                    let length = buffer
                                        .iter()
                                        .position(|unit| *unit == 0)
                                        .unwrap_or(buffer.len());
                                    clip_cut_paths.insert(to_upper_invariant(
                                        &String::from_utf16_lossy(&buffer[..length]),
                                    ));
                                }
                            }
                            release_medium(medium);
                        }
                    }
                }
            }
        }

        for item in &mut self.items {
            item.is_cut = false;
            if !item.desktop_icon_clsid.is_empty() {
                continue;
            }
            let mut buffer = [0u16; 260];
            let pidl = item.absolute_pidl.get();
            if pidl.is_null() {
                continue;
            }
            // SAFETY: the PIDL belongs to the desktop item and the buffer is writable.
            if unsafe { SHGetPathFromIDListW(pidl.cast_const(), &mut buffer) }.as_bool() {
                let length = buffer
                    .iter()
                    .position(|unit| *unit == 0)
                    .unwrap_or(buffer.len());
                let path = to_upper_invariant(&String::from_utf16_lossy(&buffer[..length]));
                if clip_cut_paths.contains(&path) {
                    item.is_cut = true;
                }
            }
        }

        for widget in &mut self.widgets {
            if widget.widget_type != DesktopWidgetType::FolderMapping {
                continue;
            }
            for entry in &mut widget.folder_entries {
                entry.is_cut = false;
                if !entry.full_path.is_empty()
                    && clip_cut_paths.contains(&to_upper_invariant(&entry.full_path))
                {
                    entry.is_cut = true;
                }
            }
        }
        if self.dock_folder_popup_open {
            for entry in &mut self.dock_folder_popup_widget.folder_entries {
                entry.is_cut = false;
                if !entry.full_path.is_empty()
                    && clip_cut_paths.contains(&to_upper_invariant(&entry.full_path))
                {
                    entry.is_cut = true;
                }
            }
        }
    }
}

/// One key row used while sorting a widget's contents.
struct WidgetSortRow {
    raw: String,
    index: Option<usize>,
    name: String,
    type_name: String,
    modified: Option<FILETIME>,
}

/// Legacy comparator body shared by `FileCategories` and `Collection` sorts.
fn compare_widget_rows(a: &WidgetSortRow, b: &WidgetSortRow, mode: i32) -> Ordering {
    if a.index.is_none() || b.index.is_none() {
        return Ordering::Equal;
    }
    match mode {
        1 => a.type_name.cmp(&b.type_name).then_with(|| a.name.cmp(&b.name)),
        2 => {
            if let (Some(ta), Some(tb)) = (a.modified, b.modified) {
                // SAFETY: plain value comparison of two file times.
                let time_cmp = unsafe { CompareFileTime(&ta, &tb) };
                if time_cmp != 0 {
                    return time_cmp.cmp(&0);
                }
            }
            a.name.cmp(&b.name)
        }
        _ => a.name.cmp(&b.name),
    }
}

/// Reads a path's last-write time, mirroring the legacy `GetFileAttributesExW`
/// guard.
fn file_modified_time(path: &str) -> Option<FILETIME> {
    if path.is_empty() {
        return None;
    }
    let mut attributes = WIN32_FILE_ATTRIBUTE_DATA::default();
    let path_wide = wide(path);
    // SAFETY: the path is NUL-terminated and the struct is plain data.
    let read = unsafe {
        GetFileAttributesExW(
            windows::core::PCWSTR(path_wide.as_ptr()),
            GetFileExInfoStandard,
            &mut attributes as *mut _ as *mut core::ffi::c_void,
        )
    };
    read.ok().map(|()| attributes.ftLastWriteTime)
}

/// Releases a storage medium obtained from `IDataObject::GetData`.
///
/// # Safety
/// The medium must come from a successful `GetData` call and not be used
/// afterwards.
unsafe fn release_medium(medium: STGMEDIUM) {
    let mut medium = medium;
    // SAFETY: caller guarantees ownership of a freshly obtained medium.
    unsafe {
        ReleaseStgMedium(&mut medium);
    }
}
