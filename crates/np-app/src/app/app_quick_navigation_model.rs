//! Port of the legacy `src/app/app_quick_navigation_model.cpp`.

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{CompareFileTime, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Shell::{
    ILCombine, ILFree, IShellFolder, SHBindToObject, SHCONTF_NONFOLDERS, SHFILEINFOW,
    SHGetFileInfoW, SHParseDisplayName, SHGFI_DISPLAYNAME, SHGFI_FLAGS, SHGFI_PIDL,
    SHGFI_SMALLICON, SHGFI_SYSICONINDEX, SHGDN_FORPARSING,
    SHGDN_NORMAL,
};
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, PeekMessageW, PostMessageW, MSG, PM_REMOVE};

use crate::app::desktop_app::{
    DesktopApp, QuickNavigationAppEntry, QuickNavigationAppIndexPost, QuickNavigationContentModel,
    QuickNavigationEntry, QuickNavigationEntryKind, QuickNavigationSection,
};
use crate::app::quick_navigation_helpers::QUICK_NAVIGATION_APP_RESULT_LIMIT;
use crate::constants::QUICK_NAVIGATION_APPS_INDEXED_MESSAGE;
use crate::everything_search::EverythingSearchResult;
use crate::navigation_settings::QuickNavigationDesktopViewMode;
use crate::quick_navigation_rules;
use crate::search_match::{name_matches_query, name_search_match_rank};
use crate::types::{DockEntryType, Pidl};
use crate::utils::{str_ret_to_string, to_upper_invariant};

fn file_name_from_path(path: &str) -> String {
    match path.rfind(['\\', '/']) {
        Some(position) => path[position + 1..].to_owned(),
        None => path.to_owned(),
    }
}

fn wide_field(value: &[u16]) -> String {
    let length = value.iter().position(|unit| *unit == 0).unwrap_or(value.len());
    String::from_utf16_lossy(&value[..length])
}

fn path_extension_upper(path: &str) -> String {
    let last_separator = path.rfind(['\\', '/']);
    let search_start = last_separator.map_or(0, |position| position + 1);
    let Some(dot) = path[search_start..].rfind('.') else {
        return String::new();
    };
    path[search_start + dot..].to_uppercase()
}

impl DesktopApp {
    /// Legacy `SearchEverythingCached`.
    pub(crate) fn search_everything_cached(
        &mut self,
        query: &str,
        max_results: u32,
    ) -> Vec<EverythingSearchResult> {
        if query.is_empty() || max_results == 0 {
            return Vec::new();
        }
        // SAFETY: reads the system tick counter.
        let now = unsafe { GetTickCount() };
        let cache_fresh = self.everything_search_cache_query == query
            && self.everything_search_cache_max_results >= max_results
            && now.wrapping_sub(self.everything_search_cache_tick) < 2000;
        if cache_fresh {
            let count = self
                .everything_search_cache_results
                .len()
                .min(max_results as usize);
            return self.everything_search_cache_results[..count].to_vec();
        }

        self.everything_search_cache_query = query.to_owned();
        self.everything_search_cache_max_results = max_results;
        self.everything_search_cache_tick = now;
        self.everything_search_cache_results =
            self.everything_search.search(query, max_results);
        self.everything_search_available = self.everything_search.last_error() != 2;
        let normalized_query = to_upper_invariant(query);
        let items = &mut self.everything_search_cache_results;
        items.sort_by(|a, b| {
            let a_name = if a.name.is_empty() {
                file_name_from_path(&a.path)
            } else {
                a.name.clone()
            };
            let b_name = if b.name.is_empty() {
                file_name_from_path(&b.path)
            } else {
                b.name.clone()
            };
            let a_rank = name_search_match_rank(&a_name, &normalized_query);
            let b_rank = name_search_match_rank(&b_name, &normalized_query);
            if a_rank != b_rank {
                return a_rank.cmp(&b_rank);
            }
            let a_name_key = to_upper_invariant(&a_name);
            let b_name_key = to_upper_invariant(&b_name);
            if a_name_key != b_name_key {
                return a_name_key.cmp(&b_name_key);
            }
            // SAFETY: both FILETIME values are valid.
            let time_cmp = unsafe { CompareFileTime(&a.date_modified, &b.date_modified) };
            if time_cmp != 0 {
                return (-time_cmp).cmp(&0);
            }
            to_upper_invariant(&a.path).cmp(&to_upper_invariant(&b.path))
        });
        self.everything_search_cache_results.clone()
    }

