//! Port of the legacy `src/widgets/file_categories.cpp`.
//!
//! `FileCategories` shows desktop files grouped by type behind a scrollable
//! category-tab strip, and mirrors Windows Explorer's date grouping.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{FILETIME, POINT, RECT, SYSTEMTIME};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_LIGHT, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::Storage::FileSystem::{
    FileTimeToLocalFileTime, GetFileAttributesExW, GetFileAttributesW, GetFileExInfoStandard,
    FILE_ATTRIBUTE_DIRECTORY, INVALID_FILE_ATTRIBUTES, WIN32_FILE_ATTRIBUTE_DATA,
};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime};
use windows::Win32::UI::Shell::SHGetPathFromIDListW;

use crate::category_settings::{
    category_id_for_extension, get_category_label, get_category_order, CategorySettings,
};
use crate::constants::{
    DESKTOP_ICON_CLSID_CONTROL_PANEL, DESKTOP_ICON_CLSID_NETWORK, DESKTOP_ICON_CLSID_RECYCLE_BIN,
    DESKTOP_ICON_CLSID_THIS_PC, DESKTOP_ICON_CLSID_USER_FILES, MIN_CELL_HEIGHT,
};
use crate::core::container::{BarStyle, Container, ContainerPtr, SlotCache};
use crate::core::item::{DesktopIcon, Item, ItemPtr};
use crate::core::slot::{HitRegion, Slot};
use crate::core::slot_contract::{self, SlotSurfaceKind};
use crate::l10n;
use crate::menu_fluent_glyphs::K_DATE_HEADER;
use crate::search_match::name_matches_query;
use crate::types::{DesktopItem, DesktopWidget, DesktopWidgetType, GridPage};
use crate::utils::{
    extract_clsid_text, is_rect_empty_rect, make_rect, rects_intersect, to_upper_invariant,
};
use crate::widget_preview_scene::WidgetPreviewScene;
use crate::widgets::collection_group_rules::{
    clip_to_viewport, distribute_widths_to_fill, reorder_items, resolve_categorized_content_top,
    Rect as RuleRect,
};
use crate::widgets::widget_base::{ScrollingItemWidget, WidgetApp, WidgetHit, WidgetScrollMetrics};

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn pt_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

fn inflate(rect: &mut RECT, dx: i32, dy: i32) {
    rect.left -= dx;
    rect.top -= dy;
    rect.right += dx;
    rect.bottom += dy;
}

fn bitmap_handle(bitmap: &Option<crate::types::OwnedBitmap>) -> HBITMAP {
    bitmap
        .as_ref()
        .map(crate::types::OwnedBitmap::handle)
        .unwrap_or(HBITMAP(std::ptr::null_mut()))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// Shell path of a desktop item, or an empty string when the PIDL has none.
fn desktop_item_path(item: &DesktopItem) -> String {
    let mut path = [0u16; 260];
    // SAFETY: the PIDL is owned by the desktop item and the buffer is sized
    // for the legacy `MAX_PATH` contract.
    if unsafe { SHGetPathFromIDListW(item.absolute_pidl.get(), &mut path) }.as_bool() {
        let end = path
            .iter()
            .position(|value| *value == 0)
            .unwrap_or(path.len());
        String::from_utf16_lossy(&path[..end])
    } else {
        String::new()
    }
}

fn extension_upper(text: &str) -> String {
    match text.rfind('.') {
        Some(index) => to_upper_invariant(&text[index..]),
        None => String::new(),
    }
}

/// Legacy `DesktopItemExtensionUpper`.
fn desktop_item_extension_upper(item: &DesktopItem) -> String {
    let path = desktop_item_path(item);
    if !path.is_empty() {
        return extension_upper(&path);
    }
    extension_upper(&item.name)
}

/// Legacy `IsShortcutItem`.
fn is_shortcut_item(item: &DesktopItem) -> bool {
    let extension = desktop_item_extension_upper(item);
    extension == ".LNK" || extension == ".URL"
}

/// Legacy `IsFilesystemFolder`.
fn is_filesystem_folder(item: &DesktopItem) -> bool {
    let path = desktop_item_path(item);
    if path.is_empty() {
        return false;
    }
    let path_wide = wide(&path);
    // SAFETY: the path buffer is NUL-terminated.
    let attributes = unsafe { GetFileAttributesW(PCWSTR(path_wide.as_ptr())) };
    attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0
}

/// Legacy `FileCategoryIdForItem`.
fn file_category_id_for_item(item: &DesktopItem, settings: &CategorySettings) -> String {
    if is_filesystem_folder(item) {
        return "folders".to_owned();
    }
    let category = category_id_for_extension(settings, &desktop_item_extension_upper(item));
    if category.is_empty() {
        "others".to_owned()
    } else {
        category
    }
}

/// Legacy `FileCategoryOrderByDate`.
fn file_category_order_by_date() -> [&'static str; 8] {
    [
        "today",
        "yesterday",
        "this_week",
        "last_week",
        "this_month",
        "last_month",
        "this_year",
        "older",
    ]
}

/// Legacy `FileCategoryLabelByDate`.
fn file_category_label_by_date(id: &str) -> String {
    match id {
        "all" => l10n::tr("widget.categories.all"),
        "today" => l10n::tr("widget.categories.today"),
        "yesterday" => l10n::tr("widget.categories.yesterday"),
        "this_week" => l10n::tr("widget.categories.this_week"),
        "last_week" => l10n::tr("widget.categories.last_week"),
        "this_month" => l10n::tr("widget.categories.this_month"),
        "last_month" => l10n::tr("widget.categories.last_month"),
        "this_year" => l10n::tr("widget.categories.this_year"),
        _ => l10n::tr("widget.categories.earlier"),
    }
}

fn filetime_value(time: &FILETIME) -> u64 {
    (time.dwHighDateTime as u64) << 32 | time.dwLowDateTime as u64
}

/// Legacy `DayDiff`: whole 24h days between two local times, computed on the
/// raw FILETIME tick count exactly like `ULARGE_INTEGER` arithmetic.
fn day_diff(newer: &SYSTEMTIME, older: &SYSTEMTIME) -> i32 {
    let mut newer_time = FILETIME::default();
    let mut older_time = FILETIME::default();
    // SAFETY: plain Win32 time conversions; a failure leaves the default
    // zero FILETIME in place, matching the legacy ignored return values.
    unsafe {
        let _ = SystemTimeToFileTime(newer, &mut newer_time);
        let _ = SystemTimeToFileTime(older, &mut older_time);
    }
    let newer_value = filetime_value(&newer_time);
    let older_value = filetime_value(&older_time);
    (newer_value.wrapping_sub(older_value) / 864_000_000_000) as i32
}

/// Legacy `FileCategoryIdForItemByDate`.
fn file_category_id_for_item_by_date(item: &DesktopItem) -> String {
    let mut attributes = WIN32_FILE_ATTRIBUTE_DATA::default();
    let path_wide = wide(&item.parsing_name);
    // SAFETY: the path is NUL-terminated and the struct is plain data.
    let read = unsafe {
        GetFileAttributesExW(
            PCWSTR(path_wide.as_ptr()),
            GetFileExInfoStandard,
            &mut attributes as *mut _ as *mut core::ffi::c_void,
        )
    };
    if read.is_err() {
        return "older".to_owned();
    }

    let mut local_file_time = FILETIME::default();
    let mut file_time = SYSTEMTIME::default();
    // SAFETY: plain Win32 time conversions.
    let converted = unsafe {
        FileTimeToLocalFileTime(&attributes.ftLastWriteTime, &mut local_file_time).is_ok()
            && FileTimeToSystemTime(&local_file_time, &mut file_time).is_ok()
    };
    if !converted {
        return "older".to_owned();
    }

    // SAFETY: `GetLocalTime` takes no arguments and returns the system time.
    let now_time = unsafe { GetLocalTime() };

    let mut today_start = now_time;
    today_start.wHour = 0;
    today_start.wMinute = 0;
    today_start.wSecond = 0;
    today_start.wMilliseconds = 0;

    let mut file_day_start = file_time;
    file_day_start.wHour = 0;
    file_day_start.wMinute = 0;
    file_day_start.wSecond = 0;
    file_day_start.wMilliseconds = 0;

    let days_from_today = day_diff(&today_start, &file_day_start);

    if days_from_today == 0 {
        return "today".to_owned();
    }
    if days_from_today == 1 {
        return "yesterday".to_owned();
    }

    let today_day_of_week = if now_time.wDayOfWeek == 0 {
        7
    } else {
        now_time.wDayOfWeek as i32
    };
    if days_from_today >= 1 && days_from_today < today_day_of_week {
        return "this_week".to_owned();
    }
    if days_from_today >= today_day_of_week && days_from_today < today_day_of_week + 7 {
        return "last_week".to_owned();
    }
    if days_from_today >= 0
        && file_time.wMonth == now_time.wMonth
        && file_time.wYear == now_time.wYear
    {
        return "this_month".to_owned();
    }
    if file_time.wYear == now_time.wYear
        && (file_time.wMonth == now_time.wMonth.wrapping_sub(1)
            || (now_time.wMonth == 1
                && file_time.wMonth == 12
                && file_time.wYear == now_time.wYear - 1))
    {
        return "last_month".to_owned();
    }
    if file_time.wYear == now_time.wYear {
        return "this_year".to_owned();
    }
    "older".to_owned()
}

/// Legacy `IsCollectable`.
fn is_collectable(item: &DesktopItem) -> bool {
    let clsid = if !item.desktop_icon_clsid.is_empty() {
        item.desktop_icon_clsid.clone()
    } else {
        extract_clsid_text(&item.parsing_name)
    };
    let protected = clsid == DESKTOP_ICON_CLSID_THIS_PC
        || clsid == DESKTOP_ICON_CLSID_USER_FILES
        || clsid == DESKTOP_ICON_CLSID_NETWORK
        || clsid == DESKTOP_ICON_CLSID_CONTROL_PANEL
        || clsid == DESKTOP_ICON_CLSID_RECYCLE_BIN;
    !protected && !is_shortcut_item(item) && !item.layout_key.is_empty()
}

/// One cached category snapshot, mirroring the legacy `CategorySnapshot`.
#[derive(Debug, Clone, Default)]
pub struct CategorySnapshot {
    /// Whether the snapshot matches the current desktop model.
    pub valid: bool,
    /// Desktop item count when the snapshot was taken.
    pub desktop_item_count: usize,
    /// Source `item_keys` the snapshot was built from.
    pub source_keys: Vec<String>,
    /// Layout keys grouped by category id.
    pub keys_by_category: HashMap<String, Vec<String>>,
    /// Category ids that have at least one key.
    pub visible_category_ids: Vec<String>,
}

/// One date-grouped layout segment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayoutSegment {
    /// Whether the segment is a header.
    pub is_header: bool,
    /// Header label, valid when `is_header`.
    pub label: String,
    /// First key index, valid when not a header.
    pub first_item_index: usize,
    /// Key count, valid when not a header.
    pub item_count: usize,
    /// Top offset relative to the content rect.
    pub y: i32,
    /// Segment height in pixels.
    pub height: i32,
}

