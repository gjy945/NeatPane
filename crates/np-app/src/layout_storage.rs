//! Port of the legacy `src/layout_storage.h/.cpp`.
//!
//! Strict schema for `NeatPane.layout.json` plus backup recovery through the
//! `.last-good` sibling file.

use std::path::{Path, PathBuf};

use crate::atomic_file;
use crate::json_value::{parse_json, JsonValue};

pub const CURRENT_SCHEMA_VERSION: i32 = 1;

#[derive(Clone, Debug, Default)]
pub struct PageRecord {
    pub id: String,
    pub columns: Option<i32>,
    pub rows: Option<i32>,
}

#[derive(Clone, Debug)]
pub struct ItemRecord {
    pub key: String,
    pub page: Option<String>,
    pub column: Option<i32>,
    pub row: Option<i32>,
    pub width: i32,
    pub height: i32,
}

impl Default for ItemRecord {
    fn default() -> Self {
        Self {
            key: String::new(),
            page: None,
            column: None,
            row: None,
            width: 1,
            height: 1,
        }
    }
}

#[derive(Clone, Debug)]
pub struct WidgetRecord {
    pub id: String,
    pub page: String,
    pub column: i32,
    pub row: i32,
    pub width: i32,
    pub height: i32,
    pub kind: String,
    pub title: Option<String>,
    pub custom_title: Option<String>,
    pub title_mode: Option<String>,
    pub source_folder_path: String,
    pub package_id: String,
    pub script_path: String,
    pub legacy_script_path: String,
    pub active_category: String,
    pub scroll_offset: i32,
    pub tab_scroll_offset: i32,
    pub folder_sort_mode: i32,
    pub folder_sort_ascending: bool,
    pub auto_collect: bool,
    pub list_mode: bool,
    pub date_headers: bool,
    pub show_file_categories: bool,
    pub show_search_box: bool,
    pub show_on_hover_only: bool,
    pub privacy_mode: bool,
    pub scroll_container_mode: bool,
    pub keep_when_desktop_hidden: bool,
    pub show_title: Option<bool>,
    pub bottom_bar_hover: Option<bool>,
    pub user_renamed: Option<bool>,
    pub style: crate::personalization::WidgetStyle,
    pub items: Vec<String>,
    pub child_widgets: Vec<String>,
}