    /// Legacy `BuildQuickNavigationAppIndex`.
    pub(crate) fn build_quick_navigation_app_index(
        owner_hwnd: HWND,
        system_image_list_small: &mut isize,
    ) -> Vec<QuickNavigationAppEntry> {
        let mut entries = Vec::new();
        *system_image_list_small = 0;
        let apps_path: Vec<u16> = "shell:AppsFolder"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut apps_pidl: *mut windows::Win32::UI::Shell::Common::ITEMIDLIST =
            std::ptr::null_mut();
        // SAFETY: the path is NUL-terminated and the output pointer is valid.
        if unsafe {
            SHParseDisplayName(PCWSTR(apps_path.as_ptr()), None, &mut apps_pidl, 0, None)
        }
        .is_err()
            || apps_pidl.is_null()
        {
            return entries;
        }
        let apps_pidl_owned = Pidl::new(apps_pidl);
        // SAFETY: binding to the parsed folder PIDL; the shell returns a valid
        // folder object for `shell:AppsFolder`.
        let apps_folder: Result<IShellFolder, _> = unsafe {
            SHBindToObject(
                None::<&IShellFolder>,
                apps_pidl_owned.get().cast_const(),
                None::<&windows::Win32::System::Com::IBindCtx>,
            )
        };
        let Ok(apps_folder) = apps_folder else {
            return entries;
        };

        let enum_owner = if unsafe { IsWindow(Some(owner_hwnd)) }.as_bool() {
            owner_hwnd
        } else {
            HWND::default()
        };
        let mut enumerator: Option<windows::Win32::UI::Shell::IEnumIDList> = None;
        // SAFETY: COM enumeration of the AppsFolder.
        if unsafe {
            apps_folder.EnumObjects(
                enum_owner,
                SHCONTF_NONFOLDERS.0 as u32,
                &mut enumerator,
            )
        }
        .is_err()
            || enumerator.is_none()
        {
            return entries;
        }
        let enumerator = enumerator.unwrap();

        let mut seen: HashSet<String> = HashSet::new();
        loop {
            let mut child_slot: [*mut windows::Win32::UI::Shell::Common::ITEMIDLIST; 1] =
                [std::ptr::null_mut()];
            let mut fetched = 0u32;
            // SAFETY: one-element output slot.
            let next = unsafe { enumerator.Next(&mut child_slot, Some(&mut fetched)) };
            if next.is_err() || child_slot[0].is_null() {
                break;
            }
            let child = child_slot[0];
            // SAFETY: combines the root PIDL with the enumerated child.
            let absolute = unsafe {
                ILCombine(
                    Some(apps_pidl_owned.get().cast_const()),
                    Some(child.cast_const()),
                )
            };
            if absolute.is_null() {
                unsafe { ILFree(Some(child.cast_const())) };
                continue;
            }

            let mut info = SHFILEINFOW::default();
            // SAFETY: PIDL file info query with a writable output struct.
            let image_list = unsafe {
                SHGetFileInfoW(
                    PCWSTR(absolute as *const u16),
                    FILE_ATTRIBUTE_NORMAL,
                    Some(&mut info),
                    std::mem::size_of::<SHFILEINFOW>() as u32,
                    SHGFI_FLAGS(
                        SHGFI_PIDL.0
                            | SHGFI_SYSICONINDEX.0
                            | SHGFI_SMALLICON.0
                            | SHGFI_DISPLAYNAME.0,
                    ),
                )
            };
            if image_list != 0 {
                *system_image_list_small = image_list as isize;
            }

            let display_name = wide_field(&info.szDisplayName);
            let name = if !display_name.is_empty() {
                display_name
            } else {
                // SAFETY: child PIDL belongs to apps_folder.
                str_ret_to_string(&apps_folder, child.cast_const(), SHGDN_NORMAL)
            };
            // SAFETY: child PIDL belongs to apps_folder.
            let parsing_name = str_ret_to_string(&apps_folder, child.cast_const(), SHGDN_FORPARSING);
            let key = to_upper_invariant(if parsing_name.is_empty() {
                &name
            } else {
                &parsing_name
            });
            if name.is_empty() || key.is_empty() || seen.contains(&key) {
                unsafe {
                    ILFree(Some(absolute.cast_const()));
                    ILFree(Some(child.cast_const()));
                }
                continue;
            }
            seen.insert(key);

            entries.push(QuickNavigationAppEntry {
                name,
                parsing_name,
                absolute_pidl: Pidl::new(absolute),
                system_icon_index: if image_list != 0 { info.iIcon } else { -1 },
            });

            unsafe { ILFree(Some(child.cast_const())) };
        }

        entries.sort_by(|a, b| {
            to_upper_invariant(&a.name).cmp(&to_upper_invariant(&b.name))
        });
        entries
    }