/// Category panel showing desktop files grouped by type or date.
pub struct FileCategories {
    /// Shared scrolling widget state.
    pub scrolling: ScrollingItemWidget,
    #[allow(clippy::vec_box)]
    slot_item_cache: RefCell<Vec<Box<DesktopIcon>>>,
    #[allow(clippy::vec_box)]
    drag_source_cache: RefCell<Vec<Box<DesktopIcon>>>,
    category_snapshot: RefCell<CategorySnapshot>,
    layout_cache: RefCell<Vec<LayoutSegment>>,
    layout_cache_category: RefCell<String>,
    layout_cache_list_mode: Cell<bool>,
    search_result_cache: RefCell<Vec<String>>,
}

impl FileCategories {
    /// Creates a file-category panel over the legacy data and app pointers.
    #[must_use]
    pub fn new(
        data: Option<*mut DesktopWidget>,
        app: Option<super::widget_base::WidgetAppPtr>,
    ) -> Self {
        Self {
            scrolling: ScrollingItemWidget::new(data, app),
            slot_item_cache: RefCell::new(Vec::new()),
            drag_source_cache: RefCell::new(Vec::new()),
            category_snapshot: RefCell::new(CategorySnapshot::default()),
            layout_cache: RefCell::new(Vec::new()),
            layout_cache_category: RefCell::new(String::new()),
            layout_cache_list_mode: Cell::new(false),
            search_result_cache: RefCell::new(Vec::new()),
        }
    }

    fn widget(&self) -> &super::widget_base::Widget {
        &self.scrolling.container.widget
    }

    fn data(&self) -> Option<&DesktopWidget> {
        self.widget().data_ref()
    }

    fn data_ptr(&self) -> Option<*mut DesktopWidget> {
        self.widget().data()
    }

    fn app(&self) -> Option<&dyn WidgetApp> {
        self.widget().app_ref()
    }

    fn preview_scene(&self) -> Option<*mut WidgetPreviewScene> {
        self.widget().preview_scene()
    }

    fn self_ptr(&self) -> ContainerPtr {
        let this: *const FileCategories = self;
        this as *mut FileCategories as ContainerPtr
    }

    fn pages(&self) -> Vec<GridPage> {
        self.app()
            .map_or_else(Vec::new, WidgetApp::desktop_grid_pages)
    }

    /// Legacy `EnsureCategorySnapshot`.
    pub fn ensure_category_snapshot(&self) {
        let Some(data_ptr) = self.data_ptr() else {
            return;
        };
        let Some(app) = self.app() else {
            return;
        };
        // SAFETY: the desktop model owns the widget data.
        let data = unsafe { &*data_ptr };
        let source_keys = data.item_keys.clone();
        let scene = self.preview_scene();

        let mut snapshot = self.category_snapshot.borrow_mut();
        if let Some(scene) = scene {
            if snapshot.valid && snapshot.source_keys == source_keys {
                return;
            }
            *snapshot = CategorySnapshot {
                valid: false,
                desktop_item_count: 0,
                source_keys: source_keys.clone(),
                ..CategorySnapshot::default()
            };
            let mut seen: HashSet<String> = HashSet::new();
            for key in &source_keys {
                // SAFETY: the preview scene outlives the render call.
                let Some(sample) = (unsafe { &*scene }).find_item(key) else {
                    continue;
                };
                if !seen.insert(key.clone()) {
                    continue;
                }
                snapshot
                    .keys_by_category
                    .entry("all".to_owned())
                    .or_default()
                    .push(key.clone());
                let category = if sample.category_id.is_empty() {
                    "all".to_owned()
                } else {
                    sample.category_id.clone()
                };
                snapshot
                    .keys_by_category
                    .entry(category.clone())
                    .or_default()
                    .push(key.clone());
                if category != "all" && !snapshot.visible_category_ids.contains(&category) {
                    snapshot.visible_category_ids.push(category);
                }
            }
            if snapshot.visible_category_ids.is_empty()
                && snapshot
                    .keys_by_category
                    .get("all")
                    .is_some_and(|keys| !keys.is_empty())
            {
                snapshot.visible_category_ids.push("all".to_owned());
            }
            snapshot.valid = true;
            drop(snapshot);
            self.layout_cache.borrow_mut().clear();
            return;
        }

        if snapshot.valid
            && snapshot.desktop_item_count == app.desktop_item_count()
            && snapshot.source_keys == source_keys
        {
            return;
        }

        let settings = app.category_settings();
        let mut seen: HashSet<String> = HashSet::new();
        let mut by_category: HashMap<String, Vec<String>> = HashMap::new();
        let mut all_keys: Vec<String> = Vec::new();
        for raw_key in &source_keys {
            let Some(index) = app.find_item_index_by_key(raw_key) else {
                continue;
            };
            let Some(item_ptr) = app.desktop_item_ptr(index) else {
                continue;
            };
            // SAFETY: the desktop model owns the item for the session.
            let item = unsafe { &*item_ptr };
            if !is_collectable(item) {
                continue;
            }
            let key = to_upper_invariant(&item.layout_key);
            if !seen.insert(key.clone()) {
                continue;
            }
            all_keys.push(key.clone());
            by_category
                .entry(file_category_id_for_item(item, &settings))
                .or_default()
                .push(key);
        }
        by_category.insert("all".to_owned(), all_keys);

        if data.date_headers {
            let date_order = file_category_order_by_date();
            let compare = |left: &String, right: &String| -> std::cmp::Ordering {
                let left_index = app.find_item_index_by_key(left);
                let right_index = app.find_item_index_by_key(right);
                let (Some(left_index), Some(right_index)) = (left_index, right_index) else {
                    return left.to_lowercase().cmp(&right.to_lowercase());
                };
                let (Some(left_item), Some(right_item)) = (
                    app.desktop_item_ptr(left_index),
                    app.desktop_item_ptr(right_index),
                ) else {
                    return left.to_lowercase().cmp(&right.to_lowercase());
                };
                // SAFETY: the desktop model owns these items.
                let (left_item, right_item) = unsafe { (&*left_item, &*right_item) };
                let left_group = file_category_id_for_item_by_date(left_item);
                let right_group = file_category_id_for_item_by_date(right_item);
                let left_rank = date_order
                    .iter()
                    .position(|id| *id == left_group)
                    .unwrap_or(date_order.len());
                let right_rank = date_order
                    .iter()
                    .position(|id| *id == right_group)
                    .unwrap_or(date_order.len());
                if left_rank != right_rank {
                    return left_rank.cmp(&right_rank);
                }
                left_item
                    .name
                    .to_lowercase()
                    .cmp(&right_item.name.to_lowercase())
            };
            for keys in by_category.values_mut() {
                keys.sort_by(compare);
            }
            let mut sorted_keys = source_keys.clone();
            sorted_keys.sort_by(compare);
            // SAFETY: the desktop model owns the widget data; the shared
            // borrow taken above is not alive anymore.
            unsafe {
                (*data_ptr).item_keys = sorted_keys;
            }
        }

        snapshot.valid = false;
        snapshot.desktop_item_count = app.desktop_item_count();
        snapshot.source_keys = source_keys;
        snapshot.keys_by_category = by_category.clone();
        snapshot.visible_category_ids.clear();
        for category_id in get_category_order(&settings) {
            if by_category
                .get(&category_id)
                .is_some_and(|keys| !keys.is_empty())
            {
                snapshot.visible_category_ids.push(category_id);
            }
        }
        snapshot.valid = true;
        drop(snapshot);
        self.layout_cache.borrow_mut().clear();
        self.layout_cache_category.borrow_mut().clear();
        self.layout_cache_list_mode.set(false);
    }

    /// Legacy `InvalidateCategorySnapshot`.
    pub fn invalidate_category_snapshot(&self) {
        *self.category_snapshot.borrow_mut() = CategorySnapshot::default();
        self.layout_cache.borrow_mut().clear();
        self.layout_cache_category.borrow_mut().clear();
        self.layout_cache_list_mode.set(false);
    }

