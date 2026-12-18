//! Port of the legacy `src/app/app_desktop_reload.cpp` reload half.
//!
//! Shell change tracking, desktop reload and grid placement of new items.

use std::collections::HashSet;
use std::path::Path;

use windows::Win32::UI::Shell::{
    SHChangeNotifyDeregister, SHChangeNotifyEntry, SHChangeNotifyRegister,
    SHGetSpecialFolderLocation, SHCNE_ATTRIBUTES, SHCNE_CREATE, SHCNE_DELETE,
    SHCNE_MKDIR, SHCNE_RENAMEITEM, SHCNE_RENAMEFOLDER, SHCNE_RMDIR, SHCNE_UPDATEDIR,
    SHCNE_UPDATEITEM, SHCNRF_InterruptLevel, SHCNRF_NewDelivery, SHCNRF_ShellLevel,
    SHCNRF_SOURCE, CSIDL_BITBUCKET,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;

use crate::app::desktop_app::DesktopApp;
use crate::constants::{DOCK_PAGE_ID, SHELL_CHANGE_MESSAGE};
use crate::types::{DockEntryType, GridCell, GridSpan};
use crate::utils::{to_upper_invariant, write_diagnostic_log_entry, DiagnosticLogLevel};

/// Marks every grid cell covered by `span` in `used`.
pub(crate) fn mark_grid_area(used: &mut HashSet<String>, cell: &GridCell, span: GridSpan) {
    for column in cell.column..cell.column + span.columns {
        for row in cell.row..cell.row + span.rows {
            used.insert(format!("{}:{column},{row}", cell.page_id));
        }
    }
}

/// Returns whether any grid cell of the area is already marked.
#[must_use]
pub(crate) fn are_grid_slots_marked(
    used: &HashSet<String>,
    cell: &GridCell,
    span: GridSpan,
) -> bool {
    for column in cell.column..cell.column + span.columns {
        for row in cell.row..cell.row + span.rows {
            if used.contains(&format!("{}:{column},{row}", cell.page_id)) {
                return true;
            }
        }
    }
    false
}

/// Cached uppercase lookup tables for desktop items.
pub(crate) struct DesktopItemLookupCache {
    pub(crate) by_layout_key: std::collections::HashMap<String, usize>,
    pub(crate) window_keys: Vec<String>,
}

impl DesktopApp {
    /// Builds the desktop item lookup cache on first use.
    pub(crate) fn ensure_item_lookup_cache(&self) {
        if self.item_lookup_cache.borrow().is_some() {
            return;
        }
        let mut by_layout_key = std::collections::HashMap::with_capacity(self.items.len());
        let mut window_keys = Vec::with_capacity(self.items.len());
        for (index, item) in self.items.iter().enumerate() {
            let window_key = if item.layout_key.is_empty() {
                to_upper_invariant(&item.parsing_name)
            } else {
                by_layout_key
                    .entry(to_upper_invariant(&item.layout_key))
                    .or_insert(index);
                to_upper_invariant(&item.layout_key)
            };
            window_keys.push(window_key);
        }
        *self.item_lookup_cache.borrow_mut() = Some(DesktopItemLookupCache {
            by_layout_key,
            window_keys,
        });
    }

    /// Legacy `FindItemIndexByKey`.
    #[must_use]
    pub(crate) fn find_item_index_by_key(&self, key: &str) -> Option<usize> {
        if key.is_empty() {
            return None;
        }
        self.ensure_item_lookup_cache();
        let cache = self.item_lookup_cache.borrow();
        let Some(cache) = cache.as_ref() else {
            return None;
        };
        if let Some(&index) = cache.by_layout_key.get(key) {
            return Some(index);
        }
        let normalized = to_upper_invariant(key);
        if normalized.is_empty() {
            return None;
        }
        cache.by_layout_key.get(&normalized).copied()
    }

    /// Legacy `TryFindFreeCell`.
    pub(crate) fn try_find_free_cell(
        &self,
        span: GridSpan,
        used: &HashSet<String>,
        preferred_page_id: &str,
        preferred_start_slot: i32,
    ) -> Option<GridCell> {
        let try_page = |page: &crate::types::GridPage, start_slot: i32| {
            let capacity = (page.columns * page.rows).max(1);
            for slot in start_slot.clamp(0, capacity - 1)..capacity {
                let candidate = GridCell {
                    page_id: page.id.clone(),
                    column: slot / page.rows.max(1),
                    row: slot % page.rows.max(1),
                };
                if crate::app::grid_geometry::grid_area_fits_page(page, &candidate, span)
                    && !are_grid_slots_marked(used, &candidate, span)
                {
                    return Some(candidate);
                }
            }
            None
        };

        let mut page_order = self.build_monitor_render_order();
        if page_order.is_empty() {
            page_order = (0..self.grid_pages.len()).collect();
        }

        if !preferred_page_id.is_empty() {
            if let Some(page) = self
                .grid_pages
                .iter()
                .find(|page| page.id == preferred_page_id)
            {
                if let Some(cell) = try_page(page, preferred_start_slot) {
                    return Some(cell);
                }
            }
        }
        for page_index in &page_order {
            let Some(page) = self.grid_pages.get(*page_index) else {
                continue;
            };
            if !preferred_page_id.is_empty() && page.id == preferred_page_id {
                continue;
            }
            if let Some(cell) = try_page(page, 0) {
                return Some(cell);
            }
        }
        if !preferred_page_id.is_empty() {
            if let Some(page) = self
                .grid_pages
                .iter()
                .find(|page| page.id == preferred_page_id)
            {
                if let Some(cell) = try_page(page, 0) {
                    return Some(cell);
                }
            }
        }
        None
    }

    /// Legacy `FindDockReturnCell`.
    pub(crate) fn find_dock_return_cell(
        &mut self,
        used: &mut HashSet<String>,
        preferred_page_id: &str,
        start_slot: i32,
        span: GridSpan,
    ) -> Option<GridCell> {
        let span = GridSpan {
            columns: span.columns.max(1),
            rows: span.rows.max(1),
        };
        if let Some(cell) = self.try_find_free_cell(span, used, preferred_page_id, start_slot) {
            return Some(cell);
        }
        for page_id in self.saved_page_ids.clone() {
            let Some(columns) = self.saved_page_columns.get(&page_id).copied() else {
                continue;
            };
            let Some(rows) = self.saved_page_rows.get(&page_id).copied() else {
                continue;
            };
            let columns = columns.max(1);
            let rows = rows.max(1);
            for slot in 0..columns * rows {
                let candidate = GridCell {
                    page_id: page_id.clone(),
                    column: slot / rows,
                    row: slot % rows,
                };
                if candidate.column + span.columns <= columns
                    && candidate.row + span.rows <= rows
                    && !are_grid_slots_marked(used, &candidate, span)
                {
                    return Some(candidate);
                }
            }
        }
        if self.grid_pages.is_empty() {
            return None;
        }
        let order = self.build_monitor_render_order();
        let reference = self.grid_pages[order.last().copied().unwrap_or(0)].clone();
        let page_id = self.generate_page_id();
        self.remember_saved_page_id(&page_id);
        self.saved_page_columns
            .insert(page_id.clone(), span.columns.max(reference.columns));
        self.saved_page_rows
            .insert(page_id.clone(), span.rows.max(reference.rows));
        Some(GridCell {
            page_id,
            column: 0,
            row: 0,
        })
    }

    /// Legacy `RestoreDockEntriesToDesktop`.
    pub(crate) fn restore_dock_entries_to_desktop(&mut self) {
        if self.dock_entries.is_empty() {
            return;
        }
        let preferred_page = self
            .get_first_page_grid_page()
            .map(|page| page.id.clone())
            .unwrap_or_default();
        let mut used = HashSet::new();
        let grouped: Vec<bool> = self
            .widgets
            .iter()
            .map(|widget| self.is_grouped_widget(widget))
            .collect();
        for (index, widget) in self.widgets.iter().enumerate() {
            if !grouped[index] && widget.grid_cell.page_id != DOCK_PAGE_ID {
                mark_grid_area(&mut used, &widget.grid_cell, widget.grid_span);
            }
        }
        let dock_keys: HashSet<String> = self
            .dock_entries
            .iter()
            .filter(|entry| {
                entry.entry_type == DockEntryType::DesktopItem && !entry.keep_on_desktop
            })
            .map(|entry| entry.reference.clone())
            .collect();
        for item in &self.items {
            if !item.name.is_empty()
                && item.grid_cell.page_id != DOCK_PAGE_ID
                && !widget_contains_key(&self.widgets, &item.layout_key)
                && !dock_keys.contains(&to_upper_invariant(&item.layout_key))
            {
                mark_grid_area(&mut used, &item.grid_cell, item.grid_span);
            }
        }

        let mut start_slot = 0;
        let entries = std::mem::take(&mut self.dock_entries);
        for entry in &entries {
            if entry.keep_on_desktop {
                continue;
            }
            let span = if matches!(
                entry.entry_type,
                DockEntryType::Collection | DockEntryType::FolderMapping
            ) {
                self.find_widget_index_by_id(&entry.reference)
                    .map(|index| self.widgets[index].grid_span)
                    .unwrap_or_default()
            } else {
                GridSpan::default()
            };
            let Some(cell) =
                self.find_dock_return_cell(&mut used, &preferred_page, start_slot, span)
            else {
                continue;
            };
            mark_grid_area(&mut used, &cell, span);
            start_slot += 1;
            if entry.entry_type == DockEntryType::DesktopItem {
                if let Some(index) = self.find_item_index_by_key(&entry.reference) {
                    self.items[index].grid_cell = cell;
                }
            } else if let Some(index) = self.find_widget_index_by_id(&entry.reference) {
                self.widgets[index].grid_cell = cell;
            }
        }
        self.dock_entries.clear();
    }

    /// Legacy `RegisterShellChangeNotifications`.
    pub(crate) fn register_shell_change_notifications(&mut self) {
        if self.shell_change_registration_id != 0 {
            // SAFETY: deregisters the previous registration.
            let _ = unsafe { SHChangeNotifyDeregister(self.shell_change_registration_id) };
            self.shell_change_registration_id = 0;
        }
        if self.recycle_bin_pidl.get().is_null() {
            // SAFETY: COM call; the returned PIDL is owned here.
            if let Ok(raw) = unsafe { SHGetSpecialFolderLocation(None, CSIDL_BITBUCKET as i32) } {
                if !raw.is_null() {
                    self.recycle_bin_pidl.reset(raw);
                }
            }
        }
        let mut entries = [SHChangeNotifyEntry::default(); 2];
        entries[0].pidl = self.desktop_pidl.get();
        entries[0].fRecursive = false.into();
        let mut entry_count = 1;
        if !self.recycle_bin_pidl.get().is_null() {
            entries[1].pidl = self.recycle_bin_pidl.get();
            entries[1].fRecursive = true.into();
            entry_count = 2;
        }
        let events = SHCNE_CREATE.0
            | SHCNE_DELETE.0
            | SHCNE_MKDIR.0
            | SHCNE_RMDIR.0
            | SHCNE_RENAMEITEM.0
            | SHCNE_RENAMEFOLDER.0
            | SHCNE_UPDATEITEM.0
            | SHCNE_UPDATEDIR.0
            | SHCNE_ATTRIBUTES.0;
        // SAFETY: registers the overlay window for shell change delivery.
        self.shell_change_registration_id = unsafe {
            SHChangeNotifyRegister(
                self.hwnd,
                SHCNRF_SOURCE(
                    SHCNRF_ShellLevel.0 | SHCNRF_InterruptLevel.0 | SHCNRF_NewDelivery.0,
                ),
                events as i32,
                SHELL_CHANGE_MESSAGE,
                entry_count,
                entries.as_ptr(),
            )
        };
    }

    /// Legacy `ReloadItems(bool)`.
    pub(crate) fn reload_items_with_layout(&mut self, reload_layout_from_disk: bool) {
        if self.reloading {
            return;
        }
        self.reloading = true;
        self.begin_icon_load_generation();

        if reload_layout_from_disk {
            self.load_layout_slots();
            // The file has just populated the saved page dimensions. Do not
            // overwrite those restored values with the pre-reload runtime grid.
            self.update_layout_work_area(false);
            if let Some(engine) = self.widget_engine.as_mut() {
                engine.reload_storage();
            }
        }

        self.load_desktop_items();

        // A Shell delete removes the desktop item, but its persisted Dock
        // mapping otherwise survives and still consumes a slot. Only prune
        // references that are confirmed missing on disk.
        let mut retained_entries = Vec::with_capacity(self.dock_entries.len());
        for entry in std::mem::take(&mut self.dock_entries) {
            let keep = if entry.entry_type != DockEntryType::DesktopItem {
                true
            } else if self.is_recycle_bin_dock_entry(&entry) {
                self.find_item_index_by_key(&entry.reference).is_some()
            } else {
                let path = entry.reference.as_str();
                let bytes = path.as_bytes();
                let drive_absolute = bytes.len() >= 3
                    && bytes[0].is_ascii_alphabetic()
                    && bytes[1] == b':'
                    && (bytes[2] == b'\\' || bytes[2] == b'/');
                let unc_absolute = path.starts_with("\\\\");
                if !drive_absolute && !unc_absolute {
                    true
                } else {
                    match std::fs::metadata(Path::new(path)) {
                        Ok(_) => true,
                        Err(error) => !matches!(
                            error.kind(),
                            std::io::ErrorKind::NotFound
                                | std::io::ErrorKind::InvalidFilename
                                | std::io::ErrorKind::NotADirectory
                        ),
                    }
                }
            };
            if keep {
                retained_entries.push(entry);
            }
        }
        self.dock_entries = retained_entries;
        self.normalize_dock_recycle_bin_position();

        if !self.general_settings.dock_enabled && !self.dock_entries.is_empty() {
            self.restore_dock_entries_to_desktop();
        }
        self.apply_auto_collect_file_category_widgets();

        // Mark cells used by standalone widgets.
        let mut used = HashSet::new();
        let grouped: Vec<bool> = self
            .widgets
            .iter()
            .map(|widget| self.is_grouped_widget(widget))
            .collect();
        for (index, widget) in self.widgets.iter().enumerate() {
            if !grouped[index] {
                mark_grid_area(&mut used, &widget.grid_cell, widget.grid_span);
            }
        }

        // Keep items with valid existing positions; flag unslotted items.
        let mut placed_keys: HashSet<String> = HashSet::new();
        let widget_owned: HashSet<String> = {
            let mut keys = HashSet::new();
            for widget in &self.widgets {
                for key in &widget.item_keys {
                    keys.insert(to_upper_invariant(key));
                }
            }
            for entry in &self.dock_entries {
                if entry.entry_type == DockEntryType::DesktopItem && !entry.keep_on_desktop {
                    keys.insert(to_upper_invariant(&entry.reference));
                }
            }
            keys
        };
        let pages_snapshot: Vec<(String, i32, i32)> = self
            .grid_pages
            .iter()
            .map(|page| (page.id.clone(), page.columns, page.rows))
            .collect();
        for item in &mut self.items {
            if item.name.is_empty() {
                continue;
            }
            if widget_owned.contains(&to_upper_invariant(&item.layout_key)) {
                continue;
            }

            let page = pages_snapshot
                .iter()
                .find(|page| page.0 == item.grid_cell.page_id);
            if page.is_none() {
                let page_id = item.grid_cell.page_id.clone();
                if !page_id.is_empty()
                    && self.saved_page_columns.contains_key(&page_id)
                    && self.saved_page_rows.contains_key(&page_id)
                {
                    let columns = self.saved_page_columns[&page_id];
                    let rows = self.saved_page_rows[&page_id];
                    if item.grid_cell.column >= 0
                        && item.grid_cell.row >= 0
                        && item.grid_cell.column + item.grid_span.columns <= columns
                        && item.grid_cell.row + item.grid_span.rows <= rows
                        && !are_grid_slots_marked(&used, &item.grid_cell, item.grid_span)
                        && !placed_keys.contains(&item.layout_key)
                    {
                        mark_grid_area(&mut used, &item.grid_cell, item.grid_span);
                        placed_keys.insert(item.layout_key.clone());
                    }
                }
                continue;
            }

            let (_, columns, rows) = page.unwrap();
            let valid_slot = item.grid_cell.column + item.grid_span.columns <= *columns
                && item.grid_cell.row + item.grid_span.rows <= *rows
                && !are_grid_slots_marked(&used, &item.grid_cell, item.grid_span)
                && !placed_keys.contains(&item.layout_key);
            if valid_slot {
                mark_grid_area(&mut used, &item.grid_cell, item.grid_span);
                placed_keys.insert(item.layout_key.clone());
            } else {
                item.grid_cell = GridCell::default();
                item.grid_span = GridSpan::default();
            }
        }

        // Assign free cells to unslotted items.
        let mut unslotted: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                !item.name.is_empty()
                    && !widget_owned.contains(&to_upper_invariant(&item.layout_key))
                    && item.grid_cell.page_id.is_empty()
            })
            .map(|(index, _)| index)
            .collect();
        unslotted.sort_by(|&a, &b| {
            let a_desktop = !self.items[a].desktop_icon_clsid.is_empty();
            let b_desktop = !self.items[b].desktop_icon_clsid.is_empty();
            if a_desktop != b_desktop {
                return b_desktop.cmp(&a_desktop);
            }
            to_upper_invariant(&self.items[a].name).cmp(&to_upper_invariant(&self.items[b].name))
        });

        let mut overflow_slots: std::collections::HashMap<String, i32> =
            std::collections::HashMap::new();
        let visible_page_ids: HashSet<String> = self
            .grid_pages
            .iter()
            .map(|page| page.id.clone())
            .collect();
        for index in unslotted {
            let span = self.items[index].grid_span;
            let span = GridSpan {
                columns: span.columns.max(1),
                rows: span.rows.max(1),
            };
            if let Some(cell) = self.try_find_free_cell(span, &used, "", 0) {
                self.items[index].grid_cell = cell.clone();
                mark_grid_area(&mut used, &cell, span);
                continue;
            }

            // Search all saved pages that aren't currently visible.
            let mut placed_in_saved_page = false;
            for page_id in self.saved_page_ids.clone() {
                if visible_page_ids.contains(&page_id) {
                    continue;
                }
                let Some(columns) = self.saved_page_columns.get(&page_id).copied() else {
                    continue;
                };
                let Some(rows) = self.saved_page_rows.get(&page_id).copied() else {
                    continue;
                };
                let capacity = (columns * rows).max(1);
                for slot in 0..capacity {
                    let candidate = GridCell {
                        page_id: page_id.clone(),
                        column: slot / rows.max(1),
                        row: slot % rows.max(1),
                    };
                    if candidate.column + span.columns <= columns
                        && candidate.row + span.rows <= rows
                        && !are_grid_slots_marked(&used, &candidate, span)
                    {
                        self.items[index].grid_cell = candidate.clone();
                        mark_grid_area(&mut used, &candidate, span);
                        placed_in_saved_page = true;
                        break;
                    }
                }
                if placed_in_saved_page {
                    break;
                }
            }
            if placed_in_saved_page {
                continue;
            }

            // Try previously-created overflow pages.
            let mut placed_in_new_page = false;
            let overflow_ids: Vec<String> = overflow_slots.keys().cloned().collect();
            for page_id in overflow_ids {
                let columns = self
                    .saved_page_columns
                    .get(&page_id)
                    .copied()
                    .unwrap_or(1);
                let rows = self.saved_page_rows.get(&page_id).copied().unwrap_or(1);
                let capacity = (columns * rows).max(1);
                let next_slot = overflow_slots.get(&page_id).copied().unwrap_or(0);
                for slot in next_slot..capacity {
                    let candidate = GridCell {
                        page_id: page_id.clone(),
                        column: slot / rows.max(1),
                        row: slot % rows.max(1),
                    };
                    if candidate.column + span.columns <= columns
                        && candidate.row + span.rows <= rows
                        && !are_grid_slots_marked(&used, &candidate, span)
                    {
                        self.items[index].grid_cell = candidate.clone();
                        mark_grid_area(&mut used, &candidate, span);
                        overflow_slots.insert(page_id.clone(), slot + 1);
                        placed_in_new_page = true;
                        break;
                    }
                }
                if placed_in_new_page {
                    break;
                }
            }
            if placed_in_new_page {
                continue;
            }

            // No space anywhere — create a new virtual page on the last monitor.
            if !self.grid_pages.is_empty() {
                let monitor_order = self.build_monitor_render_order();
                let last_page = self.grid_pages[monitor_order.last().copied().unwrap_or(0)].clone();
                let new_page_id = self.generate_page_id();
                self.remember_saved_page_id(&new_page_id);
                self.saved_page_columns
                    .insert(new_page_id.clone(), last_page.columns);
                self.saved_page_rows
                    .insert(new_page_id.clone(), last_page.rows);
                let cell = GridCell {
                    page_id: new_page_id.clone(),
                    column: 0,
                    row: 0,
                };
                self.items[index].grid_cell = cell.clone();
                mark_grid_area(&mut used, &cell, span);
                overflow_slots.insert(new_page_id, 1);
            }
        }

        self.apply_page_mapping();
        self.layout_items();

        // Prune desktop-backed widget item keys that no longer exist.
        let all_keys: HashSet<String> = self
            .items
            .iter()
            .filter(|item| !item.layout_key.is_empty())
            .map(|item| to_upper_invariant(&item.layout_key))
            .collect();
        for widget in &mut self.widgets {
            if widget.widget_type == crate::types::DesktopWidgetType::FolderMapping {
                continue;
            }
            widget
                .item_keys
                .retain(|key| all_keys.contains(&to_upper_invariant(key)));
        }

        self.save_layout_slots();
        self.reloading = false;
        if let Some(engine) = self.widget_engine.as_mut() {
            engine.notify_desktop_changed("reload");
        }
        if !self.hwnd.0.is_null() {
            // SAFETY: invalidates the overlay for repaint.
            let _ = unsafe {
                windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true)
            };
        }
        write_diagnostic_log_entry("ReloadItems done", DiagnosticLogLevel::Info);
    }

    /// Legacy `ReloadItems()` without a layout reload.
    pub(crate) fn reload_items(&mut self) {
        self.reload_items_with_layout(false);
    }
}