    /// Legacy `StartQuickNavigationAppIndexing`.
    pub(crate) fn start_quick_navigation_app_indexing(&mut self) {
        if self.quick_navigation_apps_indexed {
            return;
        }
        if self
            .quick_navigation_app_indexing
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        if let Some(thread) = self.quick_navigation_app_index_thread.take() {
            let _ = thread.join();
        }
        let target_hwnd = self.hwnd;
        if target_hwnd.0.is_null() || !unsafe { IsWindow(Some(target_hwnd)) }.as_bool() {
            self.quick_navigation_app_indexing.store(false, Ordering::SeqCst);
            return;
        }
        self.quick_navigation_app_index_serial = self.quick_navigation_app_index_serial.wrapping_add(1);
        let serial = self.quick_navigation_app_index_serial;
        let indexing = self.quick_navigation_app_indexing.clone();
        let target_raw = target_hwnd.0 as isize;
        let handle = std::thread::spawn(move || {
            let mut system_image_list_small: isize = 0;
            let mut entries = Vec::new();
            // SAFETY: COM initialization on the worker thread is balanced below.
            let co_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if co_hr.is_ok() {
                let target = HWND(target_raw as *mut core::ffi::c_void);
                entries = DesktopApp::build_quick_navigation_app_index(
                    target,
                    &mut system_image_list_small,
                );
                // SAFETY: balances CoInitializeEx.
                unsafe { CoUninitialize() };
            }
            let post = Box::new(QuickNavigationAppIndexPost {
                serial,
                entries,
                system_image_list_small,
            });
            let post_ptr = Box::into_raw(post) as isize;
            // SAFETY: `target_hwnd` may have been destroyed; PostMessageW fails
            // cleanly then and we reclaim the box.
            let posted = unsafe {
                PostMessageW(
                    Some(HWND(target_raw as *mut core::ffi::c_void)),
                    QUICK_NAVIGATION_APPS_INDEXED_MESSAGE,
                    WPARAM(0),
                    LPARAM(post_ptr),
                )
            }
            .is_ok();
            if !posted {
                // SAFETY: the box was not handed to another thread.
                unsafe { drop(Box::from_raw(post_ptr as *mut QuickNavigationAppIndexPost)) };
                indexing.store(false, Ordering::SeqCst);
            }
        });
        self.quick_navigation_app_index_thread = Some(handle);
    }

    /// Legacy `StopQuickNavigationAppIndexing`.
    pub(crate) fn stop_quick_navigation_app_indexing(&mut self) {
        self.quick_navigation_app_index_serial = self.quick_navigation_app_index_serial.wrapping_add(1);
        if let Some(thread) = self.quick_navigation_app_index_thread.take() {
            if thread.thread().id() != std::thread::current().id() {
                let _ = thread.join();
            }
        }
        self.quick_navigation_app_indexing.store(false, Ordering::SeqCst);
        if self.hwnd.0.is_null() {
            return;
        }
        let mut message = MSG::default();
        loop {
            // SAFETY: drains only the indexing completion message for this window.
            let has_message = unsafe {
                PeekMessageW(
                    &mut message,
                    Some(self.hwnd),
                    QUICK_NAVIGATION_APPS_INDEXED_MESSAGE,
                    QUICK_NAVIGATION_APPS_INDEXED_MESSAGE,
                    PM_REMOVE,
                )
            }
            .as_bool();
            if !has_message {
                break;
            }
            if message.lParam.0 != 0 {
                // SAFETY: the message carries an owned `QuickNavigationAppIndexPost`.
                unsafe {
                    drop(Box::from_raw(
                        message.lParam.0 as *mut QuickNavigationAppIndexPost,
                    ));
                }
            }
        }
    }