    /// Legacy `InvalidateCategoryCache`.
    pub fn invalidate_category_cache(&mut self) {
        self.invalidate_category_snapshot();
        self.scrolling.container.invalidate_slots();
    }

    /// Legacy `CachedCategoryKeys`.
    #[must_use]
    pub fn cached_category_keys(&self, category_id: &str) -> Vec<String> {
        self.ensure_category_snapshot();
        let lookup = if category_id.is_empty() {
            "all"
        } else {
            category_id
        };
        self.category_snapshot
            .borrow()
            .keys_by_category
            .get(lookup)
            .cloned()
            .unwrap_or_default()
    }

    /// Legacy `CachedVisibleCategoryIds`.
    #[must_use]
    pub fn cached_visible_category_ids(&self) -> Vec<String> {
        self.ensure_category_snapshot();
        self.category_snapshot.borrow().visible_category_ids.clone()
    }

    /// Legacy `CachedActiveCategoryId`.
    #[must_use]
    pub fn cached_active_category_id(&self) -> String {
        let Some(data) = self.data() else {
            return String::new();
        };
        if !data.show_file_categories {
            return "all".to_owned();
        }
        let visible = self.cached_visible_category_ids();
        if !data.active_category_id.is_empty() && visible.contains(&data.active_category_id) {
            return data.active_category_id.clone();
        }
        visible.first().cloned().unwrap_or_default()
    }

    /// Legacy `EnsureLayout`.
    pub fn ensure_layout(&self) {
        let Some(data) = self.data() else {
            return;
        };
        if !data.date_headers {
            self.layout_cache.borrow_mut().clear();
            return;
        }
        let active_id = self.cached_active_category_id();
        if active_id == *self.layout_cache_category.borrow()
            && data.list_mode == self.layout_cache_list_mode.get()
            && !self.layout_cache.borrow().is_empty()
        {
            return;
        }

        self.layout_cache.borrow_mut().clear();
        *self.layout_cache_category.borrow_mut() = active_id.clone();
        self.layout_cache_list_mode.set(data.list_mode);

        let keys = self.cached_category_keys(&active_id);
        if keys.is_empty() {
            return;
        }

        let header_height = if data.list_mode {
            self.widget().cu(28.0)
        } else {
            self.widget().cu(36.0)
        };
        let item_height = if data.list_mode {
            self.widget().cu(38.0)
        } else {
            self.cell_height()
        };
        let row_gap = if data.list_mode { 0 } else { self.row_gap_y() };
        let columns = if data.list_mode {
            1
        } else {
            data.grid_span.columns.max(1)
        };
        let scene = self.preview_scene();
        let preview = self.widget().is_preview_rendering();

        let mut y = 0i32;
        let mut group_start = 0usize;
        let mut previous_group = String::new();
        let mut segments = Vec::new();
        for index in 0..=keys.len() {
            let mut current_group = String::new();
            if index < keys.len() {
                if let Some(scene) = scene {
                    // SAFETY: the preview scene outlives the draw call.
                    let sample = unsafe { &*scene }.find_item(&keys[index]);
                    current_group = sample
                        .filter(|sample| !sample.date_group.is_empty())
                        .map_or_else(|| "earlier".to_owned(), |sample| sample.date_group.clone());
                } else {
                    let Some(app) = self.app() else {
                        continue;
                    };
                    let Some(item_index) = app.find_item_index_by_key(&keys[index]) else {
                        continue;
                    };
                    let Some(item_ptr) = app.desktop_item_ptr(item_index) else {
                        continue;
                    };
                    // SAFETY: the desktop model owns the item.
                    current_group = file_category_id_for_item_by_date(unsafe { &*item_ptr });
                }
            }

            if index == keys.len() || (index > group_start && current_group != previous_group) {
                let group_count = index - group_start;
                if group_count > 0 {
                    let label = if preview {
                        if previous_group == "today" {
                            l10n::tr("app.widget_preview.today")
                        } else {
                            l10n::tr("app.widget_preview.earlier")
                        }
                    } else {
                        file_category_label_by_date(&previous_group)
                    };
                    segments.push(LayoutSegment {
                        is_header: true,
                        label,
                        first_item_index: 0,
                        item_count: 0,
                        y,
                        height: header_height,
                    });
                    y += header_height;

                    segments.push(LayoutSegment {
                        is_header: false,
                        label: String::new(),
                        first_item_index: group_start,
                        item_count: group_count,
                        y,
                        height: if data.list_mode {
                            group_count as i32 * item_height
                        } else {
                            let rows = group_count.div_ceil(columns as usize) as i32;
                            rows * item_height + (rows - 1).max(0) * row_gap
                        },
                    });
                    let height = segments.last().map_or(0, |segment| segment.height);
                    y += height;
                }
                group_start = index;
            }
            if index < keys.len() {
                previous_group = current_group;
            }
        }
        *self.layout_cache.borrow_mut() = segments;
    }

    /// Legacy `GetLayoutCache`.
    #[must_use]
    pub fn layout_cache(&self) -> Vec<LayoutSegment> {
        self.layout_cache.borrow().clone()
    }

    /// Legacy `GetSearchResultKeys`.
    #[must_use]
    pub fn search_result_keys(&self) -> Vec<String> {
        let Some(data) = self.data() else {
            return Vec::new();
        };
        if !data.show_search_box || self.scrolling.search_text().is_empty() {
            return self.cached_category_keys(&self.cached_active_category_id());
        }
        self.ensure_category_snapshot();
        let all_keys = self.cached_category_keys("all");
        let scene = self.preview_scene();
        let mut result = Vec::new();
        for key in &all_keys {
            if let Some(scene) = scene {
                // SAFETY: the preview scene outlives the draw call.
                let sample = unsafe { &*scene }.find_item(key);
                if let Some(sample) = sample {
                    if name_matches_query(&sample.title, &self.scrolling.search_text()) {
                        result.push(key.clone());
                    }
                }
                continue;
            }
            let Some(app) = self.app() else {
                continue;
            };
            let Some(index) = app.find_item_index_by_key(key) else {
                continue;
            };
            let Some(item_ptr) = app.desktop_item_ptr(index) else {
                continue;
            };
            // SAFETY: the desktop model owns the item.
            if name_matches_query(&unsafe { &*item_ptr }.name, &self.scrolling.search_text()) {
                result.push(key.clone());
            }
        }
        *self.search_result_cache.borrow_mut() = result.clone();
        result
    }

    /// Legacy `GetCategoryDisplayLabel`.
    #[must_use]
    pub fn category_display_label(&self, category_id: &str) -> String {
        let Some(app) = self.app() else {
            return category_id.to_owned();
        };
        get_category_label(&app.category_settings(), category_id)
    }

    /// Legacy `CollectTopLevelDesktopItems`.
    pub fn collect_top_level_desktop_items(&mut self) -> bool {
        if self.data_ptr().is_none() || self.app().is_none() {
            return false;
        }
        let Some(app) = self.app() else {
            return false;
        };
        let item_count = app.desktop_item_count();
        let Some(data_ptr) = self.data_ptr() else {
            return false;
        };

        let mut existing: HashSet<String> = HashSet::new();
        // SAFETY: the desktop model owns the widget data.
        for key in unsafe { &(*data_ptr).item_keys } {
            existing.insert(to_upper_invariant(key));
        }

        let mut collected: Vec<String> = Vec::new();
        for index in 0..item_count {
            let Some(item_ptr) = app.desktop_item_ptr(index) else {
                continue;
            };
            // SAFETY: the desktop model owns the item.
            let item = unsafe { &*item_ptr };
            if !is_collectable(item) || app.is_item_in_any_widget(index) {
                continue;
            }
            let key = to_upper_invariant(&item.layout_key);
            if key.is_empty() || existing.contains(&key) {
                continue;
            }
            collected.push(key.clone());
            existing.insert(key);
        }
        if collected.is_empty() {
            return false;
        }

        // SAFETY: the desktop model owns the widget data.
        unsafe {
            (*data_ptr).item_keys.extend(collected);
            (*data_ptr).scroll_offset = 0;
        }
        self.invalidate_category_snapshot();
        let active = unsafe { (*data_ptr).active_category_id.clone() };
        if active.is_empty() {
            let cached = self.cached_active_category_id();
            // SAFETY: the desktop model owns the widget data.
            unsafe {
                (*data_ptr).active_category_id = cached;
            }
        }
        self.scrolling.container.invalidate_slots();
        true
    }

    /// Legacy `PruneUncollectableItems`.
    pub fn prune_uncollectable_items(&mut self) -> bool {
        if self.data_ptr().is_none() || self.app().is_none() {
            return false;
        }
        let Some(data_ptr) = self.data_ptr() else {
            return false;
        };
        let Some(app) = self.app() else {
            return false;
        };
        // SAFETY: the desktop model owns the widget data.
        let old_size = unsafe { (*data_ptr).item_keys.len() };
        // SAFETY: the desktop model owns the widget data.
        let keys = unsafe { (*data_ptr).item_keys.clone() };
        let mut retained = Vec::with_capacity(keys.len());
        let mut removed = false;
        for key in keys {
            let item_index = app.find_item_index_by_key(&key);
            let uncollectable = item_index.is_some_and(|index| {
                app.desktop_item_ptr(index)
                    .is_some_and(|ptr| !is_collectable(unsafe { &*ptr }))
            });
            if uncollectable {
                removed = true;
            } else {
                retained.push(key);
            }
        }
        if !removed {
            return false;
        }
        let cached_active = {
            // SAFETY: the desktop model owns the widget data.
            unsafe {
                (*data_ptr).item_keys = retained;
                (*data_ptr).scroll_offset = 0;
            }
            self.invalidate_category_snapshot();
            self.cached_active_category_id()
        };
        // SAFETY: the desktop model owns the widget data.
        unsafe {
            (*data_ptr).active_category_id = cached_active;
        }
        self.scrolling.container.invalidate_slots();
        let new_size = unsafe { (*data_ptr).item_keys.len() };
        new_size != old_size
    }

