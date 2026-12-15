//! Port of the legacy `src/app/app_dock_model.cpp` identity half.

use crate::app::desktop_app::DesktopApp;
use crate::dock_settings::DockSettings;
use crate::item_location::{resolve_folder_target, FolderTarget, FolderTargetKind};
use crate::types::{DockEntry, DockEntryType, DesktopItem, DesktopWidgetType};
use crate::utils::to_upper_invariant;

impl DesktopApp {
    /// Legacy `IsDockExclusiveItemKey`.
    #[must_use]
    pub(crate) fn is_dock_exclusive_item_key(&self, key: &str) -> bool {
        let upper = to_upper_invariant(key);
        self.dock_entries.iter().any(|entry| {
            entry.entry_type == DockEntryType::DesktopItem
                && !entry.keep_on_desktop
                && to_upper_invariant(&entry.reference) == upper
        })
    }

    /// Legacy `IsDockExclusiveWidgetId`.
    #[must_use]
    pub(crate) fn is_dock_exclusive_widget_id(&self, id: &str) -> bool {
        self.dock_entries.iter().any(|entry| {
            matches!(
                entry.entry_type,
                DockEntryType::Collection | DockEntryType::FolderMapping
            ) && entry.reference == id
        })
    }

    /// Legacy `ResolveDockFolderTarget`.
    #[must_use]
    pub(crate) fn resolve_dock_folder_target(&self, entry: &DockEntry) -> FolderTarget {
        if entry.entry_type == DockEntryType::FolderMapping {
            let cache_key = format!("M:{}", to_upper_invariant(&entry.reference));
            if let Some(cached) = self.dock_folder_target_cache.borrow().get(&cache_key) {
                return cached.clone();
            }
            let Some(widget_index) = self.find_widget_index_by_id(&entry.reference) else {
                return FolderTarget::default();
            };
            if self.widgets[widget_index].widget_type != DesktopWidgetType::FolderMapping {
                return FolderTarget::default();
            }
            let source_path = self.widgets[widget_index].source_folder_path.clone();
            let mut target = resolve_folder_target(&source_path);
            if target.kind == FolderTargetKind::None && !source_path.is_empty() {
                target.path = source_path;
                target.kind = FolderTargetKind::Directory;
                target.available = false;
            }
            self.dock_folder_target_cache
                .borrow_mut()
                .insert(cache_key, target.clone());
            return target;
        }
        if entry.entry_type != DockEntryType::DesktopItem
            || self.is_recycle_bin_dock_entry(entry)
        {
            return FolderTarget::default();
        }

        let cache_key = format!("I:{}", to_upper_invariant(&entry.reference));
        if let Some(cached) = self.dock_folder_target_cache.borrow().get(&cache_key) {
            return cached.clone();
        }
        let item_index = self.find_item_index_by_key(&entry.reference);
        let path = item_index
            .filter(|index| !self.items[*index].parsing_name.is_empty())
            .map(|index| self.items[index].parsing_name.clone())
            .unwrap_or_else(|| entry.reference.clone());
        let target = resolve_folder_target(&path);
        self.dock_folder_target_cache
            .borrow_mut()
            .insert(cache_key, target.clone());
        target
    }

    /// Legacy `IsFolderDockEntry`.
    #[must_use]
    pub(crate) fn is_folder_dock_entry(&self, entry: &DockEntry) -> bool {
        entry.entry_type == DockEntryType::FolderMapping
            || self.resolve_dock_folder_target(entry).kind != FolderTargetKind::None
    }

    /// Legacy `DockMainEntryCount`.
    #[must_use]
    pub(crate) fn dock_main_entry_count(&self) -> usize {
        self.dock_entries
            .iter()
            .filter(|entry| {
                !self.is_recycle_bin_dock_entry(entry) && !self.is_folder_dock_entry(entry)
            })
            .count()
    }

    /// Legacy `DockFolderEntryCount`.
    #[must_use]
    pub(crate) fn dock_folder_entry_count(&self) -> usize {
        self.dock_entries
            .iter()
            .filter(|entry| {
                !self.is_recycle_bin_dock_entry(entry) && self.is_folder_dock_entry(entry)
            })
            .count()
    }

    /// Legacy `IsDockUsageEligibleItem`.
    #[must_use]
    pub(crate) fn is_dock_usage_eligible_item(item: &DesktopItem) -> bool {
        if !item.desktop_icon_clsid.is_empty() || item.parsing_name.is_empty() {
            return false;
        }
        let extension = std::path::Path::new(&item.parsing_name)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default();
        extension.eq_ignore_ascii_case("lnk") || extension.eq_ignore_ascii_case("url")
    }