    /// Legacy `OnQuickNavigationAppsIndexed`.
    pub(crate) fn on_quick_navigation_apps_indexed(&mut self, _wparam: WPARAM, lparam: LPARAM) {
        let result = if lparam.0 == 0 {
            None
        } else {
            // SAFETY: the posted message carries an owned box.
            Some(unsafe { Box::from_raw(lparam.0 as *mut QuickNavigationAppIndexPost) })
        };
        if let Some(thread) = self.quick_navigation_app_index_thread.take() {
            if thread.thread().id() != std::thread::current().id() {
                let _ = thread.join();
            }
        }
        self.quick_navigation_app_indexing.store(false, Ordering::SeqCst);
        let Some(result) = result else {
            return;
        };
        if result.serial != self.quick_navigation_app_index_serial {
            return;
        }
        self.quick_navigation_app_entries = result.entries;
        if result.system_image_list_small != 0 {
            self.quick_navigation_system_image_list_small = result.system_image_list_small;
        }
        self.quick_navigation_apps_indexed = true;
        self.quick_navigation_apps_expanded = false;
        // Legacy notifies the Lua widget engine (`NotifyDesktopChanged("applications")`);
        // the Lua runtime port lands with the Lua suite.
        if !self.get_quick_navigation_effective_search_text().is_empty() {
            self.refresh_quick_navigation_app_results();
            let max_scroll = self.get_quick_navigation_max_scroll_offset(self.quick_navigation_rect);
            self.quick_navigation_scroll_offset =
                self.quick_navigation_scroll_offset.clamp(0, max_scroll);
            if self.quick_navigation_open {
                self.invalidate_quick_navigation_window(false);
            }
        }
    }

    /// Legacy `RefreshQuickNavigationAppResults`.
    pub(crate) fn refresh_quick_navigation_app_results(&mut self) {
        self.quick_navigation_app_result_indices.clear();
        let query = self.get_quick_navigation_effective_search_text();
        if query.is_empty() {
            return;
        }
        self.start_quick_navigation_app_indexing();
        if !self.quick_navigation_apps_indexed {
            return;
        }
        for (i, entry) in self.quick_navigation_app_entries.iter().enumerate() {
            if !name_matches_query(&entry.name, &query) {
                continue;
            }
            self.quick_navigation_app_result_indices.push(i);
        }
        let entries = &self.quick_navigation_app_entries;
        let mut indices = std::mem::take(&mut self.quick_navigation_app_result_indices);
        indices.sort_by(|a, b| {
            name_search_match_rank(&entries[*a].name, &query)
                .cmp(&name_search_match_rank(&entries[*b].name, &query))
        });
        if indices.len() > QUICK_NAVIGATION_APP_RESULT_LIMIT {
            indices.truncate(QUICK_NAVIGATION_APP_RESULT_LIMIT);
        }
        self.quick_navigation_app_result_indices = indices;
    }

    /// Legacy `FindQuickNavigationEverythingAppEntry`.
    #[must_use]
    pub(crate) fn find_quick_navigation_everything_app_entry(&self) -> Option<usize> {
        if !self.quick_navigation_apps_indexed {
            return None;
        }
        let mut best_entry = None;
        let mut best_rank = i32::MAX;
        for (index, entry) in self.quick_navigation_app_entries.iter().enumerate() {
            let rank = name_search_match_rank(&entry.name, "Everything");
            if rank < best_rank {
                best_rank = rank;
                best_entry = Some(index);
                if rank == 0 {
                    break;
                }
            }
        }
        best_entry
    }

    /// Legacy `GetQuickNavigationEverythingNoticeText`.
    #[must_use]
    pub(crate) fn get_quick_navigation_everything_notice_text(&self) -> String {
        if !self.quick_navigation_apps_indexed {
            return crate::l10n::tr("app.interact.everything_not_running");
        }
        if self.find_quick_navigation_everything_app_entry().is_some() {
            crate::l10n::tr("app.interact.everything_click_start")
        } else {
            crate::l10n::tr("app.nav.everything_download")
        }
    }

    /// Legacy `TryLaunchQuickNavigationEverythingApp`.
    pub(crate) fn try_launch_quick_navigation_everything_app(&mut self) -> bool {
        let Some(index) = self.find_quick_navigation_everything_app_entry() else {
            return false;
        };
        let entry = &self.quick_navigation_app_entries[index] as *const QuickNavigationAppEntry;
        // SAFETY: the vector is not modified while launching.
        unsafe { self.launch_quick_navigation_app_entry(&*entry) }
    }

    /// Legacy `GetQuickNavigationCollectionIndices`.
    #[must_use]
    pub(crate) fn get_quick_navigation_collection_indices(&self) -> Vec<usize> {
        let is_tab_widget = |widget_type: crate::types::DesktopWidgetType| {
            matches!(
                widget_type,
                crate::types::DesktopWidgetType::Collection
                    | crate::types::DesktopWidgetType::FileCategories
                    | crate::types::DesktopWidgetType::FolderMapping
            )
        };
        let mut widget_ids = Vec::with_capacity(self.widgets.len());
        let mut eligible = Vec::with_capacity(self.widgets.len());
        for widget in &self.widgets {
            widget_ids.push(widget.id.clone());
            eligible.push(is_tab_widget(widget.widget_type) && !self.is_grouped_collection(widget));
        }
        quick_navigation_rules::order_indices_by_tab_ids(
            &self.nav_tab_order,
            &widget_ids,
            &eligible,
        )
    }