    /// Legacy `GetSearchBoxRect`.
    #[must_use]
    pub fn search_box_rect(&self) -> RECT {
        self.scrolling
            .categorized_search_box_rect(self.data().is_some_and(|data| data.show_search_box))
    }

    /// Legacy `FileCategoryTabsRect`.
    #[must_use]
    pub fn tabs_rect(&self) -> RECT {
        let visible = self.data().is_some_and(|data| data.show_file_categories);
        self.scrolling
            .categorized_tabs_rect(visible, self.search_box_rect())
    }

    /// Legacy `FileCategoryContentRect`.
    #[must_use]
    pub fn content_rect(&self) -> RECT {
        let mut body = self.scrolling.container.body_rect();
        inflate(&mut body, -self.widget().cu(4.0), -self.widget().cu(8.0));
        if is_rect_empty_rect(&body) {
            return RECT::default();
        }
        let tabs = self.tabs_rect();
        let search = self.search_box_rect();
        let searching = self.data().is_some_and(|data| data.show_search_box)
            && self.scrolling.is_search_active();
        body.top = resolve_categorized_content_top(
            body.top,
            body.bottom,
            !searching && !is_rect_empty_rect(&tabs),
            tabs.bottom,
            !is_rect_empty_rect(&search),
            search.bottom,
            self.scrolling.categorized_tab_row_offset(),
            self.widget().cu(38.0),
            self.widget().cu(8.0),
            self.widget().cu(4.0),
        );
        body
    }

    fn tab_display_text(&self, category_id: &str) -> String {
        if self.app().is_none() {
            return category_id.to_owned();
        }
        format!(
            "{} {}",
            self.category_display_label(category_id),
            self.cached_category_keys(category_id).len()
        )
    }

    fn tab_widths(&self, available_width: i32) -> Vec<i32> {
        let tabs = self.cached_visible_category_ids();
        let labels: Vec<String> = tabs
            .iter()
            .map(|category_id| self.tab_display_text(category_id))
            .collect();
        self.scrolling
            .build_categorized_tab_widths(&labels, available_width)
    }

    /// Legacy `GetContentViewportRect`.
    #[must_use]
    pub fn content_viewport_rect(&self) -> RECT {
        self.content_rect()
    }

    /// Legacy `ApplyMarqueeSelection`.
    pub fn apply_marquee_selection(&self, content_rect: RECT) {
        let Some(data_ptr) = self.data_ptr() else {
            return;
        };
        let Some(app) = self.app() else {
            return;
        };
        // SAFETY: the desktop model owns the widget data.
        let keys = unsafe { (*data_ptr).item_keys.clone() };
        for key in &keys {
            if let Some(index) = app.find_item_index_by_key(key) {
                if let Some(item_ptr) = app.desktop_item_ptr(index) {
                    // SAFETY: the desktop model owns the item.
                    unsafe { (*item_ptr).selected = false };
                }
            }
        }
        let visible_keys = self.search_result_keys();
        let scroll = self.scrolling.scroll_offset(self.max_scroll_offset());
        for (index, key) in visible_keys.iter().enumerate() {
            let Some(item_index) = app.find_item_index_by_key(key) else {
                continue;
            };
            let Some(item_ptr) = app.desktop_item_ptr(item_index) else {
                continue;
            };
            let mut item_rect = self.item_rect(index);
            item_rect.top += scroll;
            item_rect.bottom += scroll;
            let selected = rects_intersect(&item_rect, &content_rect);
            // SAFETY: the desktop model owns the item.
            unsafe { (*item_ptr).selected = selected };
        }
    }

    fn compact_grid_metrics(&self) -> Option<(i32, i32)> {
        let data = self.data()?;
        let app = self.app()?;
        super::widget_base::widget_compact_grid_metrics(app, data)
    }

    /// Legacy `FileCategoryCellHeight`.
    fn cell_height(&self) -> i32 {
        if let Some((height, _)) = self.compact_grid_metrics() {
            return height;
        }
        let Some(data) = self.data() else {
            return MIN_CELL_HEIGHT;
        };
        for page in self.pages() {
            if page.id == data.grid_cell.page_id {
                return page.cell_height;
            }
        }
        MIN_CELL_HEIGHT
    }

    /// Vertical gap between grid rows: 「隐藏名称时的行间距」 when the widget
    /// hides item names, otherwise the rows are contiguous.
    fn row_gap_y(&self) -> i32 {
        self.compact_grid_metrics().map_or(0, |(_, gap)| gap)
    }

    /// Legacy `FileCategoryContentHeight`.
    fn content_height(&self, item_count: usize) -> i32 {
        let Some(data) = self.data() else {
            return 0;
        };
        if data.date_headers && (!data.show_search_box || !self.scrolling.is_search_active()) {
            self.ensure_layout();
            let segments = self.layout_cache.borrow();
            return segments
                .last()
                .map_or(0, |segment| segment.y + segment.height);
        }
        if data.list_mode {
            return item_count as i32 * self.widget().cu(38.0);
        }
        let columns = data.grid_span.columns.max(1);
        let rows = item_count.div_ceil(columns as usize) as i32;
        if rows <= 0 {
            return 0;
        }
        rows * self.cell_height() + (rows - 1) * self.row_gap_y()
    }

    /// Legacy `FileCategoryMaxScrollOffset`.
    #[must_use]
    pub fn max_scroll_offset(&self) -> i32 {
        if self.data().is_none() {
            return 0;
        }
        let content = self.content_rect();
        let content_height = (content.bottom - content.top).max(1);
        (self.content_height(self.search_result_keys().len()) - content_height
            + self.widget().cu(MIN_CELL_HEIGHT as f32 / 2.0))
        .max(0)
    }

    /// Legacy `FileCategoryItemRect`.
    #[must_use]
    pub fn item_rect(&self, linear_index: usize) -> RECT {
        let Some(data) = self.data() else {
            return RECT::default();
        };
        let content = self.content_rect();
        let scroll = data.scroll_offset.clamp(0, self.max_scroll_offset());
        if data.date_headers && (!data.show_search_box || !self.scrolling.is_search_active()) {
            self.ensure_layout();
            let segments = self.layout_cache.borrow();
            for segment in segments.iter() {
                if segment.is_header {
                    continue;
                }
                if linear_index >= segment.first_item_index
                    && linear_index < segment.first_item_index + segment.item_count
                {
                    let relative = linear_index - segment.first_item_index;
                    if data.list_mode {
                        let item_height = self.widget().cu(38.0);
                        let y = segment.y + relative as i32 * item_height;
                        let mut rect = make_rect(
                            content.left,
                            content.top + y - scroll,
                            content.right,
                            content.top + y + item_height - scroll,
                        );
                        inflate(&mut rect, -self.widget().cu(4.0), -self.widget().cu(2.0));
                        return rect;
                    }
                    let columns = data.grid_span.columns.max(1);
                    let row = (relative / columns as usize) as i32;
                    let column = (relative % columns as usize) as i32;
                    let item_width = ((content.right - content.left) / columns).max(1);
                    let cell_height = self.cell_height();
                    let y = segment.y + row * (cell_height + self.row_gap_y());
                    return make_rect(
                        content.left + column * item_width,
                        content.top + y - scroll,
                        if column + 1 == columns {
                            content.right
                        } else {
                            content.left + (column + 1) * item_width
                        },
                        content.top + y + cell_height - scroll,
                    );
                }
            }
            return RECT::default();
        }

        if data.list_mode {
            let item_height = self.widget().cu(38.0);
            let mut rect = make_rect(
                content.left,
                content.top + linear_index as i32 * item_height - scroll,
                content.right,
                content.top + (linear_index as i32 + 1) * item_height - scroll,
            );
            inflate(&mut rect, -self.widget().cu(4.0), -self.widget().cu(2.0));
            return rect;
        }

        let columns = data.grid_span.columns.max(1);
        let column = (linear_index as i32) % columns;
        let row = (linear_index as i32) / columns;
        let item_width = ((content.right - content.left) / columns).max(1);
        let cell_height = self.cell_height();
        let row_step = cell_height + self.row_gap_y();
        make_rect(
            content.left + column * item_width,
            content.top + row * row_step - scroll,
            if column + 1 == columns {
                content.right
            } else {
                content.left + (column + 1) * item_width
            },
            content.top + row * row_step + cell_height - scroll,
        )
    }

    fn toggle_rect(&self) -> RECT {
        let handle = self.scrolling.container.move_handle_rect();
        let bar_scale = self.widget().bar_scale();
        let button_size = self.widget().cu(14.0 * bar_scale);
        let gap = self.widget().cu(4.0 * bar_scale);
        let resize_reserve = self.widget().cu(20.0 * bar_scale);
        make_rect(
            handle.right - resize_reserve - gap - button_size,
            handle.top + (handle.bottom - handle.top - button_size) / 2,
            handle.right - resize_reserve - gap,
            handle.top + (handle.bottom - handle.top + button_size) / 2,
        )
    }