impl Default for WidgetRecord {
    fn default() -> Self {
        Self {
            id: String::new(),
            page: String::new(),
            column: 0,
            row: 0,
            width: 1,
            height: 1,
            kind: String::new(),
            title: None,
            custom_title: None,
            title_mode: None,
            source_folder_path: String::new(),
            package_id: String::new(),
            script_path: String::new(),
            legacy_script_path: String::new(),
            active_category: String::new(),
            scroll_offset: 0,
            tab_scroll_offset: 0,
            folder_sort_mode: -1,
            folder_sort_ascending: true,
            auto_collect: false,
            list_mode: false,
            date_headers: false,
            show_file_categories: false,
            show_search_box: false,
            show_on_hover_only: false,
            privacy_mode: false,
            scroll_container_mode: false,
            keep_when_desktop_hidden: false,
            show_title: None,
            bottom_bar_hover: None,
            user_renamed: None,
            style: crate::personalization::WidgetStyle::default(),
            items: Vec::new(),
            child_widgets: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct DockRecord {
    pub kind: String,
    pub reference: String,
    pub keep_on_desktop: bool,
    pub folder_sort_mode: i32,
    pub folder_sort_ascending: bool,
    pub folder_items: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Document {
    pub source_schema_version: i32,
    pub schema_version: i32,
    pub widget_title_schema_version: Option<i32>,
    pub widget_content_options_schema_version: Option<i32>,
    pub first_page_monitor: Option<String>,
    pub last_page_monitor: Option<String>,
    pub dock_enabled: Option<bool>,
    pub item_font_size: Option<f32>,
    pub item_font_weight: Option<f32>,
    pub icon_spacing: Option<f32>,
    pub component_spacing: Option<f32>,
    pub shortcut_arrow_mode: Option<i32>,
    pub icon_beautify_enabled: Option<bool>,
    pub icon_beautify_mode: Option<i32>,
    pub icon_beautify_bg_opacity: Option<f32>,
    pub icon_beautify_gradient_enabled: Option<bool>,
    pub icon_beautify_gradient_direction: Option<i32>,
    pub icon_beautify_bg_start_r: Option<f32>,
    pub icon_beautify_bg_start_g: Option<f32>,
    pub icon_beautify_bg_start_b: Option<f32>,
    pub icon_beautify_bg_end_r: Option<f32>,
    pub icon_beautify_bg_end_g: Option<f32>,
    pub icon_beautify_bg_end_b: Option<f32>,
    pub pages: Vec<PageRecord>,
    pub items: Vec<ItemRecord>,
    pub widgets: Vec<WidgetRecord>,
    pub dock_entries: Vec<DockRecord>,
    pub nav_tab_order: Vec<String>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            source_schema_version: 0,
            schema_version: CURRENT_SCHEMA_VERSION,
            widget_title_schema_version: None,
            widget_content_options_schema_version: None,
            first_page_monitor: None,
            last_page_monitor: None,
            dock_enabled: None,
            item_font_size: None,
            item_font_weight: None,
            icon_spacing: None,
            component_spacing: None,
            shortcut_arrow_mode: None,
            icon_beautify_enabled: None,
            icon_beautify_mode: None,
            icon_beautify_bg_opacity: None,
            icon_beautify_gradient_enabled: None,
            icon_beautify_gradient_direction: None,
            icon_beautify_bg_start_r: None,
            icon_beautify_bg_start_g: None,
            icon_beautify_bg_start_b: None,
            icon_beautify_bg_end_r: None,
            icon_beautify_bg_end_g: None,
            icon_beautify_bg_end_b: None,
            pages: Vec::new(),
            items: Vec::new(),
            widgets: Vec::new(),
            dock_entries: Vec::new(),
            nav_tab_order: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LoadStatus {
    #[default]
    Missing,
    LoadedPrimary,
    RecoveredBackup,
    Invalid,
}

#[derive(Clone, Debug, Default)]
pub struct LoadResult {
    pub status: LoadStatus,
    pub error: String,
}

fn fail(path: &str, expectation: &str) -> String {
    format!("{path} {expectation}")
}

fn decode_integer(value: &JsonValue, output: &mut i32) -> bool {
    if !value.is_number()
        || !value.number.is_finite()
        || value.number.trunc() != value.number
        || value.number < f64::from(i32::MIN)
        || value.number > f64::from(i32::MAX)
    {
        return false;
    }
    *output = value.number as i32;
    true
}

fn decode_float(value: &JsonValue, output: &mut f32) -> bool {
    if !value.is_number()
        || !value.number.is_finite()
        || value.number < -f64::from(f32::MAX)
        || value.number > f64::from(f32::MAX)
    {
        return false;
    }
    *output = value.number as f32;
    true
}

fn read_required_string(
    object: &JsonValue,
    name: &str,
    path: &str,
    output: &mut String,
) -> Result<(), String> {
    let Some(value) = object.find(name) else {
        return Err(fail(path, "is required"));
    };
    if !value.is_string() {
        return Err(fail(path, "must be a string"));
    }
    output.clone_from(&value.string);
    Ok(())
}

fn read_string(
    object: &JsonValue,
    name: &str,
    path: &str,
    output: &mut String,
) -> Result<(), String> {
    let Some(value) = object.find(name) else {
        return Ok(());
    };
    if !value.is_string() {
        return Err(fail(path, "must be a string"));
    }
    output.clone_from(&value.string);
    Ok(())
}

fn read_optional_string(
    object: &JsonValue,
    name: &str,
    path: &str,
    output: &mut Option<String>,
) -> Result<(), String> {
    let Some(value) = object.find(name) else {
        return Ok(());
    };
    if !value.is_string() {
        return Err(fail(path, "must be a string"));
    }
    *output = Some(value.string.clone());
    Ok(())
}

fn read_required_integer(
    object: &JsonValue,
    name: &str,
    path: &str,
    output: &mut i32,
) -> Result<(), String> {
    let Some(value) = object.find(name) else {
        return Err(fail(path, "is required"));
    };
    if !decode_integer(value, output) {
        return Err(fail(path, "must be an integer"));
    }
    Ok(())
}

fn read_integer(
    object: &JsonValue,
    name: &str,
    path: &str,
    output: &mut i32,
) -> Result<(), String> {
    let Some(value) = object.find(name) else {
        return Ok(());
    };
    if !decode_integer(value, output) {
        return Err(fail(path, "must be an integer"));
    }
    Ok(())
}

fn read_optional_integer(
    object: &JsonValue,
    name: &str,
    path: &str,
    output: &mut Option<i32>,
) -> Result<(), String> {
    let Some(value) = object.find(name) else {
        return Ok(());
    };
    let mut decoded = 0;
    if !decode_integer(value, &mut decoded) {
        return Err(fail(path, "must be an integer"));
    }
    *output = Some(decoded);
    Ok(())
}

fn read_optional_float(
    object: &JsonValue,
    name: &str,
    path: &str,
    output: &mut Option<f32>,
) -> Result<(), String> {
    let Some(value) = object.find(name) else {
        return Ok(());
    };
    let mut decoded = 0.0f32;
    if !decode_float(value, &mut decoded) {
        return Err(fail(path, "must be a finite number"));
    }
    *output = Some(decoded);
    Ok(())
}

fn read_boolean(
    object: &JsonValue,
    name: &str,
    path: &str,
    output: &mut bool,
) -> Result<(), String> {
    let Some(value) = object.find(name) else {
        return Ok(());
    };
    if !value.is_boolean() {
        return Err(fail(path, "must be a boolean"));
    }
    *output = value.boolean;
    Ok(())
}

fn read_optional_boolean(
    object: &JsonValue,
    name: &str,
    path: &str,
    output: &mut Option<bool>,
) -> Result<(), String> {
    let Some(value) = object.find(name) else {
        return Ok(());
    };
    if !value.is_boolean() {
        return Err(fail(path, "must be a boolean"));
    }
    *output = Some(value.boolean);
    Ok(())
}

fn read_optional_root_boolean(
    object: &JsonValue,
    name: &str,
    output: &mut Option<bool>,
) -> Result<(), String> {
    read_optional_boolean(object, name, name, output)
}

fn read_string_array(
    object: &JsonValue,
    name: &str,
    path: &str,
    output: &mut Vec<String>,
) -> Result<(), String> {
    let Some(value) = object.find(name) else {
        return Ok(());
    };
    if !value.is_array() {
        return Err(fail(path, "must be an array"));
    }
    output.clear();
    output.reserve(value.array.len());
    for (index, item) in value.array.iter().enumerate() {
        if !item.is_string() {
            return Err(fail(&format!("{path}[{index}]"), "must be a string"));
        }
        output.push(item.string.clone());
    }
    Ok(())
}

fn read_object_array<'a>(
    root: &'a JsonValue,
    name: &str,
) -> Result<Option<&'a [JsonValue]>, String> {
    let Some(value) = root.find(name) else {
        return Ok(None);
    };
    if !value.is_array() {
        return Err(fail(name, "must be an array"));
    }
    for (index, item) in value.array.iter().enumerate() {
        if !item.is_object() {
            return Err(fail(&format!("{name}[{index}]"), "must be an object"));
        }
    }
    Ok(Some(&value.array))
}

fn decode_pages(root: &JsonValue, document: &mut Document) -> Result<(), String> {
    let Some(pages) = read_object_array(root, "pages")? else {
        return Ok(());
    };
    document.pages.reserve(pages.len());
    for (index, object) in pages.iter().enumerate() {
        let path = format!("pages[{index}]");
        let mut record = PageRecord::default();
        read_required_string(object, "id", &format!("{path}.id"), &mut record.id)?;
        read_optional_integer(
            object,
            "columns",
            &format!("{path}.columns"),
            &mut record.columns,
        )?;
        read_optional_integer(object, "rows", &format!("{path}.rows"), &mut record.rows)?;
        document.pages.push(record);
    }
    Ok(())
}

fn decode_items(root: &JsonValue, document: &mut Document) -> Result<(), String> {
    let Some(items) = read_object_array(root, "items")? else {
        return Ok(());
    };
    document.items.reserve(items.len());
    for (index, object) in items.iter().enumerate() {
        let path = format!("items[{index}]");
        let mut record = ItemRecord::default();
        read_required_string(object, "key", &format!("{path}.key"), &mut record.key)?;
        read_optional_string(object, "page", &format!("{path}.page"), &mut record.page)?;
        read_optional_integer(object, "x", &format!("{path}.x"), &mut record.column)?;
        read_optional_integer(object, "y", &format!("{path}.y"), &mut record.row)?;
        read_integer(object, "w", &format!("{path}.w"), &mut record.width)?;
        read_integer(object, "h", &format!("{path}.h"), &mut record.height)?;
        let grid_parts = usize::from(record.page.is_some())
            + usize::from(record.column.is_some())
            + usize::from(record.row.is_some());
        if grid_parts != 0 && grid_parts != 3 {
            return Err(fail(&path, "must provide page, x, and y together"));
        }
        document.items.push(record);
    }
    Ok(())
}

fn decode_widgets(root: &JsonValue, document: &mut Document) -> Result<(), String> {
    let Some(widgets) = read_object_array(root, "widgets")? else {
        return Ok(());
    };
    document.widgets.reserve(widgets.len());
    for (index, object) in widgets.iter().enumerate() {
        let path = format!("widgets[{index}]");
        let mut record = WidgetRecord::default();
        read_required_string(object, "id", &format!("{path}.id"), &mut record.id)?;
        read_required_string(object, "page", &format!("{path}.page"), &mut record.page)?;
        read_required_integer(object, "x", &format!("{path}.x"), &mut record.column)?;
        read_required_integer(object, "y", &format!("{path}.y"), &mut record.row)?;
        read_integer(object, "w", &format!("{path}.w"), &mut record.width)?;
        read_integer(object, "h", &format!("{path}.h"), &mut record.height)?;
        read_string(object, "type", &format!("{path}.type"), &mut record.kind)?;
        read_optional_string(object, "title", &format!("{path}.title"), &mut record.title)?;
        read_optional_string(
            object,
            "customTitle",
            &format!("{path}.customTitle"),
            &mut record.custom_title,
        )?;
        read_optional_string(
            object,
            "titleMode",
            &format!("{path}.titleMode"),
            &mut record.title_mode,
        )?;
        read_string(
            object,
            "sourceFolderPath",
            &format!("{path}.sourceFolderPath"),
            &mut record.source_folder_path,
        )?;
        read_string(
            object,
            "packageId",
            &format!("{path}.packageId"),
            &mut record.package_id,
        )?;
        read_string(
            object,
            "scriptPath",
            &format!("{path}.scriptPath"),
            &mut record.script_path,
        )?;
        read_string(
            object,
            "legacyScriptPath",
            &format!("{path}.legacyScriptPath"),
            &mut record.legacy_script_path,
        )?;
        read_string(
            object,
            "activeCategory",
            &format!("{path}.activeCategory"),
            &mut record.active_category,
        )?;
        read_integer(
            object,
            "scrollOffset",
            &format!("{path}.scrollOffset"),
            &mut record.scroll_offset,
        )?;
        read_integer(
            object,
            "tabScrollOffset",
            &format!("{path}.tabScrollOffset"),
            &mut record.tab_scroll_offset,
        )?;
        read_integer(
            object,
            "folderSortMode",
            &format!("{path}.folderSortMode"),
            &mut record.folder_sort_mode,
        )?;
        read_boolean(
            object,
            "folderSortAscending",
            &format!("{path}.folderSortAscending"),
            &mut record.folder_sort_ascending,
        )?;
        read_boolean(
            object,
            "autoCollect",
            &format!("{path}.autoCollect"),
            &mut record.auto_collect,
        )?;
        read_boolean(
            object,
            "listMode",
            &format!("{path}.listMode"),
            &mut record.list_mode,
        )?;
        read_boolean(
            object,
            "dateHeaders",
            &format!("{path}.dateHeaders"),
            &mut record.date_headers,
        )?;
        read_boolean(
            object,
            "showFileCategories",
            &format!("{path}.showFileCategories"),
            &mut record.show_file_categories,
        )?;
        read_boolean(
            object,
            "showSearchBox",
            &format!("{path}.showSearchBox"),
            &mut record.show_search_box,
        )?;
        read_boolean(
            object,
            "showOnHoverOnly",
            &format!("{path}.showOnHoverOnly"),
            &mut record.show_on_hover_only,
        )?;
        read_boolean(
            object,
            "privacyMode",
            &format!("{path}.privacyMode"),
            &mut record.privacy_mode,
        )?;
        read_boolean(
            object,
            "scrollContainerMode",
            &format!("{path}.scrollContainerMode"),
            &mut record.scroll_container_mode,
        )?;
        read_boolean(
            object,
            "keepWhenDesktopHidden",
            &format!("{path}.keepWhenDesktopHidden"),
            &mut record.keep_when_desktop_hidden,
        )?;
        read_optional_boolean(
            object,
            "showTitle",
            &format!("{path}.showTitle"),
            &mut record.show_title,
        )?;
        read_optional_boolean(
            object,
            "bottomBarHover",
            &format!("{path}.bottomBarHover"),
            &mut record.bottom_bar_hover,
        )?;
        read_optional_boolean(
            object,
            "userRenamed",
            &format!("{path}.userRenamed"),
            &mut record.user_renamed,
        )?;
        if let Some(style) = object.find("style") {
            record.style = crate::personalization::WidgetStyle::from_json(style);
        }
        read_string_array(object, "items", &format!("{path}.items"), &mut record.items)?;
        read_string_array(
            object,
            "childWidgets",
            &format!("{path}.childWidgets"),
            &mut record.child_widgets,
        )?;
        document.widgets.push(record);
    }
    Ok(())
}

fn decode_dock_entries(root: &JsonValue, document: &mut Document) -> Result<(), String> {
    let Some(entries) = read_object_array(root, "dockEntries")? else {
        return Ok(());
    };
    document.dock_entries.reserve(entries.len());
    for (index, object) in entries.iter().enumerate() {
        let path = format!("dockEntries[{index}]");
        let mut record = DockRecord::default();
        read_required_string(object, "type", &format!("{path}.type"), &mut record.kind)?;
        read_required_string(object, "ref", &format!("{path}.ref"), &mut record.reference)?;
        read_boolean(
            object,
            "keepOnDesktop",
            &format!("{path}.keepOnDesktop"),
            &mut record.keep_on_desktop,
        )?;
        read_integer(
            object,
            "folderSortMode",
            &format!("{path}.folderSortMode"),
            &mut record.folder_sort_mode,
        )?;
        read_boolean(
            object,
            "folderSortAscending",
            &format!("{path}.folderSortAscending"),
            &mut record.folder_sort_ascending,
        )?;
        read_string_array(
            object,
            "folderItems",
            &format!("{path}.folderItems"),
            &mut record.folder_items,
        )?;
        document.dock_entries.push(record);
    }
    Ok(())
}

fn decode_document(root: &JsonValue) -> Result<Document, String> {
    if !root.is_object() {
        return Err(fail("layout root", "must be an object"));
    }

    let mut decoded = Document::default();
    let mut source_schema_version = None;
    read_optional_integer(
        root,
        "layoutSchemaVersion",
        "layoutSchemaVersion",
        &mut source_schema_version,
    )?;
    decoded.source_schema_version = source_schema_version.unwrap_or(0);
    if decoded.source_schema_version != 0 && decoded.source_schema_version != CURRENT_SCHEMA_VERSION
    {
        return Err(fail("layoutSchemaVersion", "is unsupported"));
    }

    read_optional_integer(
        root,
        "widgetTitleSchemaVersion",
        "widgetTitleSchemaVersion",
        &mut decoded.widget_title_schema_version,
    )?;
    read_optional_integer(
        root,
        "widgetContentOptionsSchemaVersion",
        "widgetContentOptionsSchemaVersion",
        &mut decoded.widget_content_options_schema_version,
    )?;
    read_optional_string(
        root,
        "firstPageMonitor",
        "firstPageMonitor",
        &mut decoded.first_page_monitor,
    )?;
    read_optional_string(
        root,
        "lastPageMonitor",
        "lastPageMonitor",
        &mut decoded.last_page_monitor,
    )?;
    read_optional_root_boolean(root, "dockEnabled", &mut decoded.dock_enabled)?;
    read_optional_float(
        root,
        "itemFontSize",
        "itemFontSize",
        &mut decoded.item_font_size,
    )?;
    read_optional_float(
        root,
        "itemFontWeight",
        "itemFontWeight",
        &mut decoded.item_font_weight,
    )?;
    read_optional_float(
        root,
        "iconSpacing",
        "iconSpacing",
        &mut decoded.icon_spacing,
    )?;
    read_optional_float(
        root,
        "componentSpacing",
        "componentSpacing",
        &mut decoded.component_spacing,
    )?;
    read_optional_integer(
        root,
        "shortcutArrowMode",
        "shortcutArrowMode",
        &mut decoded.shortcut_arrow_mode,
    )?;
    read_optional_root_boolean(
        root,
        "iconBeautifyEnabled",
        &mut decoded.icon_beautify_enabled,
    )?;
    read_optional_integer(
        root,
        "iconBeautifyMode",
        "iconBeautifyMode",
        &mut decoded.icon_beautify_mode,
    )?;
    read_optional_float(
        root,
        "iconBeautifyBgOpacity",
        "iconBeautifyBgOpacity",
        &mut decoded.icon_beautify_bg_opacity,
    )?;
    read_optional_root_boolean(
        root,
        "iconBeautifyGradientEnabled",
        &mut decoded.icon_beautify_gradient_enabled,
    )?;
    read_optional_integer(
        root,
        "iconBeautifyGradientDirection",
        "iconBeautifyGradientDirection",
        &mut decoded.icon_beautify_gradient_direction,
    )?;
    read_optional_float(
        root,
        "iconBeautifyBgStartR",
        "iconBeautifyBgStartR",
        &mut decoded.icon_beautify_bg_start_r,
    )?;
    read_optional_float(
        root,
        "iconBeautifyBgStartG",
        "iconBeautifyBgStartG",
        &mut decoded.icon_beautify_bg_start_g,
    )?;
    read_optional_float(
        root,
        "iconBeautifyBgStartB",
        "iconBeautifyBgStartB",
        &mut decoded.icon_beautify_bg_start_b,
    )?;
    read_optional_float(
        root,
        "iconBeautifyBgEndR",
        "iconBeautifyBgEndR",
        &mut decoded.icon_beautify_bg_end_r,
    )?;
    read_optional_float(
        root,
        "iconBeautifyBgEndG",
        "iconBeautifyBgEndG",
        &mut decoded.icon_beautify_bg_end_g,
    )?;
    read_optional_float(
        root,
        "iconBeautifyBgEndB",
        "iconBeautifyBgEndB",
        &mut decoded.icon_beautify_bg_end_b,
    )?;
    decode_pages(root, &mut decoded)?;
    decode_items(root, &mut decoded)?;
    decode_widgets(root, &mut decoded)?;
    decode_dock_entries(root, &mut decoded)?;
    read_string_array(
        root,
        "navTabOrder",
        "navTabOrder",
        &mut decoded.nav_tab_order,
    )?;

    // Schema 0 used the same structural fields but had no explicit version.
    // Decoding it into the current in-memory model is its v0 -> v1 migration.
    decoded.schema_version = CURRENT_SCHEMA_VERSION;
    Ok(decoded)
}

fn read_and_decode(path: &Path, document: &mut Document, error: &mut String) -> bool {
    let mut contents = String::new();
    let mut read_error = None;
    if !atomic_file::read_all(path, &mut contents, &mut read_error) {
        *error = read_error.unwrap_or_default();
        return false;
    }
    match parse_document(&contents) {
        Ok(decoded) => {
            *document = decoded;
            true
        }
        Err(parse_error) => {
            *error = parse_error;
            false
        }
    }
}

/// Returns the `.last-good` sibling path for a layout file.
#[must_use]
pub fn backup_path(layout_path: &Path) -> PathBuf {
    let mut path = layout_path.as_os_str().to_owned();
    path.push(".last-good");
    PathBuf::from(path)
}

/// Parses and validates layout contents.
pub fn parse_document(contents: &str) -> Result<Document, String> {
    let root = parse_json(contents)?;
    decode_document(&root)
}

/// Validates layout contents without keeping the decoded document.
pub fn validate_document(contents: &str) -> Result<(), String> {
    parse_document(contents).map(|_| ())
}

/// Loads a layout, falling back to the `.last-good` backup.
#[must_use]
pub fn load_document(layout_path: &Path) -> (LoadResult, Document) {
    let mut document = Document::default();
    let primary_exists = layout_path.exists();
    let mut primary_error = String::new();
    if primary_exists && read_and_decode(layout_path, &mut document, &mut primary_error) {
        return (
            LoadResult {
                status: LoadStatus::LoadedPrimary,
                error: String::new(),
            },
            document,
        );
    }

    let backup = backup_path(layout_path);
    let backup_exists = backup.exists();
    let mut backup_error = String::new();
    if backup_exists && read_and_decode(&backup, &mut document, &mut backup_error) {
        return (
            LoadResult {
                status: LoadStatus::RecoveredBackup,
                error: if primary_exists {
                    primary_error
                } else {
                    "primary layout is missing".to_owned()
                },
            },
            document,
        );
    }

    document = Document::default();
    if !primary_exists && !backup_exists {
        return (LoadResult::default(), document);
    }
    let mut error = "layout is invalid".to_owned();
    if primary_exists && !primary_error.is_empty() {
        error.push_str(": primary: ");
        error.push_str(&primary_error);
    }
    if backup_exists && !backup_error.is_empty() {
        error.push_str("; backup: ");
        error.push_str(&backup_error);
    }
    (
        LoadResult {
            status: LoadStatus::Invalid,
            error,
        },
        document,
    )
}

/// Validates and atomically saves a layout, refreshing the backup when the
/// previous file was valid.
pub fn save_document(layout_path: &Path, contents: &str) -> Result<(), String> {
    parse_document(contents)?;

    let mut previous = String::new();
    let mut previous_error = None;
    let has_valid_previous = atomic_file::read_all(layout_path, &mut previous, &mut previous_error)
        && parse_document(&previous).is_ok();
    let backup = has_valid_previous.then(|| backup_path(layout_path));
    let mut error = None;
    if atomic_file::write_all(
        layout_path,
        contents.as_bytes(),
        backup.as_deref(),
        &mut error,
    ) {
        Ok(())
    } else {
        Err(error.unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::{backup_path, load_document, parse_document, save_document, LoadStatus};

    fn temporary_root(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "neatpane-layout-storage-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create test root");
        path
    }

    const VALID: &str = r#"{
        "layoutSchemaVersion": 1,
        "dockEnabled": true,
        "itemFontSize": 12.5,
        "pages": [{"id": "p1", "columns": 8, "rows": 5}],
        "items": [{"key": "k1", "page": "p1", "x": 1, "y": 2, "w": 2, "h": 1}],
        "widgets": [{"id": "w1", "page": "p1", "x": 0, "y": 0, "type": "folder",
                     "title": "Games", "showTitle": false, "items": ["a"]}],
        "dockEntries": [{"type": "item", "ref": "k1", "folderItems": []}],
        "navTabOrder": ["A", "B"]
    }"#;

    #[test]
    fn decodes_the_full_schema() {
        let document = parse_document(VALID).expect("valid layout");
        assert_eq!(document.schema_version, 1);
        assert_eq!(document.dock_enabled, Some(true));
        assert_eq!(document.item_font_size, Some(12.5));
        assert_eq!(document.pages[0].columns, Some(8));
        assert_eq!(document.items[0].column, Some(1));
        assert_eq!(document.widgets[0].title.as_deref(), Some("Games"));
        assert_eq!(document.widgets[0].show_title, Some(false));
        assert_eq!(document.dock_entries[0].reference, "k1");
        assert_eq!(document.nav_tab_order, vec!["A", "B"]);
    }

    #[test]
    fn decodes_widget_style_override() {
        let document = parse_document(
            r#"{"widgets": [{"id": "w1", "page": "p1", "x": 0, "y": 0, "type": "collection",
                             "style": {"preset": 9, "widgetAlpha": 0.25, "showItemTitles": false}}]}"#,
        )
        .expect("valid layout");
        let style = &document.widgets[0].style;
        assert_eq!(style.preset, Some(9));
        assert_eq!(style.widget_alpha, Some(0.25));
        assert_eq!(style.show_item_titles, Some(false));
        assert!(style.widget_bg_r.is_none());
        // Widgets without a style keep the empty (follow-global) override.
        let plain = parse_document(VALID).expect("valid layout");
        assert!(plain.widgets[0].style.is_empty());
    }

