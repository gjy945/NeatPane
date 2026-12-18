//! Data collection, target execution and usage bookkeeping for the launcher
//! panel. Keeps the Win32/window rendering code in `launcher_panel.rs` free of
//! model traversal details.

use std::time::{SystemTime, UNIX_EPOCH};

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::RECT;
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::UI::Shell::IShellLinkW;

use crate::app::app_dock_launch::CLSID_SHELL_LINK;
use crate::app::desktop_app::{wide_z, DesktopApp};
use crate::data_paths::get_data_file_path;
use crate::launcher_model::{
    assemble_launcher_entries, rank_launcher_results, LauncherEntry, LauncherKind, LauncherStore,
    LauncherTarget, PinnedItem, LAUNCHER_MAX_ITEMS,
};
use crate::types::{DockEntryType, FolderEntry};
use crate::utils::to_upper_invariant;

const LAUNCHER_STORE_FILE_NAME: &str = "NeatPane.launcher.json";
const LAUNCHER_SEARCH_LIMIT: usize = 60;
const LAUNCHER_EVERYTHING_LIMIT: u32 = 20;

pub(crate) fn launcher_store_path() -> std::path::PathBuf {
    get_data_file_path(LAUNCHER_STORE_FILE_NAME)
}

/// Current wall-clock milliseconds used for persistent usage timestamps.
pub(crate) fn launcher_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

fn app_launch_path(parsing_name: &str) -> String {
    let lower = parsing_name.to_ascii_lowercase();
    let has_shell_prefix = lower.starts_with("shell:");
    let has_namespace_prefix = parsing_name.starts_with("::");
    let has_drive_prefix =
        parsing_name.len() >= 2 && parsing_name.as_bytes().get(1) == Some(&b':');
    let has_unc_prefix = parsing_name.starts_with("\\\\");
    if has_shell_prefix || has_namespace_prefix || has_drive_prefix || has_unc_prefix {
        parsing_name.to_owned()
    } else {
        format!("shell:AppsFolder\\{parsing_name}")
    }
}

fn resolve_shortcut_target(path: &str) -> String {
    if !path.to_ascii_lowercase().ends_with(".lnk") {
        return String::new();
    }
    // SAFETY: COM is initialized on the UI thread; interfaces are released
    // before returning.
    unsafe {
        let Ok(shell_link) =
            CoCreateInstance::<_, IShellLinkW>(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER)
        else {
            return String::new();
        };
        let Ok(persist_file) = shell_link.cast::<IPersistFile>() else {
            return String::new();
        };
        let wide = wide_z(path);
        if persist_file
            .Load(PCWSTR(wide.as_ptr()), STGM_READ)
            .is_err()
        {
            return String::new();
        }
        let mut buffer = vec![0u16; 32768];
        if shell_link.GetPath(&mut buffer, std::ptr::null_mut(), 0).is_err() {
            return String::new();
        }
        let length = buffer.iter().position(|unit| *unit == 0).unwrap_or(0);
        if length == 0 {
            String::new()
        } else {
            String::from_utf16_lossy(&buffer[..length])
        }
    }
}

/// Dedupe key for a file-system path; shortcuts resolve to their target so the
/// same program pinned/collected from different places appears once.
fn resolved_path_key(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with("::") || trimmed.starts_with("shell:") {
        return LauncherTarget::Path {
            path: trimmed.to_owned(),
        }
        .key();
    }
    let target = resolve_shortcut_target(trimmed);
    let identity = if target.trim().is_empty() {
        trimmed
    } else {
        target.trim()
    };
    format!("path:{}", to_upper_invariant(identity))
}

fn kind_for_path(path: &str, is_directory: bool) -> LauncherKind {
    if is_directory {
        return LauncherKind::File;
    }
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".lnk")
        || lower.ends_with(".exe")
        || lower.ends_with(".url")
        || lower.ends_with(".appref-ms")
        || lower.ends_with(".bat")
        || lower.ends_with(".cmd")
    {
        LauncherKind::App
    } else {
        LauncherKind::File
    }
}

impl DesktopApp {
    fn ensure_launcher_store_loaded(&mut self) {
        if self.launcher_store_loaded {
            return;
        }
        self.launcher_store = LauncherStore::load(&launcher_store_path());
        self.launcher_store_loaded = true;
    }

    fn save_launcher_store(&self) {
        let _ = self.launcher_store.save(&launcher_store_path());
    }