    fn date_toggle_rect(&self) -> RECT {
        let handle = self.scrolling.container.move_handle_rect();
        let bar_scale = self.widget().bar_scale();
        let button_size = self.widget().cu(14.0 * bar_scale);
        let gap = self.widget().cu(4.0 * bar_scale);
        let gap_between = self.widget().cu(7.0 * bar_scale);
        let resize_reserve = self.widget().cu(20.0 * bar_scale);
        let right = handle.right - resize_reserve - gap - button_size - gap_between;
        let height = handle.bottom - handle.top;
        make_rect(
            right - button_size,
            handle.top + (height - button_size) / 2,
            right,
            handle.top + (height + button_size) / 2,
        )
    }

    fn tab_rect(&self, index: usize) -> RECT {
        let tabs = self.cached_visible_category_ids();
        if index >= tabs.len() {
            return RECT::default();
        }
        let tabs_rect = self.tabs_rect();
        if is_rect_empty_rect(&tabs_rect) {
            return RECT::default();
        }
        let widths = self.tab_widths(tabs_rect.right - tabs_rect.left);
        if index >= widths.len() {
            return RECT::default();
        }
        let total_width: i32 = widths.iter().sum();
        let max_scroll = (total_width - (tabs_rect.right - tabs_rect.left)).max(0);
        let data = self.data();
        let scroll = data
            .map_or(0, |data| data.tab_scroll_offset)
            .clamp(0, max_scroll);
        let mut start_x = tabs_rect.left - scroll;
        for width in widths.iter().take(index) {
            start_x += *width;
        }
        let mut rect = make_rect(
            start_x,
            tabs_rect.top,
            start_x + widths[index],
            tabs_rect.bottom,
        );
        inflate(&mut rect, -self.widget().cu(2.0), -self.widget().cu(2.0));
        clip_to_viewport(
            &RuleRect::new(rect.left, rect.top, rect.right, rect.bottom),
            &RuleRect::new(
                tabs_rect.left,
                tabs_rect.top,
                tabs_rect.right,
                tabs_rect.bottom,
            ),
        )
        .map_or_else(RECT::default, |clipped| {
            make_rect(clipped.left, clipped.top, clipped.right, clipped.bottom)
        })
    }

    /// Legacy `InsertIndexForVisibleSlot`.
    fn insert_index_for_visible_slot(&self, visible_index: usize) -> usize {
        let Some(data) = self.data() else {
            return 0;
        };
        let visible_keys = self.search_result_keys();
        if visible_index < visible_keys.len() {
            let anchor = to_upper_invariant(&visible_keys[visible_index]);
            for (index, key) in data.item_keys.iter().enumerate() {
                if to_upper_invariant(key) == anchor {
                    return index;
                }
            }
        }
        data.item_keys.len()
    }

    fn get_slot_item(&self, index: usize) -> Option<ItemPtr> {
        let keys = self.search_result_keys();
        if index >= keys.len() {
            return None;
        }
        let app_host = self.app().map(|app| app.item_render_host_ptr());
        if let Some(scene) = self.preview_scene() {
            // SAFETY: the preview scene outlives the draw call.
            let item_ptr = unsafe { (*scene).find_desktop_item(&keys[index])? };
            let icon = Box::new(DesktopIcon::new(
                item_ptr as *mut DesktopItem,
                Some(self.self_ptr()),
                app_host,
            ));
            let mut cache = self.slot_item_cache.borrow_mut();
            cache.push(icon);
            let icon = cache.last_mut().expect("just pushed");
            return Some(&mut **icon as *mut DesktopIcon as *mut dyn Item);
        }
        let app = self.app()?;
        let item_index = app.find_item_index_by_key(&keys[index])?;
        let item_ptr = app.desktop_item_ptr(item_index)?;
        let icon = Box::new(DesktopIcon::new(item_ptr, Some(self.self_ptr()), app_host));
        let mut cache = self.slot_item_cache.borrow_mut();
        cache.push(icon);
        let icon = cache.last_mut().expect("just pushed");
        Some(&mut **icon as *mut DesktopIcon as *mut dyn Item)
    }

    pub fn member_item(&self, index: usize) -> Option<ItemPtr> {
        let keys = self.search_result_keys();
        if index >= keys.len() {
            return None;
        }
        let app = self.app()?;
        let item_index = app.find_item_index_by_key(&keys[index])?;
        let item_ptr = app.desktop_item_ptr(item_index)?;
        let app_host = app.item_render_host_ptr();
        let icon = Box::new(DesktopIcon::new(
            item_ptr,
            Some(self.self_ptr()),
            Some(app_host),
        ));
        let mut cache = self.drag_source_cache.borrow_mut();
        cache.push(icon);
        let icon = cache.last_mut().expect("just pushed");
        Some(&mut **icon as *mut DesktopIcon as *mut dyn Item)
    }

    /// Legacy `GetSelectedMemberIndices`.
    #[must_use]
    pub fn selected_member_indices(&self) -> Vec<usize> {
        let mut result = Vec::new();
        let Some(app) = self.app() else {
            return result;
        };
        let keys = self.search_result_keys();
        for (index, key) in keys.iter().enumerate() {
            let Some(item_index) = app.find_item_index_by_key(key) else {
                continue;
            };
            let Some(item_ptr) = app.desktop_item_ptr(item_index) else {
                continue;
            };
            // SAFETY: the desktop model owns the item.
            if unsafe { (*item_ptr).selected } {
                result.push(index);
            }
        }
        result
    }

    /// Legacy `ReorderMembers`.
    pub fn reorder_members(&mut self, indices: &[usize], insert_before: usize) {
        if self.data().is_none() || self.app().is_none() {
            return;
        }
        let Some(data) = self.data() else {
            return;
        };
        if data.date_headers {
            return;
        }
        let Some(app) = self.app() else {
            return;
        };
        let mut moving = indices.to_vec();
        if moving.is_empty() {
            // Compatibility fallback for callers without a captured
            // `DragSourceList`; mirrors the legacy selection rediscovery.
            for (index, key) in data.item_keys.iter().enumerate() {
                let Some(item_index) = app.find_item_index_by_key(key) else {
                    continue;
                };
                let Some(item_ptr) = app.desktop_item_ptr(item_index) else {
                    continue;
                };
                // SAFETY: the desktop model owns the item.
                if unsafe { (*item_ptr).selected } {
                    moving.push(index);
                }
            }
        }
        if moving.is_empty() {
            return;
        }
        let Some(data_ptr) = self.data_ptr() else {
            return;
        };
        // SAFETY: the desktop model owns the widget data.
        let reordered = {
            let keys = unsafe { (*data_ptr).item_keys.clone() };
            reorder_items(&keys, &moving, insert_before)
        };
        // SAFETY: the desktop model owns the widget data.
        unsafe {
            (*data_ptr).item_keys = reordered;
        }
        self.invalidate_category_snapshot();
        self.scrolling.container.invalidate_slots();
    }

    /// Legacy `GetSlotCount`.
    #[must_use]
    pub fn slot_count(&self) -> usize {
        if self.data().is_none() {
            return 0;
        }
        self.search_result_keys().len()
    }

    /// Legacy `GetItemHeight`.
    #[must_use]
    pub fn item_height(&self) -> i32 {
        let Some(data) = self.data() else {
            return self.widget().cu(38.0);
        };
        if data.list_mode {
            self.widget().cu(38.0)
        } else {
            self.cell_height()
        }
    }

    /// Legacy `GetItemWidth`.
    #[must_use]
    pub fn item_width(&self) -> i32 {
        let Some(data) = self.data() else {
            return 92;
        };
        if data.list_mode {
            return 92;
        }
        let content = self.content_rect();
        ((content.right - content.left) / data.grid_span.columns.max(1)).max(1)
    }

    /// Legacy `GetMaxScrollOffset`.
    #[must_use]
    pub fn get_max_scroll_offset(&self) -> i32 {
        self.max_scroll_offset()
    }

    /// Legacy `GetTotalContentHeight`.
    #[must_use]
    pub fn total_content_height(&self) -> i32 {
        self.content_height(self.search_result_keys().len())
    }

    /// Legacy `GetVisibleContentHeight`.
    #[must_use]
    pub fn visible_content_height(&self) -> i32 {
        let content = self.content_rect();
        (content.bottom - content.top).max(1)
    }

    /// Legacy `GetDropInsertIndex`.
    #[must_use]
    pub fn drop_insert_index(&self, target_slot: Option<*mut Slot>, region: HitRegion) -> usize {
        let visible_insert = target_slot.map_or_else(
            || self.slot_count(),
            |slot| {
                // SAFETY: the caller hands us a slot from this container.
                unsafe { (*slot).index() }
            },
        );
        let mut visible_insert = visible_insert;
        if target_slot.is_some() && region == HitRegion::SortAfter {
            visible_insert += 1;
        }
        self.insert_index_for_visible_slot(visible_insert)
    }

    /// Legacy `AllowsDesktopKey`.
    #[must_use]
    pub fn allows_desktop_key(&self, key: &str) -> bool {
        let Some(app) = self.app() else {
            return false;
        };
        let Some(index) = app.find_item_index_by_key(key) else {
            return false;
        };
        app.desktop_item_ptr(index)
            .is_some_and(|ptr| is_collectable(unsafe { &*ptr }))
    }

