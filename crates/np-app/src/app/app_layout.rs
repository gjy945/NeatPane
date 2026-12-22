//! Port of the legacy `src/app/app_layout.cpp`.
//!
//! Layout persistence and widget type serialization.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::PathBuf;

use crate::app::desktop_app::DesktopApp;
use crate::app::grid_geometry::slot_from_cell;
use crate::constants::DOCK_PAGE_ID;
use crate::data_paths::get_data_file_path;
use crate::layout_storage::{load_document, save_document, LoadStatus};
use crate::types::{
    DesktopWidget, DesktopWidgetType, DockEntry, DockEntryType, FolderEntry, GridCell, GridPage,
    LayoutRecord,
};
use crate::utils::{
    json_escape_utf8, to_upper_invariant, write_diagnostic_log_entry, DiagnosticLogLevel,
};
use crate::widget_engine::{self, WidgetEngine};
use crate::widget_spacing_rules::{clamp_component_scale, MAXIMUM_COMPONENT_SCALE};
use crate::widgets::collection_group_rules::resolve_active_item;

/// Legacy `DesktopWidgetType` JSON values.
fn widget_type_from_json(value: &str) -> DesktopWidgetType {
    let normalized = to_upper_invariant(value);
    match normalized.as_str() {
        "FILECATEGORIES" | "FILE_CATEGORIES" => DesktopWidgetType::FileCategories,
        "FOLDERMAPPING" | "FOLDER_MAPPING" => DesktopWidgetType::FolderMapping,
        "COLLECTIONGROUP" | "COLLECTION_GROUP" => DesktopWidgetType::CollectionGroup,
        "FILEGROUP" | "FILE_GROUP" => DesktopWidgetType::FileGroup,
        "LUA" | "LUASCRIPT" | "LUA_SCRIPT" => DesktopWidgetType::LuaScript,
        "GUIDE" => DesktopWidgetType::Guide,
        _ => DesktopWidgetType::Collection,
    }
}

/// Legacy `DesktopWidgetType` serialized name.
fn widget_type_to_json(widget_type: DesktopWidgetType) -> &'static str {
    match widget_type {
        DesktopWidgetType::CollectionGroup => "collectionGroup",
        DesktopWidgetType::FileGroup => "fileGroup",
        DesktopWidgetType::FileCategories => "fileCategories",
        DesktopWidgetType::FolderMapping => "folderMapping",
        DesktopWidgetType::LuaScript => "lua",
        DesktopWidgetType::Guide => "guide",
        DesktopWidgetType::Collection | DesktopWidgetType::Count => "collection",
    }
}

impl DesktopApp {
    /// Legacy `GetLayoutPath`.
    #[must_use]
    pub(crate) fn get_layout_path(&self) -> PathBuf {
        get_data_file_path("NeatPane.layout.json")
    }

    /// Legacy `RememberSavedPageId`.
    pub(crate) fn remember_saved_page_id(&mut self, page_id: &str) {
        if page_id.is_empty() || page_id == DOCK_PAGE_ID {
            return;
        }
        if !self.saved_page_ids.iter().any(|id| id == page_id) {
            self.saved_page_ids.push(page_id.to_owned());
        }
    }

    /// Legacy `WidgetTypeFromJson`.
    #[must_use]
    pub(crate) fn widget_type_from_json(&self, value: &str) -> DesktopWidgetType {
        widget_type_from_json(value)
    }

    /// Legacy `WidgetTypeToJson`.
    #[must_use]
    pub(crate) fn widget_type_to_json(&self, widget_type: DesktopWidgetType) -> String {
        widget_type_to_json(widget_type).to_owned()
    }

    /// Legacy `FindWidgetIndexById`.
    #[must_use]
    pub(crate) fn find_widget_index_by_id(&self, id: &str) -> Option<usize> {
        self.widgets.iter().position(|widget| widget.id == id)
    }

    /// Legacy `FindCollectionGroupIndexForChild`.
    #[must_use]
    pub(crate) fn find_collection_group_index_for_child(&self, child_id: &str) -> Option<usize> {
        self.widgets.iter().position(|widget| {
            widget.widget_type == DesktopWidgetType::CollectionGroup
                && widget
                    .child_widget_ids
                    .iter()
                    .any(|child| child == child_id)
        })
    }

    /// Legacy `FindFileGroupIndexForChild`.
    #[must_use]
    pub(crate) fn find_file_group_index_for_child(&self, child_id: &str) -> Option<usize> {
        self.widgets.iter().position(|widget| {
            widget.widget_type == DesktopWidgetType::FileGroup
                && widget
                    .child_widget_ids
                    .iter()
                    .any(|child| child == child_id)
        })
    }

    /// Legacy `IsGroupedCollection`.
    #[must_use]
    pub(crate) fn is_grouped_collection(&self, widget: &DesktopWidget) -> bool {
        widget.widget_type == DesktopWidgetType::Collection
            && self
                .find_collection_group_index_for_child(&widget.id)
                .is_some()
    }

    /// Legacy `IsGroupedWidget`.
    #[must_use]
    pub(crate) fn is_grouped_widget(&self, widget: &DesktopWidget) -> bool {
        if self.is_grouped_collection(widget) {
            return true;
        }
        (widget.widget_type == DesktopWidgetType::FileCategories
            || widget.widget_type == DesktopWidgetType::FolderMapping)
            && self.find_file_group_index_for_child(&widget.id).is_some()
    }