fn widget_contains_key(widgets: &[crate::types::DesktopWidget], key: &str) -> bool {
    let normalized = to_upper_invariant(key);
    widgets.iter().any(|widget| {
        widget
            .item_keys
            .iter()
            .any(|candidate| to_upper_invariant(candidate) == normalized)
    })
}

/// Keeps the `ITEMIDLIST` import used by the shell registration types.
const _: Option<*mut ITEMIDLIST> = None;

// ── Recycle-bin state tracking ─────────────────────────────────────────

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::Arc;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, HANDLE, HWND, ERROR_INSUFFICIENT_BUFFER, INVALID_HANDLE_VALUE,
    WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FindClose, FindFirstFileW, GetDriveTypeW, GetFileAttributesW, ReadDirectoryChangesW,
    FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenProcessToken, SetEvent, WaitForMultipleObjects,
};
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, PostMessageW};

/// Legacy `RecycleBinPollState`.
#[derive(Default)]
pub struct RecycleBinPollState {
    pub query_in_flight: AtomicBool,
    pub has_items: AtomicI32,
    pub last_query_duration_ms: AtomicU32,
}

impl RecycleBinPollState {
    /// Creates the unknown (`-1`) state.
    #[must_use]
    pub fn new() -> Self {
        Self {
            query_in_flight: AtomicBool::new(false),
            has_items: AtomicI32::new(-1),
            last_query_duration_ms: AtomicU32::new(0),
        }
    }
}

