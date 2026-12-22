//! Port of the legacy `src/widgets/folder_mapping.cpp`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use windows::core::Interface;
use windows::Win32::Foundation::{POINT, RECT, SYSTEMTIME};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_LIGHT, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime};

use crate::category_settings::{
    category_id_for_extension, get_category_label, get_category_order, CategorySettings,
};
use crate::constants::{GAP_PERCENT_Y, MIN_CELL_HEIGHT};
use crate::core::container::{BarStyle, Container, ContainerPtr, SlotCache};
use crate::core::item::{FolderEntryIcon, Item, ItemPtr};
use crate::core::slot::{HitRegion, Slot};
use crate::core::slot_contract::{self, SlotSurfaceKind};
use crate::folder_sort_rules::MANUAL;
use crate::l10n;
use crate::menu_fluent_glyphs::K_DATE_HEADER;
use crate::search_match::name_matches_query;
use crate::types::{DesktopWidget, DesktopWidgetType, FolderEntry, GridPage, OwnedBitmap};
use crate::utils::{is_rect_empty_rect, make_rect, rects_intersect, to_upper_invariant};
use crate::widgets::collection_group_rules::{clip_to_viewport, distribute_widths_to_fill};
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

fn bitmap_handle(bitmap: &Option<OwnedBitmap>) -> HBITMAP {
    bitmap
        .as_ref()
        .map(OwnedBitmap::handle)
        .unwrap_or(HBITMAP(std::ptr::null_mut()))
}

fn extension_upper(name: &str) -> String {
    match name.rfind('.') {
        Some(index) => to_upper_invariant(&name[index..]),
        None => String::new(),
    }
}

fn folder_entry_category_id(entry: &FolderEntry, settings: &CategorySettings) -> String {
    if entry.is_directory {
        return "folders".to_owned();
    }
    let category = category_id_for_extension(settings, &extension_upper(&entry.name));
    if category.is_empty() {
        "others".to_owned()
    } else {
        category
    }
}