    /// Builds a launcher entry for a desktop model item.
    pub(crate) fn desktop_item_launcher_entry(
        &self,
        item_index: usize,
        kind_override: Option<LauncherKind>,
    ) -> Option<LauncherEntry> {
        let item = self.items.get(item_index)?;
        let name = item.name.trim();
        if name.is_empty() {
            return None;
        }
        let layout_key = if item.layout_key.trim().is_empty() {
            item.parsing_name.trim().to_owned()
        } else {
            item.layout_key.trim().to_owned()
        };
        if layout_key.is_empty() {
            return None;
        }
        let detail = if !item.parsing_name.trim().is_empty() {
            item.parsing_name.trim().to_owned()
        } else {
            layout_key.clone()
        };
        let kind = kind_override.unwrap_or_else(|| {
            if self.is_item_in_any_widget(item) {
                LauncherKind::Collection
            } else if !item.desktop_icon_clsid.is_empty() {
                LauncherKind::Desktop
            } else {
                kind_for_path(&detail, false)
            }
        });
        let key = resolved_path_key(&detail);
        let target = LauncherTarget::DesktopItem { layout_key };
        let entry = LauncherEntry::new(name, kind, target, &detail);
        Some(if key.is_empty() { entry } else { entry.with_key(key) })
    }

    fn folder_entry_launcher_entry(entry: &FolderEntry) -> Option<LauncherEntry> {
        let name = entry.name.trim();
        let path = entry.full_path.trim();
        if name.is_empty() || path.is_empty() {
            return None;
        }
        let kind = kind_for_path(path, entry.is_directory);
        let target = LauncherTarget::Path {
            path: path.to_owned(),
        };
        let key = resolved_path_key(path);
        let entry = LauncherEntry::new(name, kind, target, path);
        Some(if key.is_empty() { entry } else { entry.with_key(key) })
    }

    fn app_launcher_entry(name: &str, parsing_name: &str) -> Option<LauncherEntry> {
        let name = name.trim();
        let parsing_name = parsing_name.trim();
        if name.is_empty() || parsing_name.is_empty() {
            return None;
        }
        Some(LauncherEntry::new(
            name,
            LauncherKind::App,
            LauncherTarget::App {
                parsing_name: parsing_name.to_owned(),
            },
            parsing_name,
        ))
    }

    fn launcher_tool_entries(&self) -> Vec<LauncherEntry> {
        let tools = [
            (
                "open_settings",
                crate::l10n::tr("app.launcher.tool_settings"),
            ),
            ("refresh_desktop", crate::l10n::tr("app.launcher.tool_refresh")),
        ];
        tools
            .into_iter()
            .map(|(command, label)| {
                LauncherEntry::new(
                    &label,
                    LauncherKind::Tool,
                    LauncherTarget::Tool {
                        command: command.to_owned(),
                    },
                    &label,
                )
            })
            .collect()
    }

    /// Collects the local candidate pool (search/usage lookup) and the ordered
    /// cold-start fallback (Dock -> collection widgets -> Start menu apps).
    fn collect_launcher_candidates(&self) -> (Vec<LauncherEntry>, Vec<LauncherEntry>) {
        let mut pool: Vec<LauncherEntry> = Vec::new();
        for index in 0..self.items.len() {
            if let Some(entry) = self.desktop_item_launcher_entry(index, None) {
                pool.push(entry);
            }
        }
        for widget in &self.widgets {
            if widget.widget_type != crate::types::DesktopWidgetType::FolderMapping {
                continue;
            }
            for entry in &widget.folder_entries {
                if let Some(entry) = Self::folder_entry_launcher_entry(entry) {
                    pool.push(entry);
                }
            }
        }
        let apps = crate::app::lua_app_index::all_apps();
        for (name, parsing_name) in &apps {
            if let Some(entry) = Self::app_launcher_entry(name, parsing_name) {
                pool.push(entry);
            }
        }
        let tools = self.launcher_tool_entries();
        pool.extend(tools.iter().cloned());

        let mut cold_start: Vec<LauncherEntry> = Vec::new();
        for dock_entry in &self.dock_entries {
            match dock_entry.entry_type {
                DockEntryType::DesktopItem => {
                    if let Some(index) = self.find_item_index_by_key(&dock_entry.reference) {
                        if let Some(mut entry) = self.desktop_item_launcher_entry(index, None) {
                            if entry.kind != LauncherKind::Collection {
                                entry.kind = LauncherKind::App;
                            }
                            cold_start.push(entry);
                        }
                    }
                }
                DockEntryType::Collection | DockEntryType::FolderMapping => {
                    let Some(widget) = self
                        .widgets
                        .iter()
                        .find(|widget| widget.id == dock_entry.reference)
                    else {
                        continue;
                    };
                    if widget.widget_type == crate::types::DesktopWidgetType::FolderMapping {
                        for folder_entry in &widget.folder_entries {
                            if let Some(entry) = Self::folder_entry_launcher_entry(folder_entry) {
                                cold_start.push(entry);
                            }
                        }
                    } else {
                        for key in &widget.item_keys {
                            if let Some(index) = self.find_item_index_by_key(key) {
                                if let Some(entry) = self.desktop_item_launcher_entry(
                                    index,
                                    Some(LauncherKind::Collection),
                                ) {
                                    cold_start.push(entry);
                                }
                            }
                        }
                    }
                }
            }
        }
        for widget in &self.widgets {
            if !matches!(
                widget.widget_type,
                crate::types::DesktopWidgetType::Collection
                    | crate::types::DesktopWidgetType::FileCategories
            ) {
                continue;
            }
            for key in &widget.item_keys {
                if let Some(index) = self.find_item_index_by_key(key) {
                    if let Some(entry) =
                        self.desktop_item_launcher_entry(index, Some(LauncherKind::Collection))
                    {
                        cold_start.push(entry);
                    }
                }
            }
        }
        // Windows Start menu shortcuts are only the last-resort fallback.
        for (name, parsing_name) in &apps {
            if let Some(entry) = Self::app_launcher_entry(name, parsing_name) {
                cold_start.push(entry);
            }
        }
        (pool, cold_start)
    }