    #[test]
    fn rejects_partial_item_grid_coordinates() {
        let error = parse_document(r#"{"items": [{"key": "k", "page": "p"}]}"#).unwrap_err();
        assert_eq!(error, "items[0] must provide page, x, and y together");
    }

    #[test]
    fn rejects_unknown_schema_versions() {
        let error = parse_document(r#"{"layoutSchemaVersion": 2}"#).unwrap_err();
        assert_eq!(error, "layoutSchemaVersion is unsupported");
    }

    #[test]
    fn missing_layout_reports_missing() {
        let root = temporary_root("missing");
        let (result, document) = load_document(&root.join("NeatPane.layout.json"));
        assert_eq!(result.status, LoadStatus::Missing);
        assert!(result.error.is_empty());
        assert_eq!(document.schema_version, 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn save_refreshes_the_backup_from_a_valid_previous_file() {
        let root = temporary_root("backup");
        let path = root.join("NeatPane.layout.json");
        save_document(&path, VALID).expect("first save");
        let second = VALID.replace("\"Games\"", "\"Apps\"");
        save_document(&path, &second).expect("second save");
        assert_eq!(std::fs::read_to_string(backup_path(&path)).unwrap(), VALID);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), second);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn recovers_from_a_corrupt_primary() {
        let root = temporary_root("recover");
        let path = root.join("NeatPane.layout.json");
        save_document(&path, VALID).expect("first save");
        save_document(&path, &VALID.replace("\"Games\"", "\"Apps\"")).expect("second save");
        std::fs::write(&path, b"{broken").unwrap();
        let (result, document) = load_document(&path);
        assert_eq!(result.status, LoadStatus::RecoveredBackup);
        assert_eq!(document.widgets[0].title.as_deref(), Some("Games"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