    fn build_file_slots(&mut self) -> Vec<Slot> {
        self.slot_item_cache.borrow_mut().clear();
        let Some(data_ptr) = self.widget().data() else {
            return Vec::new();
        };
        // SAFETY: the desktop model owns the widget data.
        let data = unsafe { (*data_ptr).clone() };
        let keys = self.search_result_keys();
        if keys.is_empty() {
            return Vec::new();
        }

        let content = self.content_rect();
        let visible_height = (content.bottom - content.top).max(1);
        let scroll = data.scroll_offset.clamp(0, self.max_scroll_offset());

        let mut slots = Vec::new();
        if data.date_headers && (!data.show_search_box || !self.scrolling.is_search_active()) {
            self.ensure_layout();
            let segments = self.layout_cache.borrow().clone();
            let visible_top = scroll;
            let visible_bottom = scroll + visible_height;
            let columns = if data.list_mode {
                1
            } else {
                data.grid_span.columns.max(1)
            };
            let total_items = keys.len();
            for segment in &segments {
                if segment.is_header {
                    continue;
                }
                let segment_top = segment.y;
                let segment_bottom = segment.y + segment.height;
                if segment_bottom <= visible_top || segment_top >= visible_bottom {
                    continue;
                }
                let mut first_in_segment: usize;
                let mut last_in_segment: usize;
                if data.list_mode {
                    let item_height = self.widget().cu(38.0).max(1);
                    first_in_segment = segment.first_item_index
                        + (0.max(visible_top - segment_top) / item_height) as usize;
                    last_in_segment = segment.first_item_index
                        + segment.item_count.min(
                            (1.max((visible_bottom - segment_top + item_height - 1) / item_height))
                                as usize,
                        );
                } else {
                    let row_step = (self.cell_height() + self.row_gap_y()).max(1);
                    let first_row = (0.max(visible_top - segment_top) / row_step) as usize;
                    let last_row = ((segment.item_count.div_ceil(columns as usize)) as i32)
                        .min(1.max((visible_bottom - segment_top + row_step - 1) / row_step))
                        as usize;
                    first_in_segment = segment.first_item_index
                        + segment
                            .item_count
                            .min(first_row.saturating_mul(columns as usize));
                    last_in_segment = segment.first_item_index
                        + segment
                            .item_count
                            .min(last_row.saturating_mul(columns as usize));
                }
                first_in_segment = first_in_segment.saturating_sub(1);
                if last_in_segment < total_items {
                    last_in_segment += 1;
                }
                first_in_segment = first_in_segment.max(segment.first_item_index);
                last_in_segment =
                    last_in_segment.min(segment.first_item_index + segment.item_count);
                for index in first_in_segment..last_in_segment {
                    let cell = self.item_rect(index);
                    if is_rect_empty_rect(&cell) {
                        continue;
                    }
                    let mut slot = Slot::new(Some(self.self_ptr()), cell, index);
                    if let Some(item) = self.get_slot_item(index) {
                        // SAFETY: the item is owned by the render host.
                        unsafe { (*item).set_bounds(cell) };
                        slot.set_item(Some(item));
                    }
                    slots.push(slot);
                }
            }
            return slots;
        }

        let first_index: usize;
        let last_index: usize;
        if data.list_mode {
            let item_height = self.widget().cu(38.0);
            let first_row = 0.max(scroll / item_height - 1);
            let last_row = (scroll + visible_height + item_height - 1) / item_height + 1;
            first_index = first_row as usize;
            last_index = keys.len().min(last_row.max(first_row) as usize);
        } else {
            let columns = data.grid_span.columns.max(1);
            let row_step = (self.cell_height() + self.row_gap_y()).max(1);
            let first_row = 0.max(scroll / row_step - 1);
            let last_row = (scroll + visible_height + row_step - 1) / row_step + 1;
            first_index = keys.len().min((first_row * columns) as usize);
            last_index = keys.len().min((last_row.max(first_row) * columns) as usize);
        }

        slots.reserve(last_index - first_index);
        for index in first_index..last_index {
            let cell = self.item_rect(index);
            if is_rect_empty_rect(&cell) {
                continue;
            }
            let mut slot = Slot::new(Some(self.self_ptr()), cell, index);
            if let Some(item) = self.get_slot_item(index) {
                // SAFETY: the item is owned by the render host.
                unsafe { (*item).set_bounds(cell) };
                slot.set_item(Some(item));
            }
            slots.push(slot);
        }
        slots
    }

    /// Legacy `DrawContent`.
    pub fn draw_content(&self, context: &ID2D1DeviceContext, _body: RECT) {
        let Some(data) = self.data() else {
            return;
        };
        let Some(app) = self.app() else {
            return;
        };
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };
        let preview = self.widget().is_preview_rendering();
        let privacy_active = data.privacy_mode
            && !app.drag_session_active()
            && !app.external_drag_active()
            && !pt_in_rect(&data.bounds, app.last_mouse_point());
        let light = app.is_light_content_theme();

        self.scrolling
            .draw_search_box(context, self.search_box_rect());

        let empty_body_text = |rect: RECT, key: &str| {
            let centered = self.widget().cu_text_format(13.0, false, true);
            let light_centered = if light {
                self.widget()
                    .cu_text_format_weight(13.0, DWRITE_FONT_WEIGHT_LIGHT, true)
            } else {
                None
            };
            let format = if light && light_centered.is_some() {
                light_centered
            } else {
                centered.or_else(|| app.fallback_list_item_text_format())
            };
            app.draw_d2d_text(
                &target,
                &l10n::tr(key),
                rect,
                format.as_ref(),
                if light {
                    color(0.0, 0.0, 0.0, 0.88)
                } else {
                    color(1.0, 1.0, 1.0, 0.72)
                },
                DWRITE_WORD_WRAPPING_WRAP,
            );
        };