    fn resolve_pinned_entry(
        &self,
        pinned: &PinnedItem,
        tool_entries: &[LauncherEntry],
    ) -> Option<LauncherEntry> {
        let mut live = match &pinned.target {
            LauncherTarget::DesktopItem { layout_key } => self
                .find_item_index_by_key(layout_key)
                .and_then(|index| self.desktop_item_launcher_entry(index, None)),
            LauncherTarget::Path { path } => Some(LauncherEntry::new(
                &pinned.name,
                pinned.kind,
                pinned.target.clone(),
                path,
            )),
            LauncherTarget::App { parsing_name } => Some(LauncherEntry::new(
                &pinned.name,
                LauncherKind::App,
                pinned.target.clone(),
                parsing_name,
            )),
            LauncherTarget::Tool { command } => tool_entries
                .iter()
                .find(|entry| {
                    matches!(&entry.target, LauncherTarget::Tool { command: live } if live == command)
                })
                .cloned(),
        }?;
        if matches!(pinned.target, LauncherTarget::Path { .. } | LauncherTarget::App { .. })
            && !pinned.name.trim().is_empty()
        {
            live.name = pinned.name.trim().to_owned();
        }
        live.key = pinned.key.clone();
        live.pinned = true;
        live.dynamic = false;
        Some(live)
    }

    /// Builds the launcher home grid (empty query / just opened).
    pub(crate) fn launcher_home_entries(&mut self) -> Vec<LauncherEntry> {
        self.ensure_launcher_store_loaded();
        let store = self.launcher_store.clone();
        let (pool, cold_start) = self.collect_launcher_candidates();
        let tools = self.launcher_tool_entries();
        let pinned_entries: Vec<LauncherEntry> = store
            .pinned
            .iter()
            .filter_map(|pinned| self.resolve_pinned_entry(pinned, &tools))
            .collect();
        assemble_launcher_entries(
            &store,
            pinned_entries,
            &pool,
            &cold_start,
            launcher_now_ms(),
            LAUNCHER_MAX_ITEMS,
        )
    }