    /// Legacy `GetQuickNavigationItemKeys`.
    #[must_use]
    pub(crate) fn get_quick_navigation_item_keys(&self) -> Vec<String> {
        let mut result = Vec::new();
        let mut seen = HashSet::new();
        let mut append_key = |key: &str| {
            if self.find_item_index_by_key(key).is_none() {
                return;
            }
            let normalized = to_upper_invariant(key);
            if normalized.is_empty() || seen.contains(&normalized) {
                return;
            }
            seen.insert(normalized);
            result.push(key.to_owned());
        };

        if self.quick_navigation_active_widget_index == usize::MAX {
            for ci in self.get_quick_navigation_collection_indices() {
                if self.widgets[ci].widget_type == crate::types::DesktopWidgetType::FolderMapping {
                    continue;
                }
                for key in &self.widgets[ci].item_keys {
                    append_key(key);
                }
            }
            return result;
        }
        if self.quick_navigation_active_widget_index == usize::MAX - 1 {
            for ci in self.get_quick_navigation_collection_indices() {
                if self.widgets[ci].widget_type != crate::types::DesktopWidgetType::FolderMapping {
                    continue;
                }
                for fe in &self.widgets[ci].folder_entries {
                    append_key(&fe.full_path);
                }
            }
            return result;
        }

        if self.quick_navigation_active_widget_index < self.widgets.len()
            && matches!(
                self.widgets[self.quick_navigation_active_widget_index].widget_type,
                crate::types::DesktopWidgetType::Collection
                    | crate::types::DesktopWidgetType::FileCategories
            )
        {
            for key in &self.widgets[self.quick_navigation_active_widget_index].item_keys {
                append_key(key);
            }
            return result;
        }
        if self.quick_navigation_active_widget_index < self.widgets.len()
            && self.widgets[self.quick_navigation_active_widget_index].widget_type
                == crate::types::DesktopWidgetType::FolderMapping
        {
            for fe in &self.widgets[self.quick_navigation_active_widget_index].folder_entries {
                append_key(&fe.full_path);
            }
            return result;
        }

        for ci in self.get_quick_navigation_collection_indices() {
            if self.widgets[ci].widget_type == crate::types::DesktopWidgetType::FolderMapping {
                for fe in &self.widgets[ci].folder_entries {
                    append_key(&fe.full_path);
                }
            } else {
                for key in &self.widgets[ci].item_keys {
                    append_key(key);
                }
            }
        }
        result
    }