fn wide_terminated(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Formats a SID from its raw memory layout (`S-1-5-21-...`).
fn format_sid_string(sid: *const c_void) -> String {
    if sid.is_null() {
        return String::new();
    }
    // SAFETY: the caller passes the SID from `TOKEN_USER`.
    unsafe {
        let raw = sid as *const u8;
        let revision = *raw;
        let count = *raw.add(1);
        let mut authority: u64 = 0;
        for index in 0..6 {
            authority = (authority << 8) | u64::from(*raw.add(2 + index));
        }
        let mut text = format!("S-{revision}-{authority}");
        let sub_authority = raw.add(8);
        for index in 0..usize::from(count) {
            let value = u32::from_le_bytes([
                *sub_authority.add(index * 4),
                *sub_authority.add(index * 4 + 1),
                *sub_authority.add(index * 4 + 2),
                *sub_authority.add(index * 4 + 3),
            ]);
            text.push('-');
            text.push_str(&value.to_string());
        }
        text
    }
}

/// Current user SID string; empty when the token query fails.
fn current_user_sid_string() -> String {
    let mut token = HANDLE::default();
    // SAFETY: plain token query.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return String::new();
    }
    let mut size = 0u32;
    // SAFETY: first call queries the required buffer size.
    unsafe {
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut size);
    }
    // SAFETY: reads the last-error value set by the size query.
    if unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER || size == 0 {
        // SAFETY: the token handle is owned here.
        let _ = unsafe { CloseHandle(token) };
        return String::new();
    }
    let mut buffer = vec![0u8; size as usize];
    let mut result = String::new();
    // SAFETY: the buffer is sized from the previous query.
    if unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size,
            &mut size,
        )
    }
    .is_ok()
    {
        // SAFETY: `TOKEN_USER` starts at the buffer base.
        let user = unsafe { &*(buffer.as_ptr() as *const TOKEN_USER) };
        result = format_sid_string(user.User.Sid.0.cast_const());
    }
    // SAFETY: the token handle is owned here.
    let _ = unsafe { CloseHandle(token) };
    result
}