    /// Builds ranked search results for a non-empty query.
    pub(crate) fn launcher_search_entries(&mut self, query: &str) -> Vec<LauncherEntry> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self.launcher_home_entries();
        }
        self.ensure_launcher_store_loaded();
        let pinned_keys: std::collections::HashSet<String> = self
            .launcher_store
            .pinned
            .iter()
            .map(|item| item.key.clone())
            .collect();
        let (mut pool, _cold_start) = self.collect_launcher_candidates();
        for entry in &mut pool {
            entry.pinned = pinned_keys.contains(&entry.key);
        }
        let everything_entries: Vec<LauncherEntry> = self
            .search_everything_cached(trimmed, LAUNCHER_EVERYTHING_LIMIT)
            .into_iter()
            .filter_map(|result| {
                let path = result.path.trim();
                if path.is_empty() {
                    return None;
                }
                let name = if result.name.trim().is_empty() {
                    crate::everything_search::file_name_from_path(path)
                } else {
                    result.name.trim().to_owned()
                };
                if name.is_empty() {
                    return None;
                }
                let kind = kind_for_path(path, result.is_directory);
                Some(LauncherEntry::new(
                    &name,
                    kind,
                    LauncherTarget::Path {
                        path: path.to_owned(),
                    },
                    path,
                ))
            })
            .collect();
        rank_launcher_results(trimmed, &pool, everything_entries, LAUNCHER_SEARCH_LIMIT)
    }

    /// Executes a launcher entry target. Returns whether a launch was issued.
    pub(crate) fn execute_launcher_target(&mut self, target: &LauncherTarget) -> bool {
        match target {
            LauncherTarget::DesktopItem { layout_key } => self
                .find_item_index_by_key(layout_key)
                .is_some_and(|index| self.launch_desktop_item(index, false)),
            LauncherTarget::Path { path } => self.open_shell_path(path),
            LauncherTarget::App { parsing_name } => {
                let path = app_launch_path(parsing_name);
                self.open_shell_path(&path)
            }
            LauncherTarget::Tool { command } => match command.as_str() {
                "open_settings" => {
                    self.show_settings_window();
                    true
                }
                "refresh_desktop" => {
                    self.reload_items();
                    true
                }
                _ => false,
            },
        }
    }

    /// Records a successful launcher/search launch for frequency ranking.
    pub(crate) fn record_launcher_entry_launch(&mut self, entry: &LauncherEntry) {
        if matches!(entry.target, LauncherTarget::Tool { .. }) {
            return;
        }
        self.ensure_launcher_store_loaded();
        self.launcher_store
            .record_entry_launch(entry, launcher_now_ms());
        self.save_launcher_store();
    }

    /// Records a desktop item launch (Dock, desktop double-click, collection
    /// double-click and launcher panel all flow through `launch_desktop_item`).
    pub(crate) fn record_desktop_item_launch(&mut self, item_index: usize) {
        let Some(entry) = self.desktop_item_launcher_entry(item_index, None) else {
            return;
        };
        self.record_launcher_entry_launch(&entry);
    }

    /// Whether `key` is currently pinned.
    pub(crate) fn launcher_entry_is_pinned(&mut self, key: &str) -> bool {
        self.ensure_launcher_store_loaded();
        self.launcher_store.is_pinned(key)
    }

    /// Toggles the pinned state of `entry`; returns the new pinned state.
    pub(crate) fn launcher_toggle_pin(&mut self, entry: &LauncherEntry) -> bool {
        self.ensure_launcher_store_loaded();
        let pinned = if self.launcher_store.is_pinned(&entry.key) {
            self.launcher_store.unpin(&entry.key);
            false
        } else {
            self.launcher_store
                .pin(&entry.key, entry.target.clone(), &entry.name, entry.kind)
        };
        self.save_launcher_store();
        pinned
    }

    /// Hides an automatic entry from the launcher's dynamic fallback entries.
    pub(crate) fn launcher_hide_entry(&mut self, entry: &LauncherEntry) {
        self.ensure_launcher_store_loaded();
        if self.launcher_store.hide(&entry.key) {
            self.save_launcher_store();
        }
    }

    /// Bottom safe limit for the launcher panel: the monitor work area bottom
    /// constrained by a visible, wide Dock near that edge.
    pub(crate) fn launcher_safe_bottom(&self, monitor_work: RECT) -> i32 {
        let work_width = (monitor_work.right - monitor_work.left).max(1);
        let work_height = (monitor_work.bottom - monitor_work.top).max(1);
        let mut bottom = monitor_work.bottom;
        for &dock in &self.dock_container_ptrs {
            if dock.is_null() {
                continue;
            }
            // SAFETY: dock containers live in the app runtime tree and every
            // entry in `dock_container_ptrs` is a `DockContainer`.
            let dock_ref = unsafe { &*dock }
                as *const dyn crate::core::container::Container
                as *const crate::core::dock::DockContainer;
            let bounds = unsafe { (*dock_ref).get_interactive_bounds() };
            let width = bounds.right - bounds.left;
            let height = bounds.bottom - bounds.top;
            if width <= 0 || height <= 0 || width < work_width / 3 {
                continue;
            }
            if bounds.left >= monitor_work.right || bounds.right <= monitor_work.left {
                continue;
            }
            let _ = height;
            // Only a wide dock sitting in the lower half of the monitor
            // competes with the panel's bottom anchor.
            if bounds.top > monitor_work.top + work_height / 2 && bounds.top < bottom {
                bottom = bottom.min(bounds.top);
            }
        }
        bottom
    }
}