fn date_group_order() -> [&'static str; 8] {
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

fn date_group_label(id: &str) -> String {
    let key = match id {
        "today" => "widget.categories.today",
        "yesterday" => "widget.categories.yesterday",
        "this_week" => "widget.categories.this_week",
        "last_week" => "widget.categories.last_week",
        "this_month" => "widget.categories.this_month",
        "last_month" => "widget.categories.last_month",
        "this_year" => "widget.categories.this_year",
        _ => "widget.categories.earlier",
    };
    l10n::tr(key)
}

fn system_time_value(time: &SYSTEMTIME) -> Option<u64> {
    let mut file_time = windows::Win32::Foundation::FILETIME::default();
    // SAFETY: plain Win32 time conversion.
    if unsafe { SystemTimeToFileTime(time, &mut file_time) }.is_err() {
        return None;
    }
    Some((file_time.dwHighDateTime as u64) << 32 | file_time.dwLowDateTime as u64)
}

fn day_diff(newer: &SYSTEMTIME, older: &SYSTEMTIME) -> i32 {
    let Some(newer_value) = system_time_value(newer) else {
        return -1;
    };
    let Some(older_value) = system_time_value(older) else {
        return -1;
    };
    if newer_value < older_value {
        return -1;
    }
    ((newer_value - older_value) / 864_000_000_000) as i32
}

fn date_group_id(entry: &FolderEntry) -> String {
    let mut local = windows::Win32::Foundation::FILETIME::default();
    let mut file_time = SYSTEMTIME::default();
    // SAFETY: plain Win32 time conversions.
    let now_time = unsafe {
        if FileTimeToLocalFileTime(&entry.last_write_time, &mut local).is_err()
            || FileTimeToSystemTime(&local, &mut file_time).is_err()
        {
            return "older".to_owned();
        }
        GetLocalTime()
    };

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

    if days_from_today <= 0 {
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
    if days_from_today < today_day_of_week {
        return "this_week".to_owned();
    }
    if days_from_today < today_day_of_week + 7 {
        return "last_week".to_owned();
    }
    if file_time.wYear == now_time.wYear && file_time.wMonth == now_time.wMonth {
        return "this_month".to_owned();
    }
    let previous_month = if now_time.wMonth == 1 {
        12
    } else {
        now_time.wMonth - 1
    };
    let previous_month_year = if now_time.wMonth == 1 {
        now_time.wYear - 1
    } else {
        now_time.wYear
    };
    if file_time.wYear == previous_month_year && file_time.wMonth == previous_month {
        return "last_month".to_owned();
    }
    if file_time.wYear == now_time.wYear {
        return "this_year".to_owned();
    }
    "older".to_owned()
}

fn date_group_rank(entry: &FolderEntry) -> usize {
    let order = date_group_order();
    let group = date_group_id(entry);
    order
        .iter()
        .position(|candidate| *candidate == group)
        .unwrap_or(order.len())
}

/// One date-grouped layout segment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DateLayoutSegment {
    /// Whether the segment is a header.
    pub is_header: bool,
    /// Header label, valid when `is_header`.
    pub label: String,
    /// First visible-entry index, valid when not a header.
    pub first_item_index: usize,
    /// Item count, valid when not a header.
    pub item_count: usize,
    /// Top offset relative to the content rect.
    pub y: i32,
    /// Segment height in pixels.
    pub height: i32,
}

/// Mapping-folder widget showing a disk folder as a list or icon grid.
pub struct FolderMapping {
    /// Shared scrolling widget state.
    pub scrolling: ScrollingItemWidget,
    #[allow(clippy::vec_box)]
    slot_item_cache: RefCell<Vec<Box<FolderEntryIcon>>>,
    #[allow(clippy::vec_box)]
    drag_source_cache: RefCell<Vec<Box<FolderEntryIcon>>>,
    category_snapshot_paths: RefCell<Vec<String>>,
    entry_indices_by_category: RefCell<HashMap<String, Vec<usize>>>,
    visible_category_ids: RefCell<Vec<String>>,
    visible_entry_indices: RefCell<Vec<usize>>,
    visible_entries_category: RefCell<String>,
    visible_entries_search: RefCell<String>,
    visible_entries_date_headers: Cell<bool>,
    category_snapshot_valid: Cell<bool>,
    date_layout_cache: RefCell<Vec<DateLayoutSegment>>,
    date_layout_source: RefCell<Vec<usize>>,
    date_layout_list_mode: Cell<bool>,
}

impl FolderMapping {
    /// Creates a folder mapping over the legacy data and app pointers.
    #[must_use]
    pub fn new(
        data: Option<*mut DesktopWidget>,
        app: Option<super::widget_base::WidgetAppPtr>,
    ) -> Self {
        Self {
            scrolling: ScrollingItemWidget::new(data, app),
            slot_item_cache: RefCell::new(Vec::new()),
            drag_source_cache: RefCell::new(Vec::new()),
            category_snapshot_paths: RefCell::new(Vec::new()),
            entry_indices_by_category: RefCell::new(HashMap::new()),
            visible_category_ids: RefCell::new(Vec::new()),
            visible_entry_indices: RefCell::new(Vec::new()),
            visible_entries_category: RefCell::new(String::new()),
            visible_entries_search: RefCell::new(String::new()),
            visible_entries_date_headers: Cell::new(false),
            category_snapshot_valid: Cell::new(false),
            date_layout_cache: RefCell::new(Vec::new()),
            date_layout_source: RefCell::new(Vec::new()),
            date_layout_list_mode: Cell::new(false),
        }
    }

    fn widget(&self) -> &super::widget_base::Widget {
        &self.scrolling.container.widget
    }

    fn data(&self) -> Option<&DesktopWidget> {
        self.widget().data_ref()
    }

    fn app(&self) -> Option<&dyn WidgetApp> {
        self.widget().app_ref()
    }

    fn self_ptr(&self) -> ContainerPtr {
        let this: *const FolderMapping = self;
        this as *mut FolderMapping as ContainerPtr
    }

    fn pages(&self) -> Vec<GridPage> {
        self.app()
            .map_or_else(Vec::new, WidgetApp::desktop_grid_pages)
    }

    /// Legacy `GetSearchBoxRect`.
    #[must_use]
    pub fn search_box_rect(&self) -> RECT {
        self.scrolling
            .categorized_search_box_rect(self.data().is_some_and(|data| data.show_search_box))
    }

    /// Legacy `FolderMappingTabsRect`.
    #[must_use]
    pub fn tabs_rect(&self) -> RECT {
        let visible = self.data().is_some_and(|data| data.show_file_categories);
        self.scrolling
            .categorized_tabs_rect(visible, self.search_box_rect())
    }

    /// Legacy `FolderMappingContentRect`.
    #[must_use]
    pub fn content_rect(&self) -> RECT {
        let mut body = self.scrolling.container.body_rect();
        inflate(&mut body, -self.widget().cu(4.0), -self.widget().cu(8.0));
        if is_rect_empty_rect(&body) {
            return RECT::default();
        }
        let tabs = self.tabs_rect();
        if !is_rect_empty_rect(&tabs) {
            body.top = body.bottom.min(tabs.bottom + self.widget().cu(8.0));
        } else {
            let search = self.search_box_rect();
            if !is_rect_empty_rect(&search) {
                body.top = body.bottom.min(
                    search.bottom
                        + self.widget().cu(4.0)
                        + self.scrolling.categorized_tab_row_offset() * self.widget().cu(38.0),
                );
            } else if self.scrolling.categorized_tab_row_offset() > 0 {
                body.top = body.bottom.min(
                    body.top + self.scrolling.categorized_tab_row_offset() * self.widget().cu(38.0),
                );
            }
        }
        body
    }

    /// Legacy `EnsureCategorySnapshot`.
    pub fn ensure_category_snapshot(&self) {
        let Some(data) = self.data() else {
            return;
        };
        let Some(app) = self.app() else {
            return;
        };
        let mut current_paths = Vec::with_capacity(data.folder_entries.len());
        for entry in &data.folder_entries {
            current_paths.push(to_upper_invariant(&entry.full_path));
        }
        if self.category_snapshot_valid.get()
            && *self.category_snapshot_paths.borrow() == current_paths
        {
            return;
        }

        *self.category_snapshot_paths.borrow_mut() = current_paths;
        let mut by_category: HashMap<String, Vec<usize>> = HashMap::new();
        let settings = app.category_settings();
        by_category.insert(
            "all".to_owned(),
            Vec::with_capacity(data.folder_entries.len()),
        );
        for (index, entry) in data.folder_entries.iter().enumerate() {
            if let Some(all) = by_category.get_mut("all") {
                all.push(index);
            }
            by_category
                .entry(folder_entry_category_id(entry, &settings))
                .or_default()
                .push(index);
        }
        let mut visible_ids = Vec::new();
        for category_id in get_category_order(&settings) {
            if by_category
                .get(&category_id)
                .is_some_and(|indices| !indices.is_empty())
            {
                visible_ids.push(category_id);
            }
        }
        *self.entry_indices_by_category.borrow_mut() = by_category;
        *self.visible_category_ids.borrow_mut() = visible_ids;
        self.visible_entry_indices.borrow_mut().clear();
        *self.visible_entries_category.borrow_mut() = String::new();
        *self.visible_entries_search.borrow_mut() = String::new();
        self.visible_entries_date_headers.set(false);
        self.date_layout_cache.borrow_mut().clear();
        self.date_layout_source.borrow_mut().clear();
        self.category_snapshot_valid.set(true);
    }

    /// Legacy `InvalidateFilterCache`.
    pub fn invalidate_filter_cache(&mut self) {
        self.category_snapshot_valid.set(false);
        self.category_snapshot_paths.borrow_mut().clear();
        self.entry_indices_by_category.borrow_mut().clear();
        self.visible_category_ids.borrow_mut().clear();
        self.visible_entry_indices.borrow_mut().clear();
        *self.visible_entries_category.borrow_mut() = String::new();
        *self.visible_entries_search.borrow_mut() = String::new();
        self.visible_entries_date_headers.set(false);
        self.date_layout_cache.borrow_mut().clear();
        self.date_layout_source.borrow_mut().clear();
        self.scrolling.container.invalidate_slots();
    }

    /// Legacy `CachedActiveCategoryId`.
    #[must_use]
    pub fn cached_active_category_id(&self) -> String {
        let Some(data) = self.data() else {
            return String::new();
        };
        self.ensure_category_snapshot();
        let visible = self.visible_category_ids.borrow();
        if data.show_file_categories && visible.contains(&data.active_category_id) {
            return data.active_category_id.clone();
        }
        visible.first().cloned().unwrap_or_default()
    }

    /// Legacy `GetVisibleEntryIndices`.
    #[must_use]
    pub fn visible_entry_indices(&self) -> Vec<usize> {
        let Some(data) = self.data() else {
            return Vec::new();
        };
        if self.app().is_none() {
            return Vec::new();
        }
        self.ensure_category_snapshot();

        let category_id =
            if self.scrolling.search_all_categories() && self.scrolling.is_search_active() {
                "all".to_owned()
            } else if data.show_file_categories {
                self.cached_active_category_id()
            } else {
                "all".to_owned()
            };
        let query = if data.show_search_box {
            self.scrolling.search_text()
        } else {
            String::new()
        };
        if category_id == *self.visible_entries_category.borrow()
            && query == *self.visible_entries_search.borrow()
            && data.date_headers == self.visible_entries_date_headers.get()
        {
            return self.visible_entry_indices.borrow().clone();
        }

        let mut visible = Vec::new();
        *self.visible_entries_category.borrow_mut() = category_id.clone();
        *self.visible_entries_search.borrow_mut() = query.clone();
        self.visible_entries_date_headers.set(data.date_headers);

        let lookup_category = if category_id.is_empty() {
            "all".to_owned()
        } else {
            category_id
        };
        if let Some(indices) = self
            .entry_indices_by_category
            .borrow()
            .get(&lookup_category)
        {
            for &entry_index in indices {
                if entry_index >= data.folder_entries.len() {
                    continue;
                }
                if query.is_empty()
                    || name_matches_query(&data.folder_entries[entry_index].name, &query)
                {
                    visible.push(entry_index);
                }
            }
        }
        if data.date_headers && query.is_empty() {
            let entries = &data.folder_entries;
            visible.sort_by(|lhs, rhs| {
                if *lhs >= entries.len() || *rhs >= entries.len() {
                    return lhs.cmp(rhs);
                }
                let left = &entries[*lhs];
                let right = &entries[*rhs];
                let left_rank = date_group_rank(left);
                let right_rank = date_group_rank(right);
                if left_rank != right_rank {
                    return left_rank.cmp(&right_rank);
                }
                left.name.to_lowercase().cmp(&right.name.to_lowercase())
            });
        }
        *self.visible_entry_indices.borrow_mut() = visible.clone();
        visible
    }

    /// Legacy `GetVisibleCategoryIds`.
    #[must_use]
    pub fn visible_category_ids(&self) -> Vec<String> {
        if self.data().is_none() || self.app().is_none() {
            return Vec::new();
        }
        self.ensure_category_snapshot();
        self.visible_category_ids.borrow().clone()
    }

    /// Legacy `GetCategorySettingsForDisplay`.
    #[must_use]
    pub fn category_settings_for_display(&self) -> CategorySettings {
        self.app()
            .map_or_else(CategorySettings::defaults, WidgetApp::category_settings)
    }

    fn tab_display_text(&self, category_id: &str) -> String {
        let Some(data) = self.data() else {
            return category_id.to_owned();
        };
        let settings = self.category_settings_for_display();
        let count = if category_id == "all" {
            data.folder_entries.len()
        } else {
            data.folder_entries
                .iter()
                .filter(|entry| folder_entry_category_id(entry, &settings) == category_id)
                .count()
        };
        format!("{} {}", get_category_label(&settings, category_id), count)
    }

    fn tab_widths(&self, available_width: i32) -> Vec<i32> {
        let Some(data) = self.data() else {
            return Vec::new();
        };
        let settings = self.category_settings_for_display();
        let mut counts: HashMap<String, usize> = HashMap::new();
        counts.insert("all".to_owned(), data.folder_entries.len());
        for entry in &data.folder_entries {
            *counts
                .entry(folder_entry_category_id(entry, &settings))
                .or_default() += 1;
        }
        let mut labels = Vec::new();
        for category_id in get_category_order(&settings) {
            let count = counts.get(&category_id).copied().unwrap_or(0);
            if count == 0 {
                continue;
            }
            labels.push(format!(
                "{} {}",
                get_category_label(&settings, &category_id),
                count
            ));
        }
        self.scrolling
            .build_categorized_tab_widths(&labels, available_width)
    }

    fn tab_rect(&self, index: usize) -> RECT {
        let Some(data) = self.data() else {
            return RECT::default();
        };
        let settings = self.category_settings_for_display();
        let mut present: HashSet<String> = HashSet::new();
        present.insert("all".to_owned());
        for entry in &data.folder_entries {
            present.insert(folder_entry_category_id(entry, &settings));
        }
        let mut categories = Vec::new();
        for category_id in get_category_order(&settings) {
            if present.contains(&category_id) {
                categories.push(category_id);
            }
        }
        if index >= categories.len() {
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
        let mut start_x = tabs_rect.left - data.tab_scroll_offset.clamp(0, max_scroll);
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
            &crate::widgets::collection_group_rules::Rect::new(
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
            ),
            &crate::widgets::collection_group_rules::Rect::new(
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

    /// Legacy `GetContentViewportRect`.
    #[must_use]
    pub fn content_viewport_rect(&self) -> RECT {
        self.content_rect()
    }

    /// Legacy `ApplyMarqueeSelection`.
    pub fn apply_marquee_selection(&self, content_rect: RECT) {
        let Some(data_ptr) = self.widget().data() else {
            return;
        };
        // SAFETY: the desktop model owns the widget data.
        let data = unsafe { &mut *data_ptr };
        for entry in &mut data.folder_entries {
            entry.selected = false;
        }
        let visible_entries = self.visible_entry_indices();
        let scroll = self.scrolling.scroll_offset(self.max_scroll_offset());
        for (index, &entry_index) in visible_entries.iter().enumerate() {
            let mut item_rect = self.item_rect(index);
            item_rect.top += scroll;
            item_rect.bottom += scroll;
            if entry_index < data.folder_entries.len() {
                data.folder_entries[entry_index].selected =
                    rects_intersect(&item_rect, &content_rect);
            }
        }
    }

    fn compact_grid_metrics(&self) -> Option<(i32, i32)> {
        let data = self.data()?;
        let app = self.app()?;
        super::widget_base::widget_compact_grid_metrics(app, data)
    }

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

    /// Vertical gap between item rows: the compact 「隐藏名称时的行间距」 when
    /// the widget hides item names, otherwise the adaptive gap.
    fn row_gap_y(&self) -> i32 {
        if let Some((_, gap)) = self.compact_grid_metrics() {
            return gap;
        }
        self.adaptive_gap_y()
    }

    fn adaptive_gap_y(&self) -> i32 {
        let Some(data) = self.data() else {
            return 0;
        };
        if data.list_mode {
            return 0;
        }
        let content = self.content_rect();
        let visible_height = content.bottom - content.top;
        if visible_height <= 0 {
            return 0;
        }
        let cell_height = self.cell_height();
        if cell_height <= 0 || visible_height <= cell_height {
            return 0;
        }
        let visible_rows = visible_height / cell_height;
        if visible_rows <= 1 {
            return 0;
        }
        let extra_space = visible_height - visible_rows * cell_height;
        let gap_y = extra_space / (visible_rows - 1);
        if gap_y < 0 {
            return 0;
        }
        let max_gap = 1.max((cell_height as f32 * GAP_PERCENT_Y) as i32);
        if gap_y > max_gap {
            return 0;
        }
        gap_y
    }

    /// Legacy `EnsureDateLayout`.
    pub fn ensure_date_layout(&self) {
        let Some(data) = self.data() else {
            self.date_layout_cache.borrow_mut().clear();
            self.date_layout_source.borrow_mut().clear();
            return;
        };
        if !data.date_headers || self.scrolling.is_search_active() {
            self.date_layout_cache.borrow_mut().clear();
            self.date_layout_source.borrow_mut().clear();
            return;
        }
        let visible_entries = self.visible_entry_indices();
        if *self.date_layout_source.borrow() == visible_entries
            && self.date_layout_list_mode.get() == data.list_mode
            && !self.date_layout_cache.borrow().is_empty()
        {
            return;
        }

        self.date_layout_cache.borrow_mut().clear();
        *self.date_layout_source.borrow_mut() = visible_entries.clone();
        self.date_layout_list_mode.set(data.list_mode);
        if visible_entries.is_empty() {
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

        let mut y = 0i32;
        let mut group_start = 0usize;
        let mut previous_group = String::new();
        let mut segments = Vec::new();
        for index in 0..=visible_entries.len() {
            let mut current_group = String::new();
            if index < visible_entries.len() && visible_entries[index] < data.folder_entries.len() {
                current_group = date_group_id(&data.folder_entries[visible_entries[index]]);
            }
            if index == visible_entries.len()
                || (index > group_start && current_group != previous_group)
            {
                let group_count = index - group_start;
                if group_count > 0 {
                    segments.push(DateLayoutSegment {
                        is_header: true,
                        label: date_group_label(&previous_group),
                        first_item_index: 0,
                        item_count: 0,
                        y,
                        height: header_height,
                    });
                    y += header_height;

                    let item_count = group_count;
                    let height = if data.list_mode {
                        group_count as i32 * item_height
                    } else {
                        let rows = group_count.div_ceil(columns as usize) as i32;
                        rows * item_height + (rows - 1).max(0) * row_gap
                    };
                    segments.push(DateLayoutSegment {
                        is_header: false,
                        label: String::new(),
                        first_item_index: group_start,
                        item_count,
                        y,
                        height,
                    });
                    y += height;
                }
                group_start = index;
            }
            if index < visible_entries.len() {
                previous_group = current_group;
            }
        }
        *self.date_layout_cache.borrow_mut() = segments;
    }

    /// Legacy `GetDateLayoutCache`.
    #[must_use]
    pub fn date_layout_cache(&self) -> Vec<DateLayoutSegment> {
        self.date_layout_cache.borrow().clone()
    }

    fn content_height(&self, item_count: usize) -> i32 {
        let Some(data) = self.data() else {
            return 0;
        };
        if data.date_headers && !self.scrolling.is_search_active() {
            self.ensure_date_layout();
            let segments = self.date_layout_cache.borrow();
            return segments
                .last()
                .map_or(0, |segment| segment.y + segment.height);
        }
        if data.list_mode {
            return item_count as i32 * self.widget().cu(38.0);
        }
        let columns = data.grid_span.columns.max(1);
        let rows = ((item_count as i32 + columns - 1) / columns).max(0);
        if rows <= 0 {
            return 0;
        }
        let cell_height = self.cell_height();
        let gap_y = self.row_gap_y();
        rows * cell_height + (rows - 1) * gap_y
    }

    /// Legacy `GetMaxScrollOffset`.
    #[must_use]
    pub fn max_scroll_offset(&self) -> i32 {
        if self.data().is_none() {
            return 0;
        }
        let content = self.content_rect();
        let content_height = (content.bottom - content.top).max(1);
        (self.content_height(self.visible_entry_indices().len()) - content_height
            + self.widget().cu(MIN_CELL_HEIGHT as f32 / 2.0))
        .max(0)
    }

    /// Legacy `FolderMappingItemRect`.
    #[must_use]
    pub fn item_rect(&self, linear_index: usize) -> RECT {
        let Some(data) = self.data() else {
            return RECT::default();
        };
        let content = self.content_rect();
        let scroll = data.scroll_offset.clamp(0, self.max_scroll_offset());
        if data.date_headers && !self.scrolling.is_search_active() {
            self.ensure_date_layout();
            let segments = self.date_layout_cache.borrow();
            let mut item_segment: Option<&DateLayoutSegment> = segments.iter().find(|segment| {
                !segment.is_header
                    && linear_index >= segment.first_item_index
                    && linear_index < segment.first_item_index + segment.item_count
            });
            if item_segment.is_none() && linear_index == self.visible_entry_indices().len() {
                item_segment = segments.iter().rev().find(|segment| !segment.is_header);
            }
            if let Some(segment) = item_segment {
                let local_index = linear_index - segment.first_item_index;
                if data.list_mode {
                    let item_height = self.widget().cu(38.0);
                    let mut rect = make_rect(
                        content.left,
                        content.top + segment.y + local_index as i32 * item_height - scroll,
                        content.right,
                        content.top + segment.y + (local_index as i32 + 1) * item_height - scroll,
                    );
                    inflate(&mut rect, -self.widget().cu(4.0), -self.widget().cu(2.0));
                    return rect;
                }
                let columns = data.grid_span.columns.max(1);
                let column = (local_index as i32) % columns;
                let row = (local_index as i32) / columns;
                let item_width = ((content.right - content.left) / columns).max(1);
                let cell_height = self.cell_height();
                let row_step = cell_height + self.row_gap_y();
                return make_rect(
                    content.left + column * item_width,
                    content.top + segment.y + row * row_step - scroll,
                    if column + 1 == columns {
                        content.right
                    } else {
                        content.left + (column + 1) * item_width
                    },
                    content.top + segment.y + row * row_step + cell_height - scroll,
                );
            }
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
        let gap_y = self.row_gap_y();
        let row_step = cell_height + gap_y;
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

    fn create_slot_item(&self, entry_index: usize) -> Option<ItemPtr> {
        let data = self.data()?;
        if entry_index >= data.folder_entries.len() {
            return None;
        }
        let entry_ptr = if let Some(scene) = self.widget().preview_scene() {
            // SAFETY: the preview scene outlives the draw call.
            let entry =
                unsafe { (*scene).find_folder_entry(&data.folder_entries[entry_index].full_path) };
            entry? as *mut FolderEntry
        } else {
            // SAFETY: the desktop model owns the folder entries.
            let data_ptr = self.widget().data().expect("checked above");
            unsafe { (*data_ptr).folder_entries.as_mut_ptr().add(entry_index) }
        };
        let app_host = self.app().map(|app| app.item_render_host_ptr());
        let icon = Box::new(FolderEntryIcon::new(
            entry_ptr,
            Some(self.self_ptr()),
            app_host,
        ));
        let mut cache = self.slot_item_cache.borrow_mut();
        cache.push(icon);
        let icon = cache.last_mut().expect("just pushed");
        Some(&mut **icon as *mut FolderEntryIcon as *mut dyn Item)
    }

    fn build_folder_slots(&mut self) -> Vec<Slot> {
        self.slot_item_cache.borrow_mut().clear();
        let Some(data) = self.widget().data().map(|ptr| unsafe { (*ptr).clone() }) else {
            return Vec::new();
        };
        if self.app().is_none() {
            return Vec::new();
        }
        let visible_entries = self.visible_entry_indices();
        let include_trailing = true;
        let total = if include_trailing {
            visible_entries.len() + 1
        } else {
            visible_entries.len()
        };
        let content = self.content_rect();
        let visible_height = (content.bottom - content.top).max(1);
        let scroll = data.scroll_offset.clamp(0, self.max_scroll_offset());

        let mut visible_slot_indices: Vec<usize> = Vec::new();
        if data.date_headers && !self.scrolling.is_search_active() {
            self.ensure_date_layout();
            let visible_top = scroll;
            let visible_bottom = scroll + visible_height;
            let columns = if data.list_mode {
                1
            } else {
                data.grid_span.columns.max(1)
            };
            let item_height = if data.list_mode {
                self.widget().cu(38.0).max(1)
            } else {
                self.cell_height().max(1)
            };
            let row_step = if data.list_mode {
                item_height
            } else {
                (self.cell_height() + self.row_gap_y()).max(1)
            };
            let segments = self.date_layout_cache.borrow().clone();
            for segment in &segments {
                if segment.is_header
                    || segment.y + segment.height <= visible_top
                    || segment.y >= visible_bottom
                {
                    continue;
                }
                let mut first_in_segment: usize;
                let mut last_in_segment: usize;
                if data.list_mode {
                    first_in_segment = (0.max(visible_top - segment.y) / item_height) as usize;
                    last_in_segment = segment.item_count.min(
                        (1.max((visible_bottom - segment.y + item_height - 1) / item_height))
                            as usize,
                    );
                } else {
                    let first_row = (0.max(visible_top - segment.y) / row_step) as usize;
                    let last_row = ((segment.item_count.div_ceil(columns as usize)) as i32)
                        .min(1.max((visible_bottom - segment.y + row_step - 1) / row_step))
                        as usize;
                    first_in_segment = segment.item_count.min(first_row * columns as usize);
                    last_in_segment = segment.item_count.min(last_row * columns as usize);
                }
                if first_in_segment > 0 {
                    first_in_segment = if data.list_mode {
                        first_in_segment - 1
                    } else {
                        first_in_segment.saturating_sub(columns as usize)
                    };
                }
                last_in_segment = segment.item_count.min(last_in_segment + columns as usize);
                for local_index in first_in_segment..last_in_segment {
                    visible_slot_indices.push(segment.first_item_index + local_index);
                }
            }
            if include_trailing && total > 0 {
                let trailing = self.item_rect(total - 1);
                if trailing.bottom > content.top && trailing.top < content.bottom {
                    visible_slot_indices.push(total - 1);
                }
            }
        } else if total > 0 {
            let first_index: usize;
            let last_index: usize;
            if data.list_mode {
                let item_height = self.widget().cu(38.0).max(1);
                let first_row = (scroll / item_height - 1).max(0);
                let last_row = (scroll + visible_height + item_height - 1) / item_height + 1;
                first_index = total.min(first_row as usize);
                last_index = total.min(first_row.max(last_row) as usize);
            } else {
                let columns = data.grid_span.columns.max(1);
                let row_step = (self.cell_height() + self.row_gap_y()).max(1);
                let first_row = (scroll / row_step - 1).max(0);
                let last_row = (scroll + visible_height + row_step - 1) / row_step + 1;
                first_index = total.min(first_row as usize * columns as usize);
                last_index = total.min(first_row.max(last_row) as usize * columns as usize);
            }
            visible_slot_indices.reserve(last_index.saturating_sub(first_index));
            for index in first_index..last_index {
                visible_slot_indices.push(index);
            }
        }

        let mut slots = Vec::with_capacity(visible_slot_indices.len());
        for index in visible_slot_indices {
            let cell = self.item_rect(index);
            if is_rect_empty_rect(&cell) {
                continue;
            }
            let mut slot = Slot::new(Some(self.self_ptr()), cell, index);
            let item = if index < visible_entries.len() {
                self.create_slot_item(visible_entries[index])
            } else {
                None
            };
            if let Some(item) = item {
                // SAFETY: slot items are owned by the widget model.
                unsafe { (*item).set_bounds(cell) };
            }
            slot.set_item(item);
            slots.push(slot);
        }
        slots
    }

    /// Legacy `GetMemberItem` (drag-source adapter).
    #[must_use]
    pub fn member_item(&self, index: usize) -> Option<ItemPtr> {
        let data = self.data()?;
        if index >= data.folder_entries.len() {
            return None;
        }
        let data_ptr = self.widget().data().expect("checked above");
        let entry_ptr = unsafe { (*data_ptr).folder_entries.as_mut_ptr().add(index) };
        let app_host = self.app().map(|app| app.item_render_host_ptr());
        let icon = Box::new(FolderEntryIcon::new(
            entry_ptr,
            Some(self.self_ptr()),
            app_host,
        ));
        let mut cache = self.drag_source_cache.borrow_mut();
        cache.push(icon);
        let icon = cache.last_mut().expect("just pushed");
        Some(&mut **icon as *mut FolderEntryIcon as *mut dyn Item)
    }

    /// Legacy `GetSelectedMemberIndices`.
    #[must_use]
    pub fn selected_member_indices(&self) -> Vec<usize> {
        self.data().map_or_else(Vec::new, |data| {
            data.folder_entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry.selected)
                .map(|(index, _)| index)
                .collect()
        })
    }

    /// Legacy `ReorderMembers`.
    pub fn reorder_members(&mut self, indices: &[usize], insert_before: usize) {
        let Some(data) = self.scrolling.container.widget.data_mut() else {
            return;
        };
        if data.date_headers {
            return;
        }
        let mut moving = Vec::new();
        for index in indices.iter().rev() {
            if *index >= data.folder_entries.len() {
                continue;
            }
            moving.push(data.folder_entries[*index].clone());
            data.folder_entries.remove(*index);
        }
        let mut adjusted = insert_before;
        for index in indices {
            if *index < insert_before {
                adjusted -= 1;
            }
        }
        if adjusted > data.folder_entries.len() {
            adjusted = data.folder_entries.len();
        }
        for entry in moving.iter().rev() {
            data.folder_entries.insert(adjusted, entry.clone());
            adjusted += 1;
        }
        data.item_keys.clear();
        data.item_keys.reserve(data.folder_entries.len());
        for entry in &data.folder_entries {
            data.item_keys.push(entry.full_path.clone());
        }
        data.folder_sort_mode = MANUAL;
        self.scrolling.container.invalidate_slots();
    }

    /// Legacy `GetDropInsertIndex`.
    #[must_use]
    pub fn drop_insert_index(&self, target_slot: Option<*mut Slot>, region: HitRegion) -> usize {
        let visible_entries = self.visible_entry_indices();
        let mut visible_insert = target_slot.map_or(visible_entries.len(), |slot| {
            // SAFETY: the slot pointer is owned by the container cache.
            unsafe { (*slot).index() }
        });
        if target_slot.is_some() && region == HitRegion::SortAfter {
            visible_insert += 1;
        }
        if visible_insert < visible_entries.len() {
            return visible_entries[visible_insert];
        }
        self.data().map_or(0, |data| data.folder_entries.len())
    }

    fn slot_count(&self) -> usize {
        if self.data().is_some() {
            self.visible_entry_indices().len()
        } else {
            0
        }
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

        if data.folder_entries.is_empty() {
            let mut empty = self.scrolling.container.body_rect();
            inflate(&mut empty, -self.widget().cu(12.0), -self.widget().cu(12.0));
            empty_body_text(empty, "widget.folder_mapping.empty");
            return;
        }

        self.ensure_category_snapshot();
        if data.show_file_categories {
            let active_category = self.cached_active_category_id();
            let tabs_rect = self.tabs_rect();
            if !is_rect_empty_rect(&tabs_rect) {
                let clip = app.to_d2d_rect(tabs_rect);
                // SAFETY: paired with PopAxisAlignedClip below.
                unsafe { context.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
                let categories = self.visible_category_ids.borrow().clone();
                for (index, category_id) in categories.iter().enumerate() {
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
        }

        let visible_entries = self.visible_entry_indices();
        if visible_entries.is_empty() {
            empty_body_text(self.content_rect(), "widget.categories.no_results");
            return;
        }

        let content = self.content_rect();
        let list_mode = data.list_mode;
        let body_rect = self.scrolling.container.body_rect();
        let clip = app.to_d2d_rect(content);
        // SAFETY: paired with PopAxisAlignedClip below.
        unsafe { context.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };

        if data.date_headers && !self.scrolling.is_search_active() {
            self.ensure_date_layout();
            let header_format = self.widget().cu_text_format(13.0, false, false);
            let light_header_format = if light {
                self.widget()
                    .cu_text_format_weight(13.0, DWRITE_FONT_WEIGHT_LIGHT, false)
            } else {
                None
            };
            let scroll = data.scroll_offset.clamp(0, self.max_scroll_offset());
            let segments = self.date_layout_cache.borrow().clone();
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
            let visible_index = slot.index();
            if visible_index >= visible_entries.len() {
                continue;
            }
            let entry_index = visible_entries[visible_index];
            if entry_index >= data.folder_entries.len() {
                continue;
            }
            let Some(icon) = slot.item().map(|item| item as *mut FolderEntryIcon) else {
                continue;
            };
            let entry_ptr = unsafe { (*icon).folder_entry() };
            if entry_ptr.is_null() {
                continue;
            }
            let entry = unsafe { &*entry_ptr };
            let cell = slot.bounds();
            if cell.bottom <= content.top || cell.top >= content.bottom {
                continue;
            }

            if !list_mode {
                if privacy_active {
                    self.scrolling.draw_privacy_placeholder(
                        context,
                        cell,
                        &entry.name,
                        entry.is_directory,
                        true,
                    );
                } else {
                    let hovered = !preview
                        && !entry.selected
                        && pt_in_rect(&cell, app.last_mouse_point())
                        && pt_in_rect(&body_rect, app.last_mouse_point());
                    unsafe {
                        (*icon).draw_with_options(
                            &target,
                            cell,
                            if entry.selected {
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
                self.scrolling.draw_privacy_placeholder(
                    context,
                    cell,
                    &entry.name,
                    entry.is_directory,
                    true,
                );
            } else {
                self.scrolling.draw_list_item(
                    context,
                    cell,
                    bitmap_handle(&entry.icon_bitmap),
                    entry.sys_icon_index,
                    &entry.name,
                    entry.selected,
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
        let toggle_button = make_rect(
            handle_rect.right - resize_reserve - gap - button_size - gap_between - button_size,
            handle_rect.top + (height - button_size) / 2,
            handle_rect.right - resize_reserve - gap - button_size - gap_between,
            handle_rect.top + (height + button_size) / 2,
        );
        let date_button = make_rect(
            toggle_button.left - gap_between - button_size,
            handle_rect.top + (height - button_size) / 2,
            toggle_button.left - gap_between,
            handle_rect.top + (height + button_size) / 2,
        );
        let open_button = make_rect(
            handle_rect.right - resize_reserve - gap - button_size,
            handle_rect.top + (height - button_size) / 2,
            handle_rect.right - resize_reserve - gap,
            handle_rect.top + (height + button_size) / 2,
        );
        let fluent_format = self
            .widget()
            .cu_fluent_text_format(14.0 * bar_scale)
            .or_else(|| app.fluent_icon_text_format())
            .or_else(|| app.fallback_list_item_text_format());
        let preview = self.widget().is_preview_rendering();
        let draw_button = |rect: RECT, glyph: &str, active: bool| {
            let hot = !preview && pt_in_rect(&rect, app.last_mouse_point());
            let text_color = if light {
                if active {
                    if hot {
                        color(0.10, 0.12, 0.16, 0.85)
                    } else {
                        color(0.10, 0.12, 0.16, 0.50)
                    }
                } else if hot {
                    color(0.10, 0.12, 0.16, 0.45)
                } else {
                    color(0.10, 0.12, 0.16, 0.25)
                }
            } else if active {
                if hot {
                    color(1.0, 1.0, 1.0, 0.95)
                } else {
                    color(1.0, 1.0, 1.0, 0.60)
                }
            } else if hot {
                color(1.0, 1.0, 1.0, 0.50)
            } else {
                color(1.0, 1.0, 1.0, 0.28)
            };
            app.draw_d2d_text(
                &target,
                glyph,
                rect,
                fluent_format.as_ref(),
                text_color,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            );
        };
        draw_button(date_button, K_DATE_HEADER, data.date_headers);
        draw_button(
            toggle_button,
            if data.list_mode {
                "\u{F462}"
            } else {
                "\u{F4ED}"
            },
            true,
        );
        draw_button(open_button, "\u{F42E}", true);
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
        self.ensure_category_snapshot();
        let categories = self.visible_category_ids.borrow().clone();
        for (index, category_id) in categories.iter().enumerate() {
            let tab = self.tab_rect(index);
            if pt_in_rect(&tab, pt) {
                return category_id.clone();
            }
        }
        String::new()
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
    pub fn folder_hit_test_widget(&self, pt: POINT) -> WidgetHit {
        let base = self.scrolling.container.hit_test_widget(pt);
        if base == WidgetHit::None || self.data().is_none() {
            return base;
        }
        if !self.category_id_at_point(pt).is_empty() {
            return WidgetHit::CategoryTab;
        }
        let search_rect = self.search_box_rect();
        if !is_rect_empty_rect(&search_rect) && pt_in_rect(&search_rect, pt) {
            return WidgetHit::SearchBox;
        }
        if base != WidgetHit::MoveHandle {
            return base;
        }
        let handle = self.scrolling.container.move_handle_rect();
        let bar_scale = self.widget().bar_scale();
        let button_size = self.widget().cu(14.0 * bar_scale);
        let gap = self.widget().cu(4.0 * bar_scale);
        let gap_between = self.widget().cu(7.0 * bar_scale);
        let resize_reserve = self.widget().cu(20.0 * bar_scale);
        let height = handle.bottom - handle.top;
        let toggle_button = make_rect(
            handle.right - resize_reserve - gap - button_size - gap_between - button_size,
            handle.top + (height - button_size) / 2,
            handle.right - resize_reserve - gap - button_size - gap_between,
            handle.top + (height + button_size) / 2,
        );
        let date_button = make_rect(
            toggle_button.left - gap_between - button_size,
            handle.top + (height - button_size) / 2,
            toggle_button.left - gap_between,
            handle.top + (height + button_size) / 2,
        );
        let open_button = make_rect(
            handle.right - resize_reserve - gap - button_size,
            handle.top + (height - button_size) / 2,
            handle.right - resize_reserve - gap,
            handle.top + (height + button_size) / 2,
        );
        if pt_in_rect(&date_button, pt) {
            return WidgetHit::DateHeaderToggleBtn;
        }
        if pt_in_rect(&toggle_button, pt) {
            return WidgetHit::ListToggleBtn;
        }
        if pt_in_rect(&open_button, pt) {
            return WidgetHit::OpenFolderBtn;
        }
        base
    }

    /// Legacy `GetSelectedItems`.
    #[must_use]
    pub fn selected_items(&self) -> Vec<*mut dyn Item> {
        let mut cache = self.drag_source_cache.borrow_mut();
        cache.clear();
        let mut result = Vec::new();
        if self.data().is_none() {
            return result;
        }
        for slot in self.scrolling.container.cached_slots() {
            let Some(slot_item) = slot.item().map(|item| item as *mut FolderEntryIcon) else {
                continue;
            };
            let entry_ptr = unsafe { (*slot_item).folder_entry() };
            if entry_ptr.is_null() {
                continue;
            }
            let entry = unsafe { &*entry_ptr };
            if !entry.selected {
                continue;
            }
            let app_host = self.app().map(|app| app.item_render_host_ptr());
            let icon = Box::new(FolderEntryIcon::new(
                entry_ptr,
                Some(self.self_ptr()),
                app_host,
            ));
            cache.push(icon);
            let icon = cache.last_mut().expect("just pushed");
            Item::set_bounds(&mut **icon, slot.bounds());
            result.push(&mut **icon as *mut FolderEntryIcon as *mut dyn Item);
        }
        result
    }

    pub fn item_height_value(&self) -> i32 {
        if self.data().is_some_and(|data| data.list_mode) {
            self.widget().cu(38.0)
        } else {
            self.cell_height()
        }
    }

    pub fn item_width_value(&self) -> i32 {
        let Some(data) = self.data() else {
            return 92;
        };
        if data.list_mode {
            return 92;
        }
        let content = self.content_rect();
        ((content.right - content.left) / data.grid_span.columns.max(1)).max(1)
    }

    pub fn visible_content_height_value(&self) -> i32 {
        let content = self.content_rect();
        (content.bottom - content.top).max(1)
    }

    /// Legacy `GetTotalContentHeight`.
    #[must_use]
    pub fn total_content_height(&self) -> i32 {
        self.content_height(self.visible_entry_indices().len())
    }
}

impl Item for FolderMapping {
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

impl Container for FolderMapping {
    fn title(&self) -> String {
        Item::title(self.widget())
    }

    fn slot_surface_kind(&self) -> SlotSurfaceKind {
        slot_contract::surface_for_widget_type(DesktopWidgetType::FolderMapping)
    }

    fn slot_cache(&mut self) -> &mut SlotCache {
        &mut self.scrolling.container.cache
    }

    fn slot_cache_ref(&self) -> &SlotCache {
        &self.scrolling.container.cache
    }

    fn build_slots(&mut self) -> Vec<Slot> {
        self.build_folder_slots()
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
            total_content_height: self.content_height(self.visible_entry_indices().len()),
            visible_content_height: self.visible_content_height_value(),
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

// Legacy helper used by tests below.
#[allow(dead_code)]
fn distribute_tab_widths(widths: Vec<i32>, available: i32) -> Vec<i32> {
    distribute_widths_to_fill(widths, available)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::Storage::FileSystem::LocalFileTimeToFileTime;

    fn widget_data() -> DesktopWidget {
        let mut data = DesktopWidget::new();
        data.bounds = make_rect(100, 100, 300, 240);
        data
    }

    fn make_mapping(data: &mut DesktopWidget) -> FolderMapping {
        FolderMapping::new(Some(data as *mut DesktopWidget), None)
    }

    fn local_time_filetime(year: u16, month: u16, day: u16) -> FILETIME {
        let local = SYSTEMTIME {
            wYear: year,
            wMonth: month,
            wDay: day,
            ..SYSTEMTIME::default()
        };
        let mut local_file_time = FILETIME::default();
        // SAFETY: plain Win32 time conversion.
        unsafe {
            SystemTimeToFileTime(&local, &mut local_file_time).expect("local time");
        }
        let mut utc_file_time = FILETIME::default();
        // SAFETY: plain Win32 time conversion.
        unsafe {
            LocalFileTimeToFileTime(&local_file_time, &mut utc_file_time).expect("utc time");
        }
        utc_file_time
    }

    fn directory_entry(name: &str, time: FILETIME) -> FolderEntry {
        FolderEntry {
            name: name.to_owned(),
            full_path: format!("C:\\test\\{name}"),
            is_directory: true,
            last_write_time: time,
            ..FolderEntry::default()
        }
    }

    #[test]
    fn date_group_order_matches_the_legacy_sequence() {
        assert_eq!(
            date_group_order(),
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
    }

    #[test]
    fn recent_entries_group_as_today_and_old_entries_as_older() {
        let now_time = unsafe { GetLocalTime() };
        let today = directory_entry(
            "today.txt",
            local_time_filetime(now_time.wYear, now_time.wMonth, now_time.wDay),
        );
        assert_eq!(date_group_id(&today), "today");
        let old = directory_entry("old.txt", local_time_filetime(2000, 1, 1));
        assert_eq!(date_group_id(&old), "older");
        assert_eq!(date_group_rank(&today), 0);
        assert_eq!(date_group_rank(&old), 7);
        assert!(!date_group_label("no-such-group").is_empty());
    }

    #[test]
    fn content_rect_starts_below_the_category_tabs() {
        let mut data = widget_data();
        data.show_file_categories = true;
        let mapping = make_mapping(&mut data);
        assert_eq!(mapping.tabs_rect(), make_rect(114, 112, 286, 146));
        assert_eq!(mapping.content_rect(), make_rect(108, 154, 292, 206));
    }

    #[test]
    fn content_rect_starts_below_the_search_box_without_tabs() {
        let mut data = widget_data();
        data.show_search_box = true;
        let mapping = make_mapping(&mut data);
        assert_eq!(mapping.search_box_rect(), make_rect(116, 116, 284, 146));
        assert!(is_rect_empty_rect(&mapping.tabs_rect()));
        assert_eq!(mapping.content_rect(), make_rect(108, 150, 292, 206));
    }

    #[test]
    fn grid_item_rects_follow_the_legacy_column_math() {
        let mut data = widget_data();
        data.grid_span = crate::types::GridSpan {
            columns: 2,
            rows: 2,
        };
        let mapping = make_mapping(&mut data);
        assert_eq!(mapping.item_rect(0), make_rect(108, 112, 200, 228));
        assert_eq!(mapping.item_rect(1), make_rect(200, 112, 292, 228));
        assert_eq!(mapping.item_rect(2), make_rect(108, 228, 200, 344));
    }

    #[test]
    fn list_item_rects_stack_38px_rows_with_the_legacy_inset() {
        let mut data = widget_data();
        data.list_mode = true;
        let mapping = make_mapping(&mut data);
        assert_eq!(mapping.item_rect(0), make_rect(112, 114, 288, 148));
        assert_eq!(mapping.item_rect(1), make_rect(112, 152, 288, 186));
    }

    #[test]
    fn category_ids_follow_directories_and_extensions() {
        let settings = CategorySettings::defaults();
        let folder = directory_entry("docs", FILETIME::default());
        assert_eq!(folder_entry_category_id(&folder, &settings), "folders");
        let mut text = FolderEntry {
            name: "notes.TXT".to_owned(),
            full_path: "C:\\test\\notes.TXT".to_owned(),
            ..FolderEntry::default()
        };
        assert_eq!(folder_entry_category_id(&text, &settings), "documents");
        text.name = "archive.unknown_ext".to_owned();
        assert_eq!(folder_entry_category_id(&text, &settings), "others");
    }
}