/// Current user's recycle-bin directories on every fixed drive.
fn enumerate_recycle_bin_directories() -> Vec<String> {
    let mut directories = Vec::new();
    let sid_string = current_user_sid_string();
    if sid_string.is_empty() {
        return directories;
    }
    for drive in b'A'..=b'Z' {
        let root = format!("{}:\\", drive as char);
        let root_wide = wide_terminated(&root);
        // SAFETY: plain drive-type query.
        if unsafe { GetDriveTypeW(PCWSTR(root_wide.as_ptr())) } != 3 {
            // DRIVE_FIXED
            continue;
        }
        let directory = format!("{root}$Recycle.Bin\\{sid_string}");
        let directory_wide = wide_terminated(&directory);
        // SAFETY: plain attribute query.
        let attributes = unsafe { GetFileAttributesW(PCWSTR(directory_wide.as_ptr())) };
        if attributes != u32::MAX && attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
            directories.push(directory);
        }
    }
    directories
}

/// Lightweight "recycle bin has any `$R` payload" probe.
fn recycle_bin_contains_items() -> bool {
    for directory in enumerate_recycle_bin_directories() {
        let pattern = wide_terminated(&format!("{directory}\\$R*"));
        let mut find_data = windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW::default();
        // SAFETY: the pattern is NUL-terminated and the buffer is writable.
        let find = unsafe { FindFirstFileW(PCWSTR(pattern.as_ptr()), &mut find_data) };
        if let Ok(find) = find {
            // SAFETY: balances `FindFirstFileW`.
            let _ = unsafe { FindClose(find) };
            return true;
        }
    }
    false
}