        let searching = data.show_search_box && !self.scrolling.search_text().is_empty();
        if searching {
            let keys = self.search_result_keys();
            let content = self.content_viewport_rect();
            if is_rect_empty_rect(&content) {
                return;
            }
            if keys.is_empty() {
                let mut empty = self.scrolling.container.body_rect();
                inflate(&mut empty, -self.widget().cu(12.0), -self.widget().cu(12.0));
                empty_body_text(empty, "widget.categories.no_results");
                return;
            }
            let clip = app.to_d2d_rect(content);
            // SAFETY: paired with PopAxisAlignedClip below.
            unsafe { context.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
            for slot in self.scrolling.container.cached_slots() {
                let index = slot.index();
                if index >= keys.len() {
                    continue;
                }
                let cell = slot.bounds();
                if cell.bottom <= content.top || cell.top >= content.bottom {
                    continue;
                }
                let Some(icon) = slot.item().map(|item| item as *mut DesktopIcon) else {
                    continue;
                };
                // SAFETY: the icon outlives the draw call.
                let item_ptr = unsafe { (*icon).desktop_item() };
                if item_ptr.is_null() {
                    continue;
                }
                // SAFETY: the desktop model owns the item.
                let item = unsafe { &*item_ptr };
                if !data.list_mode {
                    if privacy_active {
                        self.scrolling
                            .draw_privacy_placeholder(context, cell, &item.name, false, true);
                    } else {
                        let body_rect = self.scrolling.container.body_rect();
                        let hovered = !preview
                            && !item.selected
                            && pt_in_rect(&cell, app.last_mouse_point())
                            && pt_in_rect(&body_rect, app.last_mouse_point());
                        // SAFETY: the icon is boxed in the slot item cache.
                        unsafe {
                            (*icon).draw_with_options(
                                &target,
                                cell,
                                if item.selected {
                                    2
                                } else if hovered {
                                    1
                                } else {
                                    0
                                },
                                light,
                                true,
                            )
                        };
                    }
                    continue;
                }
                if privacy_active {
                    self.scrolling
                        .draw_privacy_placeholder(context, cell, &item.name, false, true);
                } else {
                    self.scrolling.draw_list_item(
                        context,
                        cell,
                        bitmap_handle(&item.icon_bitmap),
                        item.sys_icon_index,
                        &item.name,
                        item.selected,
                    );
                }
            }
            // SAFETY: paired with PushAxisAlignedClip above.
            unsafe { context.PopAxisAlignedClip() };
            return;
        }

        let category_ids = self.cached_visible_category_ids();
        if category_ids.is_empty() {
            let mut empty = self.scrolling.container.body_rect();
            inflate(&mut empty, -self.widget().cu(12.0), -self.widget().cu(12.0));
            empty_body_text(empty, "widget.categories.no_scattered_files");
            return;
        }

        let active_category = self.cached_active_category_id();
        let tabs_rect = self.tabs_rect();
        if !is_rect_empty_rect(&tabs_rect) {
            let clip = app.to_d2d_rect(tabs_rect);
            // SAFETY: paired with PopAxisAlignedClip below.
            unsafe { context.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
            for (index, category_id) in category_ids.iter().enumerate() {
                let tab = self.tab_rect(index);
                if is_rect_empty_rect(&tab) {
                    continue;
                }
                let active = *category_id == active_category;
                let hovered = !preview && pt_in_rect(&tab, app.last_mouse_point());
                let label = self.tab_display_text(category_id);
                self.scrolling
                    .draw_categorized_tab(context, tab, &label, active, hovered);
            }
            // SAFETY: paired with PushAxisAlignedClip above.
            unsafe { context.PopAxisAlignedClip() };
        }

        let keys = self.cached_category_keys(&active_category);
        let content = self.content_rect();
        if is_rect_empty_rect(&content) {
            return;
        }

        let clip = app.to_d2d_rect(content);
        // SAFETY: paired with PopAxisAlignedClip below.
        unsafe { context.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };

        if data.date_headers && !searching {
            self.ensure_layout();
            let header_format = self.widget().cu_text_format(13.0, false, false);
            let light_header_format = if light {
                self.widget()
                    .cu_text_format_weight(13.0, DWRITE_FONT_WEIGHT_LIGHT, false)
            } else {
                None
            };
            let scroll = data.scroll_offset.clamp(0, self.max_scroll_offset());
            let segments = self.layout_cache.borrow().clone();
            for segment in &segments {
                if !segment.is_header {
                    continue;
                }
                let header_rect = make_rect(
                    content.left,
                    content.top.max(content.top + segment.y - scroll),
                    content.right,
                    content
                        .bottom
                        .min(content.top + segment.y + segment.height - scroll),
                );
                if header_rect.top >= header_rect.bottom {
                    continue;
                }
                let mut label_rect = header_rect;
                label_rect.left += self.widget().cu(8.0);
                inflate(&mut label_rect, 0, -self.widget().cu(8.0));
                let format = if light && light_header_format.is_some() {
                    light_header_format.clone()
                } else {
                    header_format
                        .clone()
                        .or_else(|| app.fallback_list_item_text_format())
                };
                app.draw_d2d_text(
                    &target,
                    &segment.label,
                    label_rect,
                    format.as_ref(),
                    if light {
                        color(0.0, 0.0, 0.0, 0.72)
                    } else {
                        color(1.0, 1.0, 1.0, 0.52)
                    },
                    DWRITE_WORD_WRAPPING_NO_WRAP,
                );
            }
        }

        for slot in self.scrolling.container.cached_slots() {
            let index = slot.index();
            if index >= keys.len() {
                continue;
            }
            let cell = slot.bounds();
            if cell.bottom <= content.top || cell.top >= content.bottom {
                continue;
            }
            let Some(icon) = slot.item().map(|item| item as *mut DesktopIcon) else {
                continue;
            };
            // SAFETY: the icon outlives the draw call.
            let item_ptr = unsafe { (*icon).desktop_item() };
            if item_ptr.is_null() {
                continue;
            }
            // SAFETY: the desktop model owns the item.
            let item = unsafe { &*item_ptr };
            if !data.list_mode {
                if privacy_active {
                    self.scrolling
                        .draw_privacy_placeholder(context, cell, &item.name, false, true);
                } else {
                    let body_rect = self.scrolling.container.body_rect();
                    let hovered = !preview
                        && !item.selected
                        && pt_in_rect(&cell, app.last_mouse_point())
                        && pt_in_rect(&body_rect, app.last_mouse_point());
                    // SAFETY: the icon is boxed in the slot item cache.
                    unsafe {
                        (*icon).draw_with_options(
                            &target,
                            cell,
                            if item.selected {
                                2
                            } else if hovered {
                                1
                            } else {
                                0
                            },
                            light,
                            true,
                        )
                    };
                }
                continue;
            }
            if privacy_active {
                self.scrolling
                    .draw_privacy_placeholder(context, cell, &item.name, false, true);
            } else {
                self.scrolling.draw_list_item(
                    context,
                    cell,
                    bitmap_handle(&item.icon_bitmap),
                    item.sys_icon_index,
                    &item.name,
                    item.selected,
                );
            }
        }
        // SAFETY: paired with PushAxisAlignedClip above.
        unsafe { context.PopAxisAlignedClip() };
    }

    /// Legacy `DrawButtons`.
    pub fn draw_buttons(&self, context: &ID2D1DeviceContext, handle_rect: RECT, _hovered: bool) {
        let Some(data) = self.data() else {
            return;
        };
        let Some(app) = self.app() else {
            return;
        };
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };
        let light = app.is_light_content_theme();
        let bar_scale = self.widget().bar_scale();
        let button_size = self.widget().cu(14.0 * bar_scale);
        let gap = self.widget().cu(4.0 * bar_scale);
        let gap_between = self.widget().cu(7.0 * bar_scale);
        let resize_reserve = self.widget().cu(20.0 * bar_scale);
        let height = handle_rect.bottom - handle_rect.top;
        let toggle = make_rect(
            handle_rect.right - resize_reserve - gap - button_size,
            handle_rect.top + (height - button_size) / 2,
            handle_rect.right - resize_reserve - gap,
            handle_rect.top + (height + button_size) / 2,
        );
        let right = handle_rect.right - resize_reserve - gap - button_size - gap_between;
        let date_toggle = make_rect(
            right - button_size,
            handle_rect.top + (height - button_size) / 2,
            right,
            handle_rect.top + (height + button_size) / 2,
        );
        let fluent_format = self
            .widget()
            .cu_fluent_text_format(14.0 * bar_scale)
            .or_else(|| app.fluent_icon_text_format())
            .or_else(|| app.fallback_list_item_text_format());
        let preview = self.widget().is_preview_rendering();

        let date_hot = !preview && pt_in_rect(&date_toggle, app.last_mouse_point());
        let date_color = if light {
            if data.date_headers {
                if date_hot {
                    color(0.10, 0.12, 0.16, 0.85)
                } else {
                    color(0.10, 0.12, 0.16, 0.50)
                }
            } else if date_hot {
                color(0.10, 0.12, 0.16, 0.45)
            } else {
                color(0.10, 0.12, 0.16, 0.25)
            }
        } else if data.date_headers {
            if date_hot {
                color(1.0, 1.0, 1.0, 0.95)
            } else {
                color(1.0, 1.0, 1.0, 0.55)
            }
        } else if date_hot {
            color(1.0, 1.0, 1.0, 0.50)
        } else {
            color(1.0, 1.0, 1.0, 0.28)
        };
        app.draw_d2d_text(
            &target,
            K_DATE_HEADER,
            date_toggle,
            fluent_format.as_ref(),
            date_color,
            DWRITE_WORD_WRAPPING_NO_WRAP,
        );

        let hot = !preview && pt_in_rect(&toggle, app.last_mouse_point());
        let toggle_color = if light {
            if hot {
                color(0.10, 0.12, 0.16, 0.85)
            } else {
                color(0.10, 0.12, 0.16, 0.50)
            }
        } else if hot {
            color(1.0, 1.0, 1.0, 0.95)
        } else {
            color(1.0, 1.0, 1.0, 0.60)
        };
        app.draw_d2d_text(
            &target,
            if data.list_mode {
                "\u{F462}"
            } else {
                "\u{F4ED}"
            },
            toggle,
            fluent_format.as_ref(),
            toggle_color,
            DWRITE_WORD_WRAPPING_NO_WRAP,
        );
    }

    /// Legacy `CategoryIdAtPoint`.
    #[must_use]
    pub fn category_id_at_point(&self, pt: POINT) -> String {
        let Some(data) = self.data() else {
            return String::new();
        };
        if !data.show_file_categories {
            return String::new();
        }
        let categories = self.cached_visible_category_ids();
        for (index, category_id) in categories.iter().enumerate() {
            let tab = self.tab_rect(index);
            if pt_in_rect(&tab, pt) {
                return category_id.clone();
            }
        }
        String::new()
    }

    /// Legacy `IsPointInTabsRect`.
    #[must_use]
    pub fn is_point_in_tabs_rect(&self, pt: POINT) -> bool {
        let tabs = self.tabs_rect();
        !is_rect_empty_rect(&tabs) && pt_in_rect(&tabs, pt)
    }

    /// Legacy `TryScrollTabs`.
    pub fn try_scroll_tabs(&mut self, pt: POINT, delta: i32) -> bool {
        let Some(data) = self.data() else {
            return false;
        };
        if self.app().is_none() || !data.show_file_categories {
            return false;
        }
        let tabs = self.tabs_rect();
        if is_rect_empty_rect(&tabs) || !pt_in_rect(&tabs, pt) {
            return false;
        }
        let categories = self.cached_visible_category_ids();
        if categories.is_empty() {
            return false;
        }
        let widths = self.tab_widths(tabs.right - tabs.left);
        let max_scroll = (widths.iter().sum::<i32>() - (tabs.right - tabs.left)).max(0);
        if max_scroll <= 0 {
            return false;
        }
        if let Some(data) = self.scrolling.container.widget.data_mut() {
            data.tab_scroll_offset = (data.tab_scroll_offset - delta / 2).clamp(0, max_scroll);
        }
        true
    }

    /// Legacy `HitTestWidget`.
    #[must_use]
    pub fn file_hit_test_widget(&self, pt: POINT) -> WidgetHit {
        let base = self.scrolling.container.hit_test_widget(pt);
        if base == WidgetHit::None || self.data().is_none() {
            return base;
        }
        let Some(data) = self.data() else {
            return base;
        };
        if (!data.show_search_box || self.scrolling.search_text().is_empty())
            && !self.category_id_at_point(pt).is_empty()
        {
            return WidgetHit::CategoryTab;
        }
        let search_rect = self.search_box_rect();
        if !is_rect_empty_rect(&search_rect) && pt_in_rect(&search_rect, pt) {
            return WidgetHit::SearchBox;
        }
        if base == WidgetHit::MoveHandle {
            let date_toggle = self.date_toggle_rect();
            if pt_in_rect(&date_toggle, pt) {
                return WidgetHit::DateHeaderToggleBtn;
            }
            let toggle = self.toggle_rect();
            if pt_in_rect(&toggle, pt) {
                return WidgetHit::ListToggleBtn;
            }
        }
        base
    }