    /// Legacy `BuildQuickNavigationContentModel`.
    #[must_use]
    pub(crate) fn build_quick_navigation_content_model(&self) -> QuickNavigationContentModel {
        let mut model = QuickNavigationContentModel::default();
        let mut seen_desktop: HashSet<String> = HashSet::new();
        let mut dock_desktop_keys: HashSet<String> = HashSet::new();
        for dock_entry in &self.dock_entries {
            if dock_entry.entry_type == DockEntryType::DesktopItem {
                dock_desktop_keys.insert(to_upper_invariant(&dock_entry.reference));
            }
        }
        let query = self.get_quick_navigation_effective_search_text();
        let matches = |name: &str| query.is_empty() || name_matches_query(name, &query);
        let append_desktop = |destination: &mut Vec<QuickNavigationEntry>,
                              seen_desktop: &mut HashSet<String>,
                              item_index: Option<usize>,
                              source: &str| {
            let Some(item_index) = item_index else {
                return;
            };
            if item_index >= self.items.len() {
                return;
            }
            let item = &self.items[item_index];
            let raw_key = if item.layout_key.is_empty() {
                &item.parsing_name
            } else {
                &item.layout_key
            };
            let key = to_upper_invariant(raw_key);
            if key.is_empty() || seen_desktop.contains(&key) {
                return;
            }
            if !matches(&item.name) {
                return;
            }
            seen_desktop.insert(key);
            destination.push(QuickNavigationEntry {
                kind: QuickNavigationEntryKind::DesktopItem,
                item_index,
                widget_index: 0,
                folder_entry_index: 0,
                name: item.name.clone(),
                path: item.parsing_name.clone(),
                source: source.to_owned(),
            });
        };

        let widget_title = |widget: &crate::types::DesktopWidget| -> String {
            if !widget.title.is_empty() {
                return widget.title.clone();
            }
            if widget.widget_type == crate::types::DesktopWidgetType::FileCategories {
                return crate::l10n::tr("widget.desktop_files");
            }
            if widget.widget_type == crate::types::DesktopWidgetType::FolderMapping {
                return crate::l10n::tr("widget.folder_mapping");
            }
            crate::l10n::tr("widget.collection")
        };

        let ordered_widget_indices = |predicate: &dyn Fn(&crate::types::DesktopWidget) -> bool| {
            let mut widget_ids = Vec::with_capacity(self.widgets.len());
            let mut eligible = Vec::with_capacity(self.widgets.len());
            for widget in &self.widgets {
                widget_ids.push(widget.id.clone());
                eligible.push(predicate(widget));
            }
            quick_navigation_rules::order_indices_by_tab_ids(
                &self.nav_tab_order,
                &widget_ids,
                &eligible,
            )
        };

        let append_section = |model: &mut QuickNavigationContentModel,
                              label: String,
                              entries: Vec<QuickNavigationEntry>| {
            if entries.is_empty() {
                return;
            }
            let first = model.entries.len();
            let count = entries.len();
            model.entries.extend(entries);
            model.sections.push(QuickNavigationSection {
                label,
                first_entry_index: first,
                entry_count: count,
            });
        };

        if query.is_empty() {
            if self.quick_navigation_active_widget_index == usize::MAX {
                if self.navigation_settings.desktop_view_mode == QuickNavigationDesktopViewMode::Source {
                    let source_widgets = ordered_widget_indices(&|widget| {
                        matches!(
                            widget.widget_type,
                            crate::types::DesktopWidgetType::Collection
                                | crate::types::DesktopWidgetType::FileCategories
                        )
                    });
                    let mut desktop_keys = Vec::with_capacity(self.items.len());
                    for item in &self.items {
                        let raw_key = if item.layout_key.is_empty() {
                            &item.parsing_name
                        } else {
                            &item.layout_key
                        };
                        desktop_keys.push(to_upper_invariant(raw_key));
                    }
                    let mut source_keys: Vec<Vec<String>> = vec![Vec::new(); source_widgets.len() + 1];
                    for dock_entry in &self.dock_entries {
                        if dock_entry.entry_type == DockEntryType::DesktopItem {
                            source_keys[0].push(to_upper_invariant(&dock_entry.reference));
                        }
                    }
                    for (source_index, widget_index) in source_widgets.iter().enumerate() {
                        for key in &self.widgets[*widget_index].item_keys {
                            source_keys[source_index + 1].push(to_upper_invariant(key));
                        }
                    }
                    let owners = quick_navigation_rules::assign_source_owners(&desktop_keys, &source_keys);

                    let mut dock_entries = Vec::new();
                    for dock_entry in &self.dock_entries {
                        if dock_entry.entry_type != DockEntryType::DesktopItem {
                            continue;
                        }
                        let item_index = self.find_item_index_by_key(&dock_entry.reference);
                        if let Some(index) = item_index {
                            if index < owners.len() && owners[index] == 0 {
                                let source = crate::l10n::tr("app.nav.source_dock");
                                append_desktop(&mut dock_entries, &mut seen_desktop, Some(index), &source);
                            }
                        }
                    }
                    append_section(&mut model, crate::l10n::tr("app.nav.source_dock"), dock_entries);

                    for (source_index, widget_index) in source_widgets.iter().enumerate() {
                        let widget = &self.widgets[*widget_index];
                        let title = widget_title(widget);
                        let mut entries = Vec::new();
                        for key in &widget.item_keys {
                            let item_index = self.find_item_index_by_key(key);
                            if let Some(index) = item_index {
                                if index < owners.len()
                                    && owners[index] == (source_index + 1) as i32
                                {
                                    append_desktop(&mut entries, &mut seen_desktop, Some(index), &title);
                                }
                            }
                        }
                        append_section(&mut model, title, entries);
                    }

                    let mut loose_entries = Vec::new();
                    for i in 0..self.items.len() {
                        if i < owners.len() && owners[i] < 0 {
                            let source = crate::l10n::tr("app.interact.free_desktop");
                            append_desktop(&mut loose_entries, &mut seen_desktop, Some(i), &source);
                        }
                    }
                    append_section(
                        &mut model,
                        crate::l10n::tr("app.interact.free_desktop"),
                        loose_entries,
                    );
                    return model;
                }

                if self.navigation_settings.desktop_view_mode == QuickNavigationDesktopViewMode::Initial {
                    let mut all = Vec::new();
                    for i in 0..self.items.len() {
                        let source = crate::l10n::tr("app.nav.tab_desktop");
                        append_desktop(&mut all, &mut seen_desktop, Some(i), &source);
                    }
                    let mut buckets: Vec<Vec<QuickNavigationEntry>> = vec![Vec::new(); 27];
                    for entry in all {
                        let units: Vec<u16> = entry.name.encode_utf16().collect();
                        let bucket = quick_navigation_rules::initial_bucket(&units);
                        let bucket_index = if (u16::from(b'A')..=u16::from(b'Z')).contains(&bucket) {
                            (bucket - u16::from(b'A')) as usize
                        } else {
                            26
                        };
                        buckets[bucket_index].push(entry);
                    }
                    for (i, mut bucket) in buckets.into_iter().enumerate() {
                        bucket.sort_by(|lhs, rhs| {
                            let lhs_units: Vec<u16> = lhs.name.encode_utf16().collect();
                            let rhs_units: Vec<u16> = rhs.name.encode_utf16().collect();
                            if quick_navigation_rules::initial_name_less(&lhs_units, &rhs_units) {
                                std::cmp::Ordering::Less
                            } else if quick_navigation_rules::initial_name_less(&rhs_units, &lhs_units) {
                                std::cmp::Ordering::Greater
                            } else {
                                std::cmp::Ordering::Equal
                            }
                        });
                        let label = if i < 26 {
                            char::from_u32(u32::from(b'A') + i as u32)
                                .map(String::from)
                                .unwrap_or_default()
                        } else {
                            "#".to_owned()
                        };
                        append_section(&mut model, label, bucket);
                    }
                    return model;
                }

                for dock_entry in &self.dock_entries {
                    if dock_entry.entry_type != DockEntryType::DesktopItem {
                        continue;
                    }
                    let item_index = self.find_item_index_by_key(&dock_entry.reference);
                    let source = crate::l10n::tr("app.nav.source_dock");
                    append_desktop(&mut model.entries, &mut seen_desktop, item_index, &source);
                }
                let collection_source = crate::l10n::tr("widget.collection");
                for key in self.get_quick_navigation_item_keys() {
                    let item_index = self.find_item_index_by_key(&key);
                    append_desktop(&mut model.entries, &mut seen_desktop, item_index, &collection_source);
                }

                let mut desktop_keys: HashSet<String> = HashSet::new();
                for widget in &self.widgets {
                    if widget.widget_type != crate::types::DesktopWidgetType::Collection
                        && widget.widget_type != crate::types::DesktopWidgetType::FileCategories
                    {
                        continue;
                    }
                    for key in &widget.item_keys {
                        desktop_keys.insert(to_upper_invariant(key));
                    }
                }
                let is_lnk_or_url = |path: &str| -> bool {
                    if path.len() < 4 {
                        return false;
                    }
                    let tail: String = path
                        .chars()
                        .rev()
                        .take(4)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect();
                    let tail = tail.to_uppercase();
                    tail == ".LNK" || tail == ".URL"
                };
                for (i, item) in self.items.iter().enumerate() {
                    let raw_key = if item.layout_key.is_empty() {
                        &item.parsing_name
                    } else {
                        &item.layout_key
                    };
                    let key = to_upper_invariant(raw_key);
                    if desktop_keys.contains(&key) || !is_lnk_or_url(&item.parsing_name) {
                        continue;
                    }
                    let source = crate::l10n::tr("app.interact.free_desktop");
                    append_desktop(&mut model.entries, &mut seen_desktop, Some(i), &source);
                }
                return model;
            }

            if self.quick_navigation_active_widget_index == usize::MAX - 1 {
                let mapping_widgets = ordered_widget_indices(&|widget| {
                    widget.widget_type == crate::types::DesktopWidgetType::FolderMapping
                });
                for wi in mapping_widgets {
                    let source = widget_title(&self.widgets[wi]);
                    let mut entries = Vec::new();
                    for (ei, entry_data) in self.widgets[wi].folder_entries.iter().enumerate() {
                        entries.push(QuickNavigationEntry {
                            kind: QuickNavigationEntryKind::FolderEntry,
                            item_index: 0,
                            widget_index: wi,
                            folder_entry_index: ei,
                            name: entry_data.name.clone(),
                            path: entry_data.full_path.clone(),
                            source: source.clone(),
                        });
                    }
                    append_section(&mut model, source, entries);
                }
                return model;
            }

            if self.quick_navigation_active_widget_index < self.widgets.len()
                && self.widgets[self.quick_navigation_active_widget_index].widget_type
                    == crate::types::DesktopWidgetType::FolderMapping
            {
                let widget = &self.widgets[self.quick_navigation_active_widget_index];
                let source = if widget.title.is_empty() {
                    crate::l10n::tr("widget.folder_mapping")
                } else {
                    widget.title.clone()
                };
                for (ei, entry_data) in widget.folder_entries.iter().enumerate() {
                    model.entries.push(QuickNavigationEntry {
                        kind: QuickNavigationEntryKind::FolderEntry,
                        item_index: 0,
                        widget_index: self.quick_navigation_active_widget_index,
                        folder_entry_index: ei,
                        name: entry_data.name.clone(),
                        path: entry_data.full_path.clone(),
                        source: source.clone(),
                    });
                }
                return model;
            }

            let collection_source = crate::l10n::tr("widget.collection");
            for key in self.get_quick_navigation_item_keys() {
                let item_index = self.find_item_index_by_key(&key);
                append_desktop(&mut model.entries, &mut seen_desktop, item_index, &collection_source);
            }
            return model;
        }

        for dock_entry in &self.dock_entries {
            if dock_entry.entry_type != DockEntryType::DesktopItem {
                continue;
            }
            let item_index = self.find_item_index_by_key(&dock_entry.reference);
            let source = crate::l10n::tr("app.nav.source_dock");
            append_desktop(&mut model.entries, &mut seen_desktop, item_index, &source);
        }
        let desktop_source = crate::l10n::tr("app.nav.tab_desktop");
        for (i, _item) in self.items.iter().enumerate() {
            append_desktop(&mut model.entries, &mut seen_desktop, Some(i), &desktop_source);
        }

        for ci in self.get_quick_navigation_collection_indices() {
            let widget = &self.widgets[ci];
            if widget.widget_type == crate::types::DesktopWidgetType::FolderMapping {
                continue;
            }
            let source = if widget.title.is_empty() {
                crate::l10n::tr("widget.collection")
            } else {
                widget.title.clone()
            };
            for key in &widget.item_keys {
                let item_index = self.find_item_index_by_key(key);
                append_desktop(&mut model.entries, &mut seen_desktop, item_index, &source);
            }
        }

        for (wi, widget) in self.widgets.iter().enumerate() {
            if widget.widget_type != crate::types::DesktopWidgetType::FolderMapping {
                continue;
            }
            let source = if widget.title.is_empty() {
                crate::l10n::tr("widget.folder_mapping")
            } else {
                widget.title.clone()
            };
            for (ei, entry_data) in widget.folder_entries.iter().enumerate() {
                if !matches(&entry_data.name) {
                    continue;
                }
                model.entries.push(QuickNavigationEntry {
                    kind: QuickNavigationEntryKind::FolderEntry,
                    item_index: 0,
                    widget_index: wi,
                    folder_entry_index: ei,
                    name: entry_data.name.clone(),
                    path: entry_data.full_path.clone(),
                    source: source.clone(),
                });
            }
        }

        let items = &self.items;
        model.entries.sort_by(|a, b| {
            let is_dock_entry = |entry: &QuickNavigationEntry| -> bool {
                if entry.kind != QuickNavigationEntryKind::DesktopItem
                    || entry.item_index >= items.len()
                {
                    return false;
                }
                let item = &items[entry.item_index];
                let raw_key = if item.layout_key.is_empty() {
                    &item.parsing_name
                } else {
                    &item.layout_key
                };
                dock_desktop_keys.contains(&to_upper_invariant(raw_key))
            };
            let a_is_dock = is_dock_entry(a);
            let b_is_dock = is_dock_entry(b);
            if a_is_dock != b_is_dock {
                return if a_is_dock {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Greater
                };
            }
            if a_is_dock {
                return std::cmp::Ordering::Equal;
            }
            name_search_match_rank(&a.name, &query)
                .cmp(&name_search_match_rank(&b.name, &query))
        });
        model
    }

    /// Legacy `GetQuickNavigationEntries`.
    #[must_use]
    pub(crate) fn get_quick_navigation_entries(&self) -> Vec<QuickNavigationEntry> {
        self.build_quick_navigation_content_model().entries
    }
}