/// Legacy `CheckRecycleBinStatus` worker: queries off-thread and posts the
/// shell-change message when the empty/full state flips.
fn check_recycle_bin_status(
    poll_state: &Arc<RecycleBinPollState>,
    target: isize,
    shell_change_message: u32,
) {
    if poll_state.query_in_flight.swap(true, Ordering::SeqCst) {
        return;
    }
    let state = Arc::clone(poll_state);
    std::thread::spawn(move || {
        // SAFETY: plain tick counter queries.
        let started = unsafe { GetTickCount64() };
        let has_items = recycle_bin_contains_items();
        // SAFETY: plain tick counter query.
        let elapsed = unsafe { GetTickCount64() } - started;
        state
            .last_query_duration_ms
            .store(elapsed as u32, Ordering::SeqCst);
        let current = i32::from(has_items);
        let previous = state.has_items.swap(current, Ordering::SeqCst);
        // SAFETY: the target window handle is only probed.
        if previous >= 0
            && previous != current
            && target != 0
            && unsafe { IsWindow(Some(HWND(target as *mut c_void))) }.as_bool()
        {
            // SAFETY: plain notification post to the overlay window.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(target as *mut c_void)),
                    shell_change_message,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(0),
                )
            };
        }
        state.query_in_flight.store(false, Ordering::SeqCst);
    });
}