    /// Legacy `LoadDockUsageStats`.
    pub(crate) fn load_dock_usage_stats(&mut self) {
        self.dock_usage_stats.clear();
        let path = crate::data_paths::get_data_file_path("NeatPane.dock-usage.json");
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        let Ok(root) = crate::json_value::parse_json(&text) else {
            return;
        };
        if !root.is_object() {
            return;
        }
        let Some(entries) = root.find("entries") else {
            return;
        };
        if !entries.is_array() {
            return;
        }
        let read_integer = |value: &crate::json_value::JsonValue| -> Option<i32> {
            if !value.is_number() || !value.number.is_finite() {
                return None;
            }
            if value.number.fract() != 0.0 {
                return None;
            }
            if value.number < f64::from(i32::MIN) || value.number > f64::from(i32::MAX) {
                return None;
            }
            Some(value.number as i32)
        };
        for entry in &entries.array {
            if !entry.is_object() {
                continue;
            }
            let Some(key) = entry.find("key") else {
                continue;
            };
            if !key.is_string() {
                continue;
            }
            let Some(launch_count) = entry.find("launchCount").and_then(read_integer) else {
                continue;
            };
            if launch_count <= 0 {
                continue;
            }
            let last_used = entry.find("lastUsed").and_then(read_integer).unwrap_or(0);
            let normalized = to_upper_invariant(&key.string);
            if !normalized.is_empty() {
                self.dock_usage_stats.insert(
                    normalized,
                    crate::types::DockUsageRecord {
                        launch_count,
                        last_used: last_used.max(0),
                    },
                );
            }
        }
    }

    /// Legacy `SaveDockUsageStats`.
    pub(crate) fn save_dock_usage_stats(&self) {
        let mut output = String::from("{\n  \"entries\": [\n");
        let mut written = 0usize;
        for (key, record) in &self.dock_usage_stats {
            if key.is_empty() || record.launch_count <= 0 {
                continue;
            }
            let Some(item_index) = self.find_item_index_by_key(key) else {
                continue;
            };
            if !Self::is_dock_usage_eligible_item(&self.items[item_index]) {
                continue;
            }
            if written > 0 {
                output.push_str(",\n");
            }
            written += 1;
            output.push_str(&format!(
                "    {{ \"key\": \"{}\", \"launchCount\": {}, \"lastUsed\": {} }}",
                crate::utils::json_escape_utf8(key),
                record.launch_count,
                record.last_used
            ));
        }
        output.push_str("\n  ]\n}\n");
        let path = crate::data_paths::get_data_file_path("NeatPane.dock-usage.json");
        let _ = std::fs::write(path, output);
    }