    /// Legacy `ConfigureWidgetGridLimits`.
    pub(crate) fn configure_widget_grid_limits(&self, widget: &mut DesktopWidget) {
        widget.min_grid_span = crate::types::GridSpan {
            columns: 1,
            rows: 1,
        };
        widget.max_grid_span = crate::types::GridSpan {
            columns: 0,
            rows: 0,
        };
        if matches!(
            widget.widget_type,
            DesktopWidgetType::CollectionGroup
                | DesktopWidgetType::FileGroup
                | DesktopWidgetType::FileCategories
                | DesktopWidgetType::FolderMapping
        ) {
            widget.min_grid_span = crate::types::GridSpan {
                columns: 2,
                rows: 2,
            };
        } else if widget.widget_type == DesktopWidgetType::LuaScript
            && !widget.package_id.is_empty()
        {
            if let Some(package) = widget_engine::list_widget_packages()
                .into_iter()
                .find(|package| package.manifest.id == widget.package_id)
            {
                widget.min_grid_span = crate::types::GridSpan {
                    columns: package.manifest.min_columns.max(1),
                    rows: package.manifest.min_rows.max(1),
                };
                widget.max_grid_span = crate::types::GridSpan {
                    columns: package.manifest.max_columns.max(0),
                    rows: package.manifest.max_rows.max(0),
                };
            }
        }
    }

    /// Legacy `GetFirstPageGridPage`.
    #[must_use]
    pub(crate) fn get_first_page_grid_page(&self) -> Option<&GridPage> {
        if self.grid_pages.is_empty() {
            return None;
        }
        if let Some(first_id) = self.saved_page_ids.first() {
            if let Some(page) = self.grid_pages.iter().find(|page| &page.id == first_id) {
                return Some(page);
            }
        }
        self.grid_pages.first()
    }

    /// Legacy `NormalizePageIds`.
    pub(crate) fn normalize_page_ids(&mut self) {
        self.saved_page_ids.retain(|id| id != DOCK_PAGE_ID);
        self.saved_page_columns.remove(DOCK_PAGE_ID);
        self.saved_page_rows.remove(DOCK_PAGE_ID);
        if self.saved_page_ids.is_empty() || self.saved_page_ids.len() > 9999 {
            return;
        }

        let mut id_map: HashMap<String, String> = HashMap::new();
        for (index, id) in self.saved_page_ids.iter().enumerate() {
            let new_id = format!("__page:{}", index + 1);
            if *id != new_id {
                id_map.insert(id.clone(), new_id);
            }
        }
        if id_map.is_empty() {
            return;
        }

        for id in &mut self.saved_page_ids {
            if let Some(mapped) = id_map.get(id) {
                *id = mapped.clone();
            }
        }

        let mut new_records = HashMap::new();
        for (key, mut record) in std::mem::take(&mut self.layout_records) {
            if let Some(mapped) = id_map.get(&record.cell.page_id) {
                record.cell.page_id = mapped.clone();
            }
            let new_key = id_map.get(&key).cloned().unwrap_or(key);
            new_records.entry(new_key).or_insert(record);
        }
        self.layout_records = new_records;

        for widget in &mut self.widgets {
            if let Some(mapped) = id_map.get(&widget.grid_cell.page_id) {
                widget.grid_cell.page_id = mapped.clone();
            }
        }
        for item in &mut self.items {
            if let Some(mapped) = id_map.get(&item.grid_cell.page_id) {
                item.grid_cell.page_id = mapped.clone();
            }
        }

        let mut new_columns = HashMap::new();
        for (key, value) in std::mem::take(&mut self.saved_page_columns) {
            new_columns.insert(id_map.get(&key).cloned().unwrap_or(key), value);
        }
        self.saved_page_columns = new_columns;
        let mut new_rows = HashMap::new();
        for (key, value) in std::mem::take(&mut self.saved_page_rows) {
            new_rows.insert(id_map.get(&key).cloned().unwrap_or(key), value);
        }
        self.saved_page_rows = new_rows;
    }

    /// Legacy `EnsureNavTabOrder`.
    pub(crate) fn ensure_nav_tab_order(&mut self) {
        let is_tab_widget = |widget_type: DesktopWidgetType| {
            matches!(
                widget_type,
                DesktopWidgetType::Collection
                    | DesktopWidgetType::FileCategories
                    | DesktopWidgetType::FolderMapping
            )
        };
        let mut order: HashSet<String> = self.nav_tab_order.iter().cloned().collect();
        let mut additions = Vec::new();
        for widget in &self.widgets {
            if is_tab_widget(widget.widget_type)
                && !self.is_grouped_collection(widget)
                && !order.contains(&widget.id)
            {
                additions.push(widget.id.clone());
                order.insert(widget.id.clone());
            }
        }
        self.nav_tab_order.extend(additions);
        let valid: HashSet<String> = self
            .widgets
            .iter()
            .filter(|widget| {
                is_tab_widget(widget.widget_type) && !self.is_grouped_collection(widget)
            })
            .map(|widget| widget.id.clone())
            .collect();
        self.nav_tab_order.retain(|id| valid.contains(id));
    }
}

/// Legacy `IsRecycleBinDockEntry`.
fn is_recycle_bin_dock_entry(entry: &DockEntry) -> bool {
    entry.entry_type == DockEntryType::DesktopItem
        && entry
            .reference
            .eq_ignore_ascii_case(crate::constants::DESKTOP_ICON_CLSID_RECYCLE_BIN)
}