struct WatchEntry {
    directory: HANDLE,
    event: HANDLE,
    overlapped: OVERLAPPED,
    buffer: Vec<u64>,
}

struct WatcherContext {
    stop_event: isize,
    poll_state: Arc<RecycleBinPollState>,
    target: isize,
    shell_change_message: u32,
}

fn recycle_bin_watcher_body(context: WatcherContext) {
    let stop_event = HANDLE(context.stop_event as *mut c_void);
    let directories = enumerate_recycle_bin_directories();
    if directories.is_empty() || stop_event.is_invalid() {
        return;
    }
    let filter = FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_SIZE
        | FILE_NOTIFY_CHANGE_LAST_WRITE;

    let mut watches: Vec<WatchEntry> = Vec::new();
    for directory in directories {
        let wide = wide_terminated(&directory);
        // SAFETY: opens the recycle-bin directory for change notifications.
        let Ok(directory_handle) = (unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                None,
            )
        }) else {
            continue;
        };
        // SAFETY: plain manual-reset event creation.
        let Ok(event) = (unsafe { CreateEventW(None, true, false, None) }) else {
            // SAFETY: the directory handle is owned here.
            let _ = unsafe { CloseHandle(directory_handle) };
            continue;
        };
        let mut overlapped = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        let mut buffer: Vec<u64> = vec![0; 64 * 1024 / std::mem::size_of::<u64>()];
        // SAFETY: the buffer and overlapped structure live through the wait.
        if unsafe {
            ReadDirectoryChangesW(
                directory_handle,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * std::mem::size_of::<u64>()) as u32,
                true,
                filter,
                None,
                Some(&mut overlapped),
                None,
            )
        }
        .is_err()
        {
            // SAFETY: both handles are owned here.
            unsafe {
                let _ = CloseHandle(event);
                let _ = CloseHandle(directory_handle);
            }
            continue;
        }
        watches.push(WatchEntry {
            directory: directory_handle,
            event,
            overlapped,
            buffer,
        });
    }
    if watches.is_empty() {
        return;
    }

    let mut last_trigger_tick: u64 = 0;
    loop {
        let mut wait_handles: Vec<HANDLE> = Vec::with_capacity(watches.len() + 1);
        wait_handles.push(stop_event);
        for watch in &watches {
            wait_handles.push(watch.event);
        }
        // SAFETY: every handle is live for the wait.
        let wait_result = unsafe { WaitForMultipleObjects(&wait_handles, false, 0xFFFF_FFFF) };
        if wait_result == WAIT_FAILED || wait_result == WAIT_TIMEOUT {
            break;
        }
        let index = wait_result.0.wrapping_sub(WAIT_OBJECT_0.0);
        if index == 0 {
            break; // stop event
        }
        let watch_index = (index - 1) as usize;
        let Some(watch) = watches.get_mut(watch_index) else {
            break;
        };
        let mut bytes_returned = 0u32;
        // SAFETY: the overlapped structure belongs to this watch.
        if unsafe {
            GetOverlappedResult(watch.directory, &watch.overlapped, &mut bytes_returned, false)
        }
        .is_ok()
        {
            // Coalesce bursts within 500 ms to avoid query storms.
            // SAFETY: plain tick counter query.
            let now = unsafe { GetTickCount64() };
            if now - last_trigger_tick >= 500 {
                last_trigger_tick = now;
                check_recycle_bin_status(
                    &context.poll_state,
                    context.target,
                    context.shell_change_message,
                );
            }
        }
        // SAFETY: the event handle is live.
        let _ = unsafe { SetEvent(watch.event) };
        // SAFETY: the event is reset here; restart the async read.
        unsafe {
            let _ = windows::Win32::System::Threading::ResetEvent(watch.event);
        }
        if unsafe {
            ReadDirectoryChangesW(
                watch.directory,
                watch.buffer.as_mut_ptr().cast(),
                (watch.buffer.len() * std::mem::size_of::<u64>()) as u32,
                true,
                filter,
                None,
                Some(&mut watch.overlapped),
                None,
            )
        }
        .is_err()
        {
            break;
        }
    }
    for watch in watches {
        // SAFETY: the handles are owned by this watch list.
        unsafe {
            let _ = CloseHandle(watch.event);
            let _ = CloseHandle(watch.directory);
        }
    }
}