    /// Legacy `RecordDockItemUsage`.
    pub(crate) fn record_dock_item_usage(&mut self, item_index: usize) {
        let Some(item) = self.items.get(item_index) else {
            return;
        };
        if !Self::is_dock_usage_eligible_item(item) {
            return;
        }
        let key = to_upper_invariant(if item.layout_key.is_empty() {
            &item.parsing_name
        } else {
            &item.layout_key
        });
        if key.is_empty() {
            return;
        }
        let record = self.dock_usage_stats.entry(key).or_default();
        record.launch_count = record.launch_count.saturating_add(1);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs().min(i32::MAX as u64) as i32)
            .unwrap_or(record.last_used);
        record.last_used = now;
        self.save_dock_usage_stats();
        if self.dock_settings.show_frequent_items {
            self.invalidate_dock_containers();
            self.invalidate_drag_static_scene();
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the app-owned overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, true);
                }
            }
        }
    }

    /// Legacy `FrequentDockItemCount` helper.
    #[must_use]
    pub(crate) fn frequent_item_limit(settings: &DockSettings) -> usize {
        settings.frequent_item_count.clamp(0, 8) as usize
    }

    /// Legacy `RemoveDockDragOutItems`.
    pub(crate) fn remove_dock_drag_out_items(
        &mut self,
        source_items: &[crate::core::item::ItemPtr],
    ) -> bool {
        use crate::core::dock::{DockEntryItem, DockFrequentItem};
        use crate::core::item::ItemKind;

        let mut usage_changed = false;
        let mut mapped_entry_indices: Vec<usize> = Vec::new();
        for &source in source_items {
            if source.is_null() {
                continue;
            }
            // SAFETY: drag source items outlive the drag session.
            let item = unsafe { &*source };
            match item.kind() {
                ItemKind::DockFrequent => {
                    // SAFETY: kind checked above.
                    let frequent = unsafe { &*(source as *const DockFrequentItem) };
                    let item_index = frequent.item_index();
                    if item_index >= self.items.len() {
                        continue;
                    }
                    let desktop_item = &self.items[item_index];
                    let key = to_upper_invariant(if desktop_item.layout_key.is_empty() {
                        &desktop_item.parsing_name
                    } else {
                        &desktop_item.layout_key
                    });
                    if !key.is_empty() {
                        usage_changed =
                            self.dock_usage_stats.remove(&key).is_some() || usage_changed;
                    }
                }
                ItemKind::DockEntry => {
                    // SAFETY: kind checked above.
                    let dock_item = unsafe { &*(source as *const DockEntryItem) };
                    let index = dock_item.entry_index();
                    if index < self.dock_entries.len()
                        && self.dock_entries[index].keep_on_desktop
                    {
                        mapped_entry_indices.push(index);
                    }
                }
                _ => {}
            }
        }

        mapped_entry_indices.sort_unstable();
        mapped_entry_indices.dedup();
        for index in mapped_entry_indices.iter().rev() {
            self.dock_entries.remove(*index);
        }

        if usage_changed {
            self.save_dock_usage_stats();
        }
        if !mapped_entry_indices.is_empty() {
            self.normalize_dock_recycle_bin_position();
            self.refresh_collected_keys_cache();
        }
        if !usage_changed && mapped_entry_indices.is_empty() {
            return false;
        }
        self.invalidate_dock_containers();
        self.invalidate_drag_static_scene();
        true
    }

    /// Legacy `RemoveDockMappingAt`.
    pub(crate) fn remove_dock_mapping_at(&mut self, entry_index: usize) -> bool {
        if !crate::desktop_item_reference_migration::remove_dock_mapping_at(
            &mut self.dock_entries,
            entry_index,
        ) {
            return false;
        }

        self.normalize_dock_recycle_bin_position();
        self.refresh_collected_keys_cache();
        self.clear_selection();
        self.save_layout_slots();
        self.rebuild_containers_and_items();
        self.layout_items();
        self.invalidate_drag_static_scene();
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the app-owned overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                    Some(self.hwnd),
                    None,
                    true,
                );
            }
        }
        true
    }

    /// Legacy `GetFrequentDockItemIndices`.
    pub(crate) fn get_frequent_dock_item_indices(&mut self) -> Vec<usize> {
        use crate::app::dock_platform_helpers::is_dock_path_inside_directory;
        use crate::app::desktop_app::DockAppIdentityKind;

        let mut result = Vec::new();
        if !self.dock_settings.show_frequent_items || self.dock_settings.frequent_item_count <= 0 {
            return result;
        }

        let mut fixed_keys: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        for entry in &self.dock_entries {
            if entry.entry_type == DockEntryType::DesktopItem {
                fixed_keys.insert(to_upper_invariant(&entry.reference));
            }
        }

        struct Candidate {
            item_index: usize,
            usage: crate::types::DockUsageRecord,
        }
        let mut candidates: Vec<Candidate> = Vec::with_capacity(self.dock_usage_stats.len());
        for (key, usage) in &self.dock_usage_stats {
            if usage.launch_count <= 0 || fixed_keys.contains(key) {
                continue;
            }
            let Some(item_index) = self.find_item_index_by_key(key) else {
                continue;
            };
            let item = &self.items[item_index];
            if !Self::is_dock_usage_eligible_item(item)
                || item
                    .desktop_icon_clsid
                    .eq_ignore_ascii_case(crate::constants::DESKTOP_ICON_CLSID_RECYCLE_BIN)
            {
                continue;
            }
            candidates.push(Candidate {
                item_index,
                usage: *usage,
            });
        }

        candidates.sort_by(|a, b| {
            if a.usage.launch_count != b.usage.launch_count {
                return b.usage.launch_count.cmp(&a.usage.launch_count);
            }
            if a.usage.last_used != b.usage.last_used {
                return b.usage.last_used.cmp(&a.usage.last_used);
            }
            to_upper_invariant(&self.items[a.item_index].name)
                .cmp(&to_upper_invariant(&self.items[b.item_index].name))
        });

        let limit = self.dock_settings.frequent_item_count.clamp(1, 8) as usize;
        for candidate in candidates {
            let identity = self.resolve_dock_app_identity(candidate.item_index);
            let is_shown_as_running =
                self.dock_unpinned_running_apps
                    .iter()
                    .any(|running| match identity.kind {
                        DockAppIdentityKind::Executable => {
                            !identity.executable_path.is_empty()
                                && identity.executable_path == running.executable_path
                        }
                        DockAppIdentityKind::Applications => {
                            !identity.app_user_model_id.is_empty()
                                && identity.app_user_model_id == running.app_user_model_id
                        }
                        DockAppIdentityKind::Steam => {
                            (!identity.app_user_model_id.is_empty()
                                && identity.app_user_model_id == running.app_user_model_id)
                                || is_dock_path_inside_directory(
                                    &running.executable_path,
                                    &identity.steam_install_directory,
                                )
                        }
                        DockAppIdentityKind::None => false,
                    });
            if is_shown_as_running {
                continue;
            }
            result.push(candidate.item_index);
            if result.len() >= limit {
                break;
            }
        }
        result
    }
}