impl DesktopApp {
    /// Legacy `IsRecycleBinDockEntry`.
    #[must_use]
    pub(crate) fn is_recycle_bin_dock_entry(&self, entry: &DockEntry) -> bool {
        is_recycle_bin_dock_entry(entry)
    }

    /// Legacy `NormalizeDockRecycleBinPosition`.
    pub(crate) fn normalize_dock_recycle_bin_position(&mut self) {
        crate::dock_folder_rules::stable_normalize(&mut self.dock_entries, |entry| {
            if is_recycle_bin_dock_entry(entry) {
                crate::dock_folder_rules::EntryGroup::Recycle
            } else if entry.entry_type == DockEntryType::FolderMapping {
                crate::dock_folder_rules::EntryGroup::Folder
            } else {
                crate::dock_folder_rules::EntryGroup::Main
            }
        });
    }

    /// Legacy `LoadLayoutSlots`.
    pub(crate) fn load_layout_slots(&mut self) {
        let (load_result, document) = load_document(&self.get_layout_path());
        match load_result.status {
            LoadStatus::Missing => return,
            LoadStatus::Invalid => {
                write_diagnostic_log_entry(
                    &format!("Layout load rejected: {}", load_result.error),
                    DiagnosticLogLevel::Error,
                );
                return;
            }
            LoadStatus::RecoveredBackup => {
                write_diagnostic_log_entry(
                    &format!(
                        "Layout recovered from last-good backup: {}",
                        load_result.error
                    ),
                    DiagnosticLogLevel::Warning,
                );
            }
            LoadStatus::LoadedPrimary => {}
        }

        // Preserve already-enumerated folder entries when reloading the file.
        let mut preserved_entries: HashMap<String, (String, Vec<FolderEntry>)> = HashMap::new();
        for widget in &mut self.widgets {
            if widget.widget_type != DesktopWidgetType::FolderMapping || widget.id.is_empty() {
                continue;
            }
            let entries = std::mem::take(&mut widget.folder_entries);
            preserved_entries.insert(
                to_upper_invariant(&widget.id),
                (widget.source_folder_path.clone(), entries),
            );
        }

        self.layout_records.clear();
        self.widgets.clear();
        self.dock_entries.clear();
        self.saved_page_ids.clear();
        self.saved_page_columns.clear();
        self.saved_page_rows.clear();

        let widget_title_schema_version = document.widget_title_schema_version.unwrap_or(0);
        let has_trusted_title_mode = widget_title_schema_version >= 1;
        let has_trusted_content_options =
            document.widget_content_options_schema_version.unwrap_or(0) >= 1;

        if let Some(monitor) = document.first_page_monitor {
            self.first_page_monitor_id = monitor;
        }
        if let Some(monitor) = document.last_page_monitor {
            self.last_page_monitor_id = monitor;
        }
        if let Some(enabled) = document.dock_enabled {
            self.general_settings.dock_enabled = enabled;
        }
        if let Some(size) = document.item_font_size {
            if (10.0..=24.0).contains(&size) {
                self.item_font_size = size;
            }
        }
        if let Some(weight) = document.item_font_weight {
            if (100.0..=950.0).contains(&weight) {
                self.item_font_weight = weight as i32;
            }
        }
        if let Some(spacing) = document.icon_spacing {
            if (0.5..=2.0).contains(&spacing) {
                self.icon_spacing_scale = spacing;
            }
        }
        self.component_spacing_scale = clamp_component_scale(
            document.component_spacing.unwrap_or(1.0),
            MAXIMUM_COMPONENT_SCALE,
        );
        if let Some(mode) = document.shortcut_arrow_mode {
            self.shortcut_arrow_mode = mode.clamp(0, 2);
        }
        if let Some(enabled) = document.icon_beautify_enabled {
            self.icon_beautify_enabled = enabled;
        }
        if let Some(mode) = document.icon_beautify_mode {
            self.icon_beautify_mode = mode.clamp(0, 1);
        }
        if let Some(opacity) = document.icon_beautify_bg_opacity {
            self.icon_beautify_bg_opacity = opacity.clamp(0.0, 1.0);
        }
        if let Some(enabled) = document.icon_beautify_gradient_enabled {
            self.icon_beautify_gradient_enabled = enabled;
        }
        if let Some(direction) = document.icon_beautify_gradient_direction {
            self.icon_beautify_gradient_direction = direction.clamp(0, 3);
        }
        if let Some(value) = document.icon_beautify_bg_start_r {
            self.icon_beautify_bg_start_r = value.clamp(0.0, 1.0);
        }
        if let Some(value) = document.icon_beautify_bg_start_g {
            self.icon_beautify_bg_start_g = value.clamp(0.0, 1.0);
        }
        if let Some(value) = document.icon_beautify_bg_start_b {
            self.icon_beautify_bg_start_b = value.clamp(0.0, 1.0);
        }
        if let Some(value) = document.icon_beautify_bg_end_r {
            self.icon_beautify_bg_end_r = value.clamp(0.0, 1.0);
        }
        if let Some(value) = document.icon_beautify_bg_end_g {
            self.icon_beautify_bg_end_g = value.clamp(0.0, 1.0);
        }
        if let Some(value) = document.icon_beautify_bg_end_b {
            self.icon_beautify_bg_end_b = value.clamp(0.0, 1.0);
        }

        for page in &document.pages {
            if page.id == DOCK_PAGE_ID {
                continue;
            }
            self.remember_saved_page_id(&page.id);
            if let Some(columns) = page.columns {
                if columns > 0 {
                    self.saved_page_columns.insert(page.id.clone(), columns);
                }
            }
            if let Some(rows) = page.rows {
                if rows > 0 {
                    self.saved_page_rows.insert(page.id.clone(), rows);
                }
            }
        }

        for item in &document.items {
            let mut record = LayoutRecord::default();
            if let (Some(page), Some(column), Some(row)) = (&item.page, item.column, item.row) {
                record.cell = GridCell {
                    page_id: page.clone(),
                    column,
                    row,
                };
                self.remember_saved_page_id(page);
                record.span = crate::types::GridSpan {
                    columns: item.width.max(1),
                    rows: item.height.max(1),
                };
                record.has_grid = true;
                record.legacy_slot = slot_from_cell(&self.grid_pages, &record.cell);
            }
            self.layout_records
                .insert(to_upper_invariant(&item.key), record);
        }

        for saved in &document.widgets {
            let title = saved.title.clone().unwrap_or_default();
            let custom_title = saved.custom_title.clone().unwrap_or_default();
            let title_mode = saved.title_mode.clone().unwrap_or_default();
            let user_renamed = saved.user_renamed.unwrap_or(false);

            let mut widget = DesktopWidget::new();
            widget.id = saved.id.clone();
            widget.widget_type = widget_type_from_json(&saved.kind);
            widget.source_folder_path = saved.source_folder_path.clone();
            widget.package_id = saved.package_id.clone();
            if widget.package_id.is_empty() {
                let script = if saved.script_path.is_empty() {
                    &saved.legacy_script_path
                } else {
                    &saved.script_path
                };
                widget.legacy_script_path = script.clone();
            }
            if widget.package_id.is_empty() && !widget.legacy_script_path.is_empty() {
                if let Some(package) =
                    widget_engine::resolve_legacy_widget_package(&widget.legacy_script_path)
                {
                    widget.package_id = package;
                    widget.legacy_script_path.clear();
                    self.legacy_widget_layout_migration_pending = true;
                }
            }

            if title.is_empty() {
                widget.title = match widget.widget_type {
                    DesktopWidgetType::LuaScript => {
                        let name = WidgetEngine::get_widget_display_name(&widget.package_id);
                        if name.is_empty() {
                            if widget.legacy_script_path.is_empty() {
                                widget.package_id.clone()
                            } else {
                                widget.legacy_script_path.clone()
                            }
                        } else {
                            name
                        }
                    }
                    DesktopWidgetType::Guide => crate::l10n::tr("app.guide.title"),
                    DesktopWidgetType::CollectionGroup => {
                        crate::l10n::tr("widget.collection_group")
                    }
                    DesktopWidgetType::FileGroup => crate::l10n::tr("widget.file_group"),
                    DesktopWidgetType::FileCategories => crate::l10n::tr("widget.desktop_files"),
                    DesktopWidgetType::FolderMapping => crate::l10n::tr("widget.folder_mapping"),
                    DesktopWidgetType::Collection | DesktopWidgetType::Count => {
                        crate::l10n::tr("widget.collection")
                    }
                };
            } else {
                widget.title = title.clone();
            }

            widget.grid_cell = GridCell {
                page_id: saved.page.clone(),
                column: saved.column,
                row: saved.row,
            };
            widget.grid_span = crate::types::GridSpan {
                columns: saved.width.max(1),
                rows: saved.height.max(1),
            };
            widget.auto_collect = saved.auto_collect;
            widget.list_mode = saved.list_mode;
            widget.date_headers = if widget.widget_type == DesktopWidgetType::CollectionGroup {
                false
            } else {
                saved.date_headers
            };
            if widget.widget_type == DesktopWidgetType::FileCategories
                && !has_trusted_content_options
            {
                widget.show_file_categories = true;
                widget.show_search_box = true;
            } else {
                widget.show_file_categories = saved.show_file_categories;
                widget.show_search_box = saved.show_search_box;
            }
            widget.show_on_hover_only = saved.show_on_hover_only;
            widget.privacy_mode = saved.privacy_mode;
            widget.style = saved.style.clone();
            widget.scroll_container_mode = saved.scroll_container_mode;
            widget.keep_when_desktop_hidden = saved.keep_when_desktop_hidden;
            widget.show_title = saved
                .show_title
                .unwrap_or(widget.widget_type != DesktopWidgetType::LuaScript);
            widget.bottom_bar_hover = saved.bottom_bar_hover.unwrap_or(matches!(
                widget.widget_type,
                DesktopWidgetType::Collection
                    | DesktopWidgetType::LuaScript
                    | DesktopWidgetType::Guide
            ));

            if has_trusted_title_mode && saved.title_mode.is_some() {
                if title_mode == "custom" {
                    widget.custom_title = if saved.custom_title.is_some() {
                        custom_title.clone()
                    } else {
                        title.clone()
                    };
                    widget.title = widget.custom_title.clone();
                } else {
                    widget.custom_title.clear();
                }
            } else if saved.user_renamed.is_some() && user_renamed {
                widget.custom_title = if saved.custom_title.is_some() {
                    custom_title
                } else {
                    title
                };
                widget.title = widget.custom_title.clone();
            } else if !widget.title.is_empty() {
                let default_key = match widget.widget_type {
                    DesktopWidgetType::Collection => Some("widget.collection"),
                    DesktopWidgetType::CollectionGroup => Some("widget.collection_group"),
                    DesktopWidgetType::FileGroup => Some("widget.file_group"),
                    DesktopWidgetType::FileCategories => Some("widget.desktop_files"),
                    DesktopWidgetType::Guide => Some("app.guide.title"),
                    DesktopWidgetType::LuaScript => None,
                    DesktopWidgetType::FolderMapping | DesktopWidgetType::Count => None,
                };
                let uses_default_title = match default_key {
                    Some(key) => crate::l10n::is_translation_value(key, &widget.title),
                    None if widget.widget_type == DesktopWidgetType::LuaScript => {
                        WidgetEngine::is_widget_default_name(&widget.package_id, &widget.title)
                    }
                    None => false,
                };
                if !uses_default_title {
                    widget.custom_title = widget.title.clone();
                } else if widget.widget_type == DesktopWidgetType::LuaScript
                    && widget.title != WidgetEngine::get_widget_display_name(&widget.package_id)
                {
                    widget.script_title = widget.title.clone();
                }
            }
            widget.user_renamed = !widget.custom_title.is_empty();
            if widget.custom_title.is_empty()
                && widget.widget_type == DesktopWidgetType::LuaScript
                && widget.script_title.is_empty()
                && !widget.title.is_empty()
                && !WidgetEngine::is_widget_default_name(&widget.package_id, &widget.title)
            {
                widget.script_title = widget.title.clone();
            }
            widget.scroll_offset = saved.scroll_offset.max(0);
            widget.tab_scroll_offset = saved.tab_scroll_offset.max(0);
            widget.folder_sort_mode =
                crate::folder_sort_rules::normalize_mode(saved.folder_sort_mode);
            widget.folder_sort_ascending = saved.folder_sort_ascending;
            widget.active_category_id = saved.active_category.clone();
            widget.item_keys = saved
                .items
                .iter()
                .map(|key| to_upper_invariant(key))
                .filter(|key| !key.is_empty())
                .collect();
            widget.child_widget_ids = saved.child_widgets.clone();
            self.configure_widget_grid_limits(&mut widget);

            let mut seen = HashSet::new();
            widget.item_keys.retain(|key| seen.insert(key.clone()));

            let widget_id = widget.id.clone();
            let source_folder = widget.source_folder_path.clone();
            let is_folder_mapping = widget.widget_type == DesktopWidgetType::FolderMapping;
            self.widgets.push(widget);
            if is_folder_mapping && !source_folder.is_empty() {
                let key = to_upper_invariant(&widget_id);
                if let Some(entry) = preserved_entries.get(&key) {
                    if entry.0.eq_ignore_ascii_case(&source_folder) {
                        if let Some(index) = self.find_widget_index_by_id(&widget_id) {
                            self.widgets[index].folder_entries = entry.1.clone();
                        }
                        preserved_entries.remove(&key);
                    }
                }
                if let Some(index) = self.find_widget_index_by_id(&widget_id) {
                    self.enumerate_folder_mapping_entries(index, true);
                }
            }
        }

        // Normalize grouped-widget membership after every referenced widget is loaded.
        {
            let mut claimed_collections = HashSet::new();
            let mut claimed_file_sources = HashSet::new();
            for index in 0..self.widgets.len() {
                let widget_type = self.widgets[index].widget_type;
                if widget_type == DesktopWidgetType::CollectionGroup {
                    let mut valid = Vec::new();
                    for child in self.widgets[index].child_widget_ids.clone() {
                        let Some(child_index) = self.find_widget_index_by_id(&child) else {
                            continue;
                        };
                        if self.widgets[child_index].widget_type != DesktopWidgetType::Collection
                            || !claimed_collections.insert(child.clone())
                        {
                            continue;
                        }
                        valid.push(child);
                    }
                    self.widgets[index].child_widget_ids = valid;
                    self.widgets[index].active_category_id = resolve_active_item(
                        &self.widgets[index].child_widget_ids,
                        &self.widgets[index].active_category_id,
                    );
                    continue;
                }
                if widget_type == DesktopWidgetType::FileGroup {
                    let mut valid = Vec::new();
                    for child in self.widgets[index].child_widget_ids.clone() {
                        let Some(child_index) = self.find_widget_index_by_id(&child) else {
                            continue;
                        };
                        let child_type = self.widgets[child_index].widget_type;
                        if !matches!(
                            child_type,
                            DesktopWidgetType::FileCategories | DesktopWidgetType::FolderMapping
                        ) || !claimed_file_sources.insert(child.clone())
                        {
                            continue;
                        }
                        valid.push(child);
                    }
                    self.widgets[index].child_widget_ids = valid;
                    self.widgets[index].active_category_id = resolve_active_item(
                        &self.widgets[index].child_widget_ids,
                        &self.widgets[index].active_category_id,
                    );
                    continue;
                }
                self.widgets[index].child_widget_ids.clear();
            }
        }

        // Widget-owned items need layout records too.
        let widget_cells: Vec<(Vec<String>, GridCell)> = self
            .widgets
            .iter()
            .map(|widget| (widget.item_keys.clone(), widget.grid_cell.clone()))
            .collect();
        for (keys, cell) in widget_cells {
            for key in keys {
                let upper = to_upper_invariant(&key);
                if !self.layout_records.contains_key(&upper) {
                    self.layout_records.insert(
                        upper,
                        LayoutRecord {
                            cell: cell.clone(),
                            span: crate::types::GridSpan {
                                columns: 1,
                                rows: 1,
                            },
                            has_grid: true,
                            legacy_slot: slot_from_cell(&self.grid_pages, &cell),
                        },
                    );
                }
            }
        }

        for saved in &document.dock_entries {
            let entry_type = match saved.kind.as_str() {
                "collection" => DockEntryType::Collection,
                "folderMapping" => DockEntryType::FolderMapping,
                _ => DockEntryType::DesktopItem,
            };
            let reference = if entry_type == DockEntryType::DesktopItem {
                to_upper_invariant(&saved.reference)
            } else {
                saved.reference.clone()
            };
            if reference.is_empty()
                || (entry_type == DockEntryType::DesktopItem
                    && crate::shell_item_visibility::is_always_hidden(&reference))
            {
                continue;
            }
            self.dock_entries.push(DockEntry {
                entry_type,
                reference,
                keep_on_desktop: saved.keep_on_desktop,
                selected: false,
                folder_sort_mode: crate::folder_sort_rules::normalize_mode(saved.folder_sort_mode),
                folder_sort_ascending: saved.folder_sort_ascending,
                folder_item_keys: saved.folder_items.clone(),
            });
        }

        let mut dock_index = 0;
        while dock_index < self.dock_entries.len() {
            let entry_type = self.dock_entries[dock_index].entry_type;
            if !matches!(
                entry_type,
                DockEntryType::Collection | DockEntryType::FolderMapping
            ) {
                dock_index += 1;
                continue;
            }
            let reference = self.dock_entries[dock_index].reference.clone();
            let Some(widget_index) = self.find_widget_index_by_id(&reference) else {
                self.dock_entries.remove(dock_index);
                continue;
            };
            if entry_type == DockEntryType::FolderMapping {
                for group in &mut self.widgets {
                    if group.widget_type != DesktopWidgetType::FileGroup {
                        continue;
                    }
                    group.child_widget_ids.retain(|id| id != &reference);
                    group.active_category_id =
                        resolve_active_item(&group.child_widget_ids, &group.active_category_id);
                }
                dock_index += 1;
                continue;
            }
            if self.is_grouped_widget(&self.widgets[widget_index]) {
                self.dock_entries.remove(dock_index);
                continue;
            }
            dock_index += 1;
        }

        self.normalize_dock_recycle_bin_position();

        // Dock entries are not desktop pages: migrate legacy pseudo-pages.
        let mut legacy_dock_page_candidates = HashSet::new();
        for index in 0..self.dock_entries.len() {
            let entry_type = self.dock_entries[index].entry_type;
            if matches!(
                entry_type,
                DockEntryType::Collection | DockEntryType::FolderMapping
            ) {
                self.dock_entries[index].keep_on_desktop = false;
                let reference = self.dock_entries[index].reference.clone();
                let Some(widget_index) = self.find_widget_index_by_id(&reference) else {
                    continue;
                };
                let page_id = self.widgets[widget_index].grid_cell.page_id.clone();
                if !page_id.is_empty() && page_id != DOCK_PAGE_ID {
                    legacy_dock_page_candidates.insert(page_id);
                }
                self.widgets[widget_index].grid_cell = GridCell {
                    page_id: DOCK_PAGE_ID.to_owned(),
                    column: 0,
                    row: 0,
                };
                let keys = self.widgets[widget_index].item_keys.clone();
                for key in keys {
                    if let Some(record) = self.layout_records.get_mut(&to_upper_invariant(&key)) {
                        if !record.cell.page_id.is_empty() && record.cell.page_id != DOCK_PAGE_ID {
                            legacy_dock_page_candidates.insert(record.cell.page_id.clone());
                        }
                        record.cell = GridCell {
                            page_id: DOCK_PAGE_ID.to_owned(),
                            column: 0,
                            row: 0,
                        };
                        record.span = crate::types::GridSpan {
                            columns: 1,
                            rows: 1,
                        };
                        record.has_grid = true;
                    }
                }
                continue;
            }

            if self.dock_entries[index].keep_on_desktop {
                continue;
            }
            let key = to_upper_invariant(&self.dock_entries[index].reference);
            if let Some(record) = self.layout_records.get_mut(&key) {
                if !record.cell.page_id.is_empty() && record.cell.page_id != DOCK_PAGE_ID {
                    legacy_dock_page_candidates.insert(record.cell.page_id.clone());
                }
                record.cell = GridCell {
                    page_id: DOCK_PAGE_ID.to_owned(),
                    column: 0,
                    row: 0,
                };
                record.span = crate::types::GridSpan {
                    columns: 1,
                    rows: 1,
                };
                record.has_grid = true;
            }
        }

        let widget_owned_keys: HashSet<String> = self
            .widgets
            .iter()
            .flat_map(|widget| widget.item_keys.iter())
            .map(|key| to_upper_invariant(key))
            .collect();
        for candidate in legacy_dock_page_candidates {
            if candidate.is_empty() || candidate == DOCK_PAGE_ID {
                continue;
            }
            let mut has_desktop_content = self
                .widgets
                .iter()
                .any(|widget| widget.grid_cell.page_id == candidate);
            if !has_desktop_content {
                has_desktop_content = self.layout_records.iter().any(|(key, record)| {
                    !widget_owned_keys.contains(key)
                        && record.has_grid
                        && record.cell.page_id == candidate
                });
            }
            if has_desktop_content {
                continue;
            }
            self.saved_page_ids.retain(|id| id != &candidate);
            self.saved_page_columns.remove(&candidate);
            self.saved_page_rows.remove(&candidate);
        }

        self.nav_tab_order = document.nav_tab_order.clone();
        self.ensure_nav_tab_order();
        self.normalize_page_ids();
    }