    /// Legacy `GetSelectedItems`.
    #[must_use]
    pub fn selected_items(&self) -> Vec<*mut dyn Item> {
        let mut cache = self.drag_source_cache.borrow_mut();
        cache.clear();
        let mut result = Vec::new();
        let Some(app) = self.app() else {
            return result;
        };
        let keys = self.search_result_keys();
        for (index, key) in keys.iter().enumerate() {
            let Some(item_index) = app.find_item_index_by_key(key) else {
                continue;
            };
            let Some(item_ptr) = app.desktop_item_ptr(item_index) else {
                continue;
            };
            // SAFETY: the desktop model owns the item.
            let selected = unsafe { (*item_ptr).selected };
            if !selected {
                continue;
            }
            let app_host = self.app().map(|app| app.item_render_host_ptr());
            let icon = Box::new(DesktopIcon::new(item_ptr, Some(self.self_ptr()), app_host));
            let mut icon = icon;
            Item::set_bounds(&mut *icon, self.item_rect(index));
            result.push(&mut *icon as *mut DesktopIcon as *mut dyn Item);
            cache.push(icon);
        }
        result
    }
}

impl Item for FileCategories {
    fn kind(&self) -> crate::core::item::ItemKind {
        crate::core::item::ItemKind::Widget
    }

    fn widget_data(&self) -> Option<*mut DesktopWidget> {
        self.widget().data()
    }

    fn title(&self) -> String {
        Item::title(self.widget())
    }

    fn path(&self) -> String {
        String::new()
    }

    fn icon_bitmap(&self) -> Option<HBITMAP> {
        None
    }

    fn bounds(&self) -> RECT {
        Item::bounds(self.widget())
    }

    fn set_bounds(&mut self, bounds: RECT) {
        if let Some(data) = self.scrolling.container.widget.data_mut() {
            data.bounds = bounds;
        }
    }

    fn is_selected(&self) -> bool {
        Item::is_selected(self.widget())
    }

    fn set_selected(&mut self, selected: bool) {
        if let Some(data) = self.scrolling.container.widget.data_mut() {
            data.selected = selected;
        }
    }

    fn container(&self) -> Option<ContainerPtr> {
        None
    }

    fn draw(&mut self, _context: &ID2D1RenderTarget, _rect: RECT, _state: i32) {}

    fn create_data_object(&mut self) -> Option<IDataObject> {
        None
    }
}

impl Container for FileCategories {
    fn title(&self) -> String {
        Item::title(self.widget())
    }

    fn slot_surface_kind(&self) -> SlotSurfaceKind {
        slot_contract::surface_for_widget_type(DesktopWidgetType::FileCategories)
    }

    fn slot_cache(&mut self) -> &mut SlotCache {
        &mut self.scrolling.container.cache
    }

    fn slot_cache_ref(&self) -> &SlotCache {
        &self.scrolling.container.cache
    }

    fn build_slots(&mut self) -> Vec<Slot> {
        self.build_file_slots()
    }

    fn on_items_dropped(
        &mut self,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        target_slot: *mut Slot,
        region: HitRegion,
        mods: i32,
    ) {
        let Some(app) = self.app() else {
            return;
        };
        app.execute_widget_drop(
            source_items,
            origin,
            self.self_ptr(),
            target_slot,
            region,
            mods,
        );
    }

    fn draw_chrome(&mut self, context: &ID2D1DeviceContext, mouse_pt: POINT) {
        let _ = self.slots();
        let metrics = WidgetScrollMetrics {
            scroll_offset: self.scrolling.scroll_offset(self.max_scroll_offset()),
            total_content_height: self.total_content_height(),
            visible_content_height: self.visible_content_height(),
        };
        self.scrolling.container.draw_chrome(
            context,
            mouse_pt,
            metrics,
            &|context, body| self.draw_content(context, body),
            &|context, handle, hovered| self.draw_buttons(context, handle, hovered),
        );
    }

    fn bounds(&self) -> RECT {
        Item::bounds(self.widget())
    }

    fn insertion_style(&self) -> BarStyle {
        self.scrolling.insertion_style()
    }

    fn selected_items(&self) -> Vec<*mut dyn Item> {
        self.selected_items()
    }

    fn hit_test_drag(&mut self, pt: POINT) -> (*mut Slot, HitRegion) {
        let (base_ptr, base_len) = {
            let slots = self.slots();
            (slots.as_ptr(), slots.len())
        };
        // SAFETY: the slot list is built and not mutated during this call.
        let slots = unsafe { std::slice::from_raw_parts(base_ptr, base_len) };
        let (base_index, base_region) =
            self.scrolling
                .container
                .hit_test_drag(slots, self.scrolling.single_column(), pt);
        let slot_ptr = match base_index {
            Some(index) => {
                let slots = self.slots();
                // SAFETY: `index` is within the built slot list.
                unsafe { slots.as_ptr().add(index) as *mut Slot }
            }
            None => std::ptr::null_mut(),
        };
        (slot_ptr, base_region)
    }

    fn drag_hint(
        &self,
        slot: *mut Slot,
        region: HitRegion,
        source_items: &[*mut dyn Item],
        origin: Option<ContainerPtr>,
        mods: i32,
    ) -> String {
        self.scrolling.container.drag_hint(
            self.self_ptr(),
            if slot.is_null() { None } else { Some(slot) },
            region,
            source_items,
            origin,
            mods,
        )
    }

    fn draw_drop_preview(&self, context: &ID2D1DeviceContext, slot: *mut Slot, region: HitRegion) {
        self.scrolling.container.draw_drop_preview(
            context,
            if slot.is_null() { None } else { Some(slot) },
            region,
            self.scrolling.single_column(),
        );
    }

    fn needs_shell_reload_after_drop(&self) -> bool {
        false
    }
}

/// Legacy helper kept for parity with the drop-insert math.
#[allow(dead_code)]
fn distribute_tab_widths(widths: Vec<i32>, available: i32) -> Vec<i32> {
    distribute_widths_to_fill(widths, available)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widget_data() -> DesktopWidget {
        let mut data = DesktopWidget::new();
        data.bounds = make_rect(100, 100, 300, 240);
        data
    }

    fn make_panel(data: &mut DesktopWidget) -> FileCategories {
        FileCategories::new(Some(data as *mut DesktopWidget), None)
    }

    #[test]
    fn date_group_order_matches_explorer_grouping() {
        assert_eq!(
            file_category_order_by_date(),
            [
                "today",
                "yesterday",
                "this_week",
                "last_week",
                "this_month",
                "last_month",
                "this_year",
                "older",
            ]
        );
        assert_eq!(
            file_category_label_by_date("all"),
            l10n::tr("widget.categories.all")
        );
    }

    #[test]
    fn content_rect_starts_below_the_category_tabs() {
        let mut data = widget_data();
        data.show_file_categories = true;
        let panel = make_panel(&mut data);
        assert_eq!(panel.tabs_rect(), make_rect(114, 112, 286, 146));
        assert_eq!(panel.content_rect(), make_rect(108, 154, 292, 206));
    }

    #[test]
    fn hit_testing_reports_the_search_box() {
        let mut data = widget_data();
        data.show_search_box = true;
        data.show_file_categories = true;
        let panel = make_panel(&mut data);
        let search = panel.search_box_rect();
        let center = windows::Win32::Foundation::POINT {
            x: (search.left + search.right) / 2,
            y: (search.top + search.bottom) / 2,
        };
        assert_eq!(panel.file_hit_test_widget(center), WidgetHit::SearchBox);
    }

    #[test]
    fn searching_suppresses_tabs_and_uses_the_search_box() {
        let mut data = widget_data();
        data.show_search_box = true;
        data.show_file_categories = true;
        let mut panel = make_panel(&mut data);
        panel.scrolling.set_search_text("doc");
        assert_eq!(panel.search_box_rect(), make_rect(116, 116, 284, 146));
        assert_eq!(panel.content_rect(), make_rect(108, 150, 292, 206));
    }

    #[test]
    fn content_height_follows_list_and_grid_rules() {
        let mut data = widget_data();
        let panel = make_panel(&mut data);
        assert_eq!(panel.content_height(3), 348);
        data.list_mode = true;
        assert_eq!(panel.content_height(3), 114);
        data.list_mode = false;
        data.grid_span = crate::types::GridSpan {
            columns: 2,
            rows: 2,
        };
        assert_eq!(panel.content_height(3), 232);
    }

    #[test]
    fn grid_item_rects_use_the_cell_height() {
        let mut data = widget_data();
        data.grid_span = crate::types::GridSpan {
            columns: 2,
            rows: 2,
        };
        let panel = make_panel(&mut data);
        assert_eq!(panel.item_rect(0), make_rect(108, 112, 200, 228));
        assert_eq!(panel.item_rect(1), make_rect(200, 112, 292, 228));
        assert_eq!(panel.item_rect(2), make_rect(108, 228, 200, 344));
    }

    #[test]
    fn list_item_rects_stack_38px_rows() {
        let mut data = widget_data();
        data.list_mode = true;
        let panel = make_panel(&mut data);
        assert_eq!(panel.item_rect(0), make_rect(112, 114, 288, 148));
        assert_eq!(panel.item_rect(1), make_rect(112, 152, 288, 186));
    }

    #[test]
    fn header_buttons_sit_left_of_the_resize_reserve() {
        let mut data = widget_data();
        let panel = make_panel(&mut data);
        assert_eq!(panel.date_toggle_rect(), make_rect(233, 215, 247, 229));
        assert_eq!(panel.toggle_rect(), make_rect(254, 215, 268, 229));
    }
}