impl DesktopApp {
    /// Legacy `CheckRecycleBinStatus`.
    pub(crate) fn check_recycle_bin_status(&mut self) {
        check_recycle_bin_status(
            &self.recycle_bin_poll_state,
            self.hwnd.0 as isize,
            SHELL_CHANGE_MESSAGE,
        );
    }

    /// Legacy `StartRecycleBinWatcher`.
    pub(crate) fn start_recycle_bin_watcher(&mut self) {
        if self.recycle_bin_watcher_active {
            return;
        }
        self.stop_recycle_bin_watcher();
        if self.recycle_bin_watcher_stop_event.is_invalid() {
            // SAFETY: plain manual-reset stop event creation.
            let Ok(event) = (unsafe { CreateEventW(None, true, false, None) }) else {
                return;
            };
            self.recycle_bin_watcher_stop_event = event;
        }
        self.recycle_bin_watcher_active = true;
        let context = WatcherContext {
            stop_event: self.recycle_bin_watcher_stop_event.0 as isize,
            poll_state: Arc::clone(&self.recycle_bin_poll_state),
            target: self.hwnd.0 as isize,
            shell_change_message: SHELL_CHANGE_MESSAGE,
        };
        self.recycle_bin_watcher_thread = Some(std::thread::spawn(move || {
            recycle_bin_watcher_body(context);
        }));
    }

    /// Legacy `StopRecycleBinWatcher`.
    pub(crate) fn stop_recycle_bin_watcher(&mut self) {
        if !self.recycle_bin_watcher_stop_event.is_invalid() {
            // SAFETY: signals the watcher and waits for its loop to exit.
            unsafe {
                let _ = SetEvent(self.recycle_bin_watcher_stop_event);
            }
            if let Some(thread) = self.recycle_bin_watcher_thread.take() {
                // The watcher wakes on the stop event immediately; join keeps
                // the handle ownership simple and mirrors the 2 s wait guard.
                let _ = thread.join();
            }
            // SAFETY: the stop event is owned here once the loop exited.
            unsafe {
                let _ = CloseHandle(self.recycle_bin_watcher_stop_event);
            }
            self.recycle_bin_watcher_stop_event = HANDLE::default();
        } else if let Some(thread) = self.recycle_bin_watcher_thread.take() {
            let _ = thread.join();
        }
        self.recycle_bin_watcher_active = false;
    }
}

/// Keeps the wait constants and 2 s guard semantics referenced.
const _: (windows::Win32::Foundation::WAIT_EVENT, u32, HANDLE) =
    (WAIT_OBJECT_0, 2000, INVALID_HANDLE_VALUE);