    /// Legacy `SaveLayoutSlots`.
    pub(crate) fn save_layout_slots(&mut self) {
        self.layout_records.clear();
        let mut remembered_pages = Vec::new();
        let mut fresh_records = Vec::new();
        for item in &self.items {
            if !item.parsing_name.is_empty() {
                remembered_pages.push(item.grid_cell.page_id.clone());
                fresh_records.push((
                    item.layout_key.clone(),
                    LayoutRecord {
                        cell: item.grid_cell.clone(),
                        span: item.grid_span,
                        has_grid: true,
                        legacy_slot: item.slot,
                    },
                ));
            }
        }
        for page_id in remembered_pages {
            self.remember_saved_page_id(&page_id);
        }
        self.layout_records.extend(fresh_records);

        for page in &self.grid_pages {
            self.saved_page_columns
                .insert(page.id.clone(), page.columns);
            self.saved_page_rows.insert(page.id.clone(), page.rows);
        }

        let mut pages_to_write: Vec<String> = self
            .saved_page_ids
            .iter()
            .filter(|id| !id.is_empty() && id.as_str() != DOCK_PAGE_ID)
            .cloned()
            .collect();
        if pages_to_write.is_empty() {
            if let Some(first) = self.get_first_page_grid_page() {
                pages_to_write.push(first.id.clone());
            }
        }

        let mut sorted: Vec<&crate::types::DesktopItem> = self.items.iter().collect();
        sorted.sort_by(|a, b| {
            a.grid_cell
                .page_id
                .cmp(&b.grid_cell.page_id)
                .then(a.grid_cell.column.cmp(&b.grid_cell.column))
                .then(a.grid_cell.row.cmp(&b.grid_cell.row))
        });

        let mut file = String::new();
        let _ = write!(
            file,
            "{{\n  \"layoutSchemaVersion\": 1\
             ,\n  \"widgetTitleSchemaVersion\": 1\
             ,\n  \"widgetContentOptionsSchemaVersion\": 1\
             ,\n  \"firstPageMonitor\": \"{}\"\
             ,\n  \"lastPageMonitor\": \"{}\"\
             ,\n  \"dockEnabled\": {}\
             ,\n  \"itemFontSize\": {}\
             ,\n  \"itemFontWeight\": {}\
             ,\n  \"iconSpacing\": {}\
             ,\n  \"componentSpacing\": {}\
             ,\n  \"shortcutArrowMode\": {}\
             ,\n  \"iconBeautifyEnabled\": {}\
             ,\n  \"iconBeautifyMode\": {}\
             ,\n  \"iconBeautifyBgOpacity\": {}\
             ,\n  \"iconBeautifyGradientEnabled\": {}\
             ,\n  \"iconBeautifyGradientDirection\": {}\
             ,\n  \"iconBeautifyBgStartR\": {}\
             ,\n  \"iconBeautifyBgStartG\": {}\
             ,\n  \"iconBeautifyBgStartB\": {}\
             ,\n  \"iconBeautifyBgEndR\": {}\
             ,\n  \"iconBeautifyBgEndG\": {}\
             ,\n  \"iconBeautifyBgEndB\": {}\
             ,\n  \"pages\": [\n",
            json_escape_utf8(&self.first_page_monitor_id),
            json_escape_utf8(&self.last_page_monitor_id),
            self.general_settings.dock_enabled,
            self.item_font_size,
            self.item_font_weight,
            self.icon_spacing_scale,
            self.component_spacing_scale,
            self.shortcut_arrow_mode,
            self.icon_beautify_enabled,
            self.icon_beautify_mode,
            self.icon_beautify_bg_opacity,
            self.icon_beautify_gradient_enabled,
            self.icon_beautify_gradient_direction,
            self.icon_beautify_bg_start_r,
            self.icon_beautify_bg_start_g,
            self.icon_beautify_bg_start_b,
            self.icon_beautify_bg_end_r,
            self.icon_beautify_bg_end_g,
            self.icon_beautify_bg_end_b,
        );
        for (index, page_id) in pages_to_write.iter().enumerate() {
            let page = self.grid_pages.iter().find(|page| &page.id == page_id);
            let (monitor, mut columns, mut rows) = match page {
                Some(page) => (page.monitor_id.clone(), page.columns, page.rows),
                None => (String::new(), 0, 0),
            };
            if page.is_none() {
                columns = *self.saved_page_columns.get(page_id).unwrap_or(&columns);
                rows = *self.saved_page_rows.get(page_id).unwrap_or(&rows);
            }
            let _ =
                write!(
                file,
                "    {{ \"id\": \"{}\", \"monitor\": \"{}\", \"columns\": {}, \"rows\": {} }}{}",
                json_escape_utf8(page_id),
                json_escape_utf8(&monitor),
                columns.max(1),
                rows.max(1),
                if index + 1 == pages_to_write.len() { "\n" } else { ",\n" }
            );
        }
        file.push_str("  ],\n  \"items\": [\n");

        let widget_owned_keys: HashSet<String> = self
            .widgets
            .iter()
            .flat_map(|widget| widget.item_keys.iter())
            .filter(|key| !key.is_empty())
            .map(|key| to_upper_invariant(key))
            .collect();
        let mut first_item = true;
        for item in &sorted {
            if widget_owned_keys.contains(&to_upper_invariant(&item.layout_key)) {
                continue;
            }
            if !first_item {
                file.push_str(",\n");
            }
            first_item = false;
            let _ = write!(
                file,
                "    {{ \"key\": \"{}\", \"page\": \"{}\", \"x\": {}, \"y\": {}, \"w\": {}, \"h\": {}, \"slot\": {} }}",
                json_escape_utf8(&item.layout_key),
                json_escape_utf8(&item.grid_cell.page_id),
                item.grid_cell.column,
                item.grid_cell.row,
                item.grid_span.columns.max(1),
                item.grid_span.rows.max(1),
                item.slot
            );
        }
        if !first_item {
            file.push('\n');
        }
        file.push_str("  ],\n  \"widgets\": [\n");
        for (index, widget) in self.widgets.iter().enumerate() {
            let has_custom_title = !widget.custom_title.is_empty();
            let _ = write!(
                file,
                "    {{ \"id\": \"{}\", \"type\": \"{}\", \"title\": \"{}\", \"titleMode\": \"{}\", \"customTitle\": \"{}\", \"sourceFolderPath\": \"{}\", \"packageId\": \"{}\", \"legacyScriptPath\": \"{}\", \"activeCategory\": \"{}\", \"page\": \"{}\", \"x\": {}, \"y\": {}, \"w\": {}, \"h\": {}, \"autoCollect\": {}, \"listMode\": {}, \"dateHeaders\": {}, \"showFileCategories\": {}, \"showSearchBox\": {}, \"showOnHoverOnly\": {}, \"privacyMode\": {}, \"scrollContainerMode\": {}, \"keepWhenDesktopHidden\": {}, \"showTitle\": {}, \"bottomBarHover\": {}, \"userRenamed\": {}, \"scrollOffset\": {}, \"tabScrollOffset\": {}, \"folderSortMode\": {}, \"folderSortAscending\": {}, \"items\": [",
                json_escape_utf8(&widget.id),
                widget_type_to_json(widget.widget_type),
                json_escape_utf8(&widget.title),
                if has_custom_title { "custom" } else { "auto" },
                json_escape_utf8(&widget.custom_title),
                json_escape_utf8(&widget.source_folder_path),
                json_escape_utf8(&widget.package_id),
                json_escape_utf8(&widget.legacy_script_path),
                json_escape_utf8(&widget.active_category_id),
                json_escape_utf8(&widget.grid_cell.page_id),
                widget.grid_cell.column,
                widget.grid_cell.row,
                widget.grid_span.columns.max(1),
                widget.grid_span.rows.max(1),
                widget.auto_collect,
                widget.list_mode,
                widget.date_headers,
                widget.show_file_categories,
                widget.show_search_box,
                widget.show_on_hover_only,
                widget.privacy_mode,
                widget.scroll_container_mode,
                widget.keep_when_desktop_hidden,
                widget.show_title,
                widget.bottom_bar_hover,
                has_custom_title,
                widget.scroll_offset.max(0),
                widget.tab_scroll_offset.max(0),
                crate::folder_sort_rules::normalize_mode(widget.folder_sort_mode),
                widget.folder_sort_ascending,
            );
            for (key_index, key) in widget.item_keys.iter().enumerate() {
                let _ = write!(file, "\"{}\"", json_escape_utf8(key));
                if key_index + 1 != widget.item_keys.len() {
                    file.push_str(", ");
                }
            }
            file.push_str("], \"childWidgets\": [");
            for (child_index, child) in widget.child_widget_ids.iter().enumerate() {
                let _ = write!(file, "\"{}\"", json_escape_utf8(child));
                if child_index + 1 != widget.child_widget_ids.len() {
                    file.push_str(", ");
                }
            }
            file.push(']');
            if !widget.style.is_empty() {
                let mut style_json = String::new();
                widget.style.write_json_fields(&mut style_json);
                let _ = write!(file, ", \"style\": {{{style_json}}}");
            }
            file.push_str(" }");
            file.push_str(if index + 1 == self.widgets.len() {
                "\n"
            } else {
                ",\n"
            });
        }
        file.push_str("  ],\n  \"dockEntries\": [\n");
        for (index, entry) in self.dock_entries.iter().enumerate() {
            let kind = match entry.entry_type {
                DockEntryType::Collection => "collection",
                DockEntryType::FolderMapping => "folderMapping",
                DockEntryType::DesktopItem => "item",
            };
            let _ = write!(
                file,
                "    {{ \"type\": \"{}\", \"ref\": \"{}\", \"keepOnDesktop\": {}, \"folderSortMode\": {}, \"folderSortAscending\": {}, \"folderItems\": [",
                kind,
                json_escape_utf8(&entry.reference),
                entry.keep_on_desktop,
                crate::folder_sort_rules::normalize_mode(entry.folder_sort_mode),
                entry.folder_sort_ascending,
            );
            for (key_index, key) in entry.folder_item_keys.iter().enumerate() {
                let _ = write!(file, "\"{}\"", json_escape_utf8(key));
                if key_index + 1 != entry.folder_item_keys.len() {
                    file.push_str(", ");
                }
            }
            file.push_str("] }");
            file.push_str(if index + 1 == self.dock_entries.len() {
                "\n"
            } else {
                ",\n"
            });
        }
        file.push_str("  ],\n  \"navTabOrder\": [");
        for (index, id) in self.nav_tab_order.iter().enumerate() {
            let _ = write!(file, "\"{}\"", json_escape_utf8(id));
            if index + 1 != self.nav_tab_order.len() {
                file.push_str(", ");
            }
        }
        file.push_str("]\n}\n");

        if let Err(error) = save_document(&self.get_layout_path(), &file) {
            write_diagnostic_log_entry(
                &format!("Layout save failed: {error}"),
                DiagnosticLogLevel::Error,
            );
        }
    }
}
