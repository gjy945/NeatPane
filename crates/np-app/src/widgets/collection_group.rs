//! Port of the legacy `src/widgets/collection_group.cpp`.

use std::cell::RefCell;
use std::collections::HashSet;

use windows::core::Interface;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::System::Com::IDataObject;

use crate::constants::MIN_CELL_HEIGHT;
use crate::core::container::{BarStyle, Container, ContainerPtr, SlotCache};
use crate::core::item::{DesktopIcon, Item, ItemKind, ItemPtr};
use crate::core::slot::{HitRegion, Slot};
use crate::core::slot_contract::{self, SlotSurfaceKind};
use crate::l10n;
use crate::types::{DesktopWidget, DesktopWidgetType, GridPage};
use crate::utils::{is_rect_empty_rect, make_rect, to_upper_invariant};
use crate::widget_preview_scene::WidgetPreviewScene;
use crate::widgets::collection_group_rules::{
    clip_to_viewport, marquee_selects_viewport_item, reorder_items, resolve_active_item,
    Rect as RuleRect,
};
use crate::widgets::widget_base::{
    ScrollingItemWidget, WidgetApp, WidgetAppPtr, WidgetHit, WidgetScrollMetrics,
};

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

/// Adapter item standing in for a hosted collection widget's label.
pub struct CollectionGroupEntryItem {
    collection: *mut DesktopWidget,
    container: Option<ContainerPtr>,
    app: Option<WidgetAppPtr>,
    bounds: RECT,
}

impl CollectionGroupEntryItem {
    /// Creates the adapter over the collection widget's data.
    #[must_use]
    pub fn new(
        collection: *mut DesktopWidget,
        container: Option<ContainerPtr>,
        app: Option<WidgetAppPtr>,
    ) -> Self {
        Self {
            collection,
            container,
            app,
            bounds: RECT::default(),
        }
    }

    /// Legacy `GetCollectionId`.
    #[must_use]
    pub fn collection_id(&self) -> String {
        if self.collection.is_null() {
            return String::new();
        }
        // SAFETY: the desktop model owns the widget data.
        unsafe { (*self.collection).id.clone() }
    }
}

impl Item for CollectionGroupEntryItem {
    fn kind(&self) -> ItemKind {
        ItemKind::CollectionGroupEntry
    }

    fn title(&self) -> String {
        if self.collection.is_null() {
            return String::new();
        }
        // SAFETY: the desktop model owns the widget data.
        unsafe { (*self.collection).title.clone() }
    }

    fn path(&self) -> String {
        String::new()
    }

    fn icon_bitmap(&self) -> Option<HBITMAP> {
        None
    }

    fn bounds(&self) -> RECT {
        self.bounds
    }

    fn set_bounds(&mut self, bounds: RECT) {
        self.bounds = bounds;
    }

    fn is_selected(&self) -> bool {
        if self.collection.is_null() {
            return false;
        }
        // SAFETY: the desktop model owns the widget data.
        unsafe { (*self.collection).selected }
    }

    fn set_selected(&mut self, selected: bool) {
        if !self.collection.is_null() {
            // SAFETY: the desktop model owns the widget data.
            unsafe { (*self.collection).selected = selected };
        }
    }

    fn container(&self) -> Option<ContainerPtr> {
        self.container
    }

    fn draw(&mut self, context: &ID2D1RenderTarget, rect: RECT, state: i32) {
        let Some(app) = self.app else {
            return;
        };
        if self.collection.is_null() {
            return;
        }
        // SAFETY: the app owns the widgets for the session.
        let app = unsafe { &*app };
        // SAFETY: the desktop model owns the widget data.
        let collection = unsafe { &*self.collection };
        let light = app.is_light_content_theme();
        app.draw_d2d_rounded_rectangle(
            context,
            rect,
            8.0,
            if state >= 2 {
                color(0.39, 0.66, 1.0, 0.28)
            } else if light {
                color(0.94, 0.95, 0.97, 0.96)
            } else {
                color(0.12, 0.14, 0.18, 0.96)
            },
            color(0.39, 0.66, 1.0, 0.72),
        );
        let mut text = rect;
        inflate(&mut text, -10, -4);
        let format = app.fallback_list_item_text_format();
        app.draw_d2d_text(
            context,
            &collection.title,
            text,
            format.as_ref(),
            if light {
                color(0.0, 0.0, 0.0, 0.88)
            } else {
                color(1.0, 1.0, 1.0, 0.92)
            },
            DWRITE_WORD_WRAPPING_NO_WRAP,
        );
    }

    fn create_data_object(&mut self) -> Option<IDataObject> {
        None
    }
}

/// Collection group: searchable tab strip over several Collection widgets.
pub struct CollectionGroup {
    /// Shared scrolling widget state.
    pub scrolling: ScrollingItemWidget,
    #[allow(clippy::vec_box)]
    slot_item_cache: RefCell<Vec<Box<DesktopIcon>>>,
    #[allow(clippy::vec_box)]
    drag_source_cache: RefCell<Vec<Box<CollectionGroupEntryItem>>>,
    #[allow(clippy::vec_box)]
    member_item_cache: RefCell<Vec<Box<DesktopIcon>>>,
    visible_collection_ids: RefCell<Vec<String>>,
    visible_item_keys: RefCell<Vec<String>>,
    visible_search_text: RefCell<String>,
    visible_category_id: RefCell<String>,
    #[allow(clippy::vec_box)]
    tab_item_cache: RefCell<Option<Box<CollectionGroupEntryItem>>>,
    #[allow(clippy::vec_box)]
    tab_drop_slot: RefCell<Option<Box<Slot>>>,
}

impl CollectionGroup {
    /// Creates a collection group over the legacy data and app pointers.
    #[must_use]
    pub fn new(data: Option<*mut DesktopWidget>, app: Option<WidgetAppPtr>) -> Self {
        Self {
            scrolling: ScrollingItemWidget::new(data, app),
            slot_item_cache: RefCell::new(Vec::new()),
            drag_source_cache: RefCell::new(Vec::new()),
            member_item_cache: RefCell::new(Vec::new()),
            visible_collection_ids: RefCell::new(Vec::new()),
            visible_item_keys: RefCell::new(Vec::new()),
            visible_search_text: RefCell::new(String::new()),
            visible_category_id: RefCell::new(String::new()),
            tab_item_cache: RefCell::new(None),
            tab_drop_slot: RefCell::new(None),
        }
    }

    fn widget(&self) -> &super::widget_base::Widget {
        &self.scrolling.container.widget
    }

    /// Desktop widget data owned by this group.
    #[must_use]
    pub fn widget_data_ptr(&self) -> Option<*mut DesktopWidget> {
        self.widget().data()
    }

    fn data(&self) -> Option<&DesktopWidget> {
        self.widget().data_ref()
    }

    fn app(&self) -> Option<&dyn WidgetApp> {
        self.widget().app_ref()
    }

    fn app_ptr(&self) -> Option<WidgetAppPtr> {
        self.widget().app()
    }

    fn preview_scene(&self) -> Option<*mut WidgetPreviewScene> {
        self.widget().preview_scene()
    }

    fn self_ptr(&self) -> ContainerPtr {
        let this: *const CollectionGroup = self;
        this as *mut CollectionGroup as ContainerPtr
    }

    fn pages(&self) -> Vec<GridPage> {
        self.app()
            .map_or_else(Vec::new, WidgetApp::desktop_grid_pages)
    }

    /// Legacy `FindCollectionWidget`.
    fn find_collection_widget(&self, id: &str) -> Option<*mut DesktopWidget> {
        if let Some(scene) = self.preview_scene() {
            // SAFETY: the preview scene outlives the render call.
            return unsafe {
                (*scene)
                    .find_widget(id)
                    .map(|widget| widget as *mut DesktopWidget)
            };
        }
        self.app()?.widget_ptr_by_id(id)
    }

    fn active_collection(&self) -> Option<*mut DesktopWidget> {
        let id = self.active_collection_id();
        let child = self.find_collection_widget(&id)?;
        // SAFETY: the desktop model owns the widget data.
        if unsafe { (*child).widget_type } == DesktopWidgetType::Collection {
            Some(child)
        } else {
            None
        }
    }

    /// Legacy `GetVisibleCollectionIds`.
    #[must_use]
    pub fn visible_collection_ids(&self) -> Vec<String> {
        let mut visible = self.visible_collection_ids.borrow_mut();
        visible.clear();
        let Some(data) = self.data() else {
            return visible.clone();
        };
        if self.app().is_none() {
            return visible.clone();
        }
        for id in &data.child_widget_ids {
            if let Some(scene) = self.preview_scene() {
                // SAFETY: the preview scene outlives the render call.
                if let Some(child) = unsafe { (*scene).find_widget_const(id) } {
                    if child.widget_type == DesktopWidgetType::Collection {
                        visible.push(id.clone());
                    }
                }
                continue;
            }
            if let Some(child) = self.app().and_then(|app| app.widget_ptr_by_id(id)) {
                // SAFETY: the desktop model owns the widget data.
                if unsafe { (*child).widget_type } == DesktopWidgetType::Collection {
                    visible.push(id.clone());
                }
            }
        }
        visible.clone()
    }

    /// Legacy `GetVisibleItemKeys`.
    #[must_use]
    pub fn visible_item_keys(&self) -> Vec<String> {
        let mut visible = self.visible_item_keys.borrow_mut();
        visible.clear();
        let Some(data) = self.data() else {
            return visible.clone();
        };
        if self.app().is_none() {
            return visible.clone();
        }

        let active = self.active_collection_id();
        let query = if data.show_search_box {
            self.scrolling.search_text()
        } else {
            String::new()
        };
        *self.visible_category_id.borrow_mut() = active.clone();
        *self.visible_search_text.borrow_mut() = query.clone();

        let mut seen: HashSet<String> = HashSet::new();
        if let Some(child) = self.find_collection_widget(&active) {
            // SAFETY: the desktop model owns the widget data.
            let item_keys = unsafe { (*child).item_keys.clone() };
            for raw_key in &item_keys {
                let key = to_upper_invariant(raw_key);
                if !seen.insert(key.clone()) {
                    continue;
                }
                if let Some(scene) = self.preview_scene() {
                    // SAFETY: the preview scene outlives the render call.
                    let sample = unsafe { (*scene).find_item(raw_key) };
                    if sample.is_none() {
                        continue;
                    }
                    if !query.is_empty()
                        && !crate::search_match::name_matches_query(
                            &sample.expect("checked").title,
                            &query,
                        )
                    {
                        continue;
                    }
                } else if let Some(app) = self.app() {
                    let Some(item_index) = app.find_item_index_by_key(&key) else {
                        continue;
                    };
                    let Some(item_ptr) = app.desktop_item_ptr(item_index) else {
                        continue;
                    };
                    // SAFETY: the desktop model owns the item.
                    if !query.is_empty()
                        && !crate::search_match::name_matches_query(
                            &unsafe { &*item_ptr }.name,
                            &query,
                        )
                    {
                        continue;
                    }
                }
                visible.push(raw_key.clone());
            }
        }
        visible.clone()
    }

    /// Legacy `GetActiveCollectionId`.
    #[must_use]
    pub fn active_collection_id(&self) -> String {
        let Some(data) = self.data() else {
            return String::new();
        };
        resolve_active_item(&self.visible_collection_ids(), &data.active_category_id)
    }

    /// Legacy `GetActiveCollectionId` alias used by the app.
    #[must_use]
    pub fn get_active_collection_id(&self) -> String {
        self.active_collection_id()
    }

    /// Legacy `InvalidateFilterCache`.
    pub fn invalidate_filter_cache(&mut self) {
        self.visible_collection_ids.borrow_mut().clear();
        self.visible_item_keys.borrow_mut().clear();
        self.visible_search_text.borrow_mut().clear();
        self.visible_category_id.borrow_mut().clear();
        self.scrolling.container.invalidate_slots();
    }

    /// Legacy `GetSearchBoxRect`.
    #[must_use]
    pub fn search_box_rect(&self) -> RECT {
        self.scrolling
            .categorized_search_box_rect(self.data().is_some_and(|data| data.show_search_box))
    }

    /// Legacy `CollectionGroupTabsRect`.
    #[must_use]
    pub fn tabs_rect(&self) -> RECT {
        let search = self.search_box_rect();
        self.scrolling
            .categorized_tabs_rect(!self.visible_collection_ids().is_empty(), search)
    }

    /// Legacy `CollectionGroupContentRect`.
    #[must_use]
    pub fn content_rect(&self) -> RECT {
        let mut body = self.scrolling.container.body_rect();
        inflate(&mut body, -self.widget().cu(4.0), -self.widget().cu(8.0));
        let search = self.search_box_rect();
        if !is_rect_empty_rect(&search) {
            body.top = body.bottom.min(search.bottom + self.widget().cu(8.0));
        }
        let tabs = self.tabs_rect();
        if !is_rect_empty_rect(&tabs) {
            body.top = body.bottom.min(tabs.bottom + self.widget().cu(8.0));
        }
        body
    }

    /// Legacy `GetContentViewportRect`.
    #[must_use]
    pub fn content_viewport_rect(&self) -> RECT {
        self.content_rect()
    }

    fn tab_title(&self, tab_index: usize) -> String {
        let children = self.visible_collection_ids();
        if tab_index >= children.len() {
            return String::new();
        }
        self.find_collection_widget(&children[tab_index])
            .map_or_else(String::new, |child| {
                // SAFETY: the desktop model owns the widget data.
                unsafe { (*child).title.clone() }
            })
    }

    fn tab_item_count(&self, tab_index: usize) -> usize {
        let children = self.visible_collection_ids();
        if tab_index >= children.len() {
            return 0;
        }
        let Some(child) = self.find_collection_widget(&children[tab_index]) else {
            return 0;
        };
        // SAFETY: the desktop model owns the widget data.
        let keys = unsafe { (*child).item_keys.clone() };
        let mut unique: HashSet<String> = HashSet::new();
        for key in &keys {
            unique.insert(to_upper_invariant(key));
        }
        unique.len()
    }

    fn tab_display_text(&self, tab_index: usize) -> String {
        format!(
            "{} {}",
            self.tab_title(tab_index),
            self.tab_item_count(tab_index)
        )
    }

    fn tab_widths(&self, available_width: i32) -> Vec<i32> {
        let count = self.visible_collection_ids().len();
        let mut labels = Vec::with_capacity(count);
        for index in 0..count {
            labels.push(self.tab_display_text(index));
        }
        self.scrolling
            .build_categorized_tab_widths(&labels, available_width)
    }

    fn tab_rect(&self, tab_index: usize) -> RECT {
        let Some(data_ptr) = self.widget().data() else {
            return RECT::default();
        };
        let children = self.visible_collection_ids();
        if tab_index >= children.len() {
            return RECT::default();
        }
        let tabs = self.tabs_rect();
        if is_rect_empty_rect(&tabs) {
            return RECT::default();
        }
        let widths = self.tab_widths(tabs.right - tabs.left);
        if tab_index >= widths.len() {
            return RECT::default();
        }
        let total_width: i32 = widths.iter().sum();
        let max_scroll = (total_width - (tabs.right - tabs.left)).max(0);
        // SAFETY: the desktop model owns the widget data.
        let scroll = unsafe { (*data_ptr).tab_scroll_offset }.clamp(0, max_scroll);
        // SAFETY: the desktop model owns the widget data.
        unsafe { (*data_ptr).tab_scroll_offset = scroll };
        let mut left = tabs.left - scroll;
        for width in widths.iter().take(tab_index) {
            left += *width;
        }
        let width = widths[tab_index];
        let mut rect = make_rect(left, tabs.top, left + width, tabs.bottom);
        inflate(&mut rect, -self.widget().cu(2.0), -self.widget().cu(2.0));
        clip_to_viewport(
            &RuleRect::new(rect.left, rect.top, rect.right, rect.bottom),
            &RuleRect::new(tabs.left, tabs.top, tabs.right, tabs.bottom),
        )
        .map_or_else(RECT::default, |clipped| {
            make_rect(clipped.left, clipped.top, clipped.right, clipped.bottom)
        })
    }

    fn tab_index_at_point(&self, point: POINT) -> Option<usize> {
        let count = self.visible_collection_ids().len();
        for index in 0..count {
            let tab = self.tab_rect(index);
            if !is_rect_empty_rect(&tab) && pt_in_rect(&tab, point) {
                return Some(index);
            }
        }
        None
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
            return self.widget().cu(MIN_CELL_HEIGHT as f32);
        };
        for page in self.pages() {
            if page.id == data.grid_cell.page_id {
                return page.cell_height;
            }
        }
        self.widget().cu(MIN_CELL_HEIGHT as f32)
    }

    /// Vertical gap between item rows: 「隐藏名称时的行间距」 when the widget
    /// hides item names, otherwise the rows are contiguous.
    fn row_gap_y(&self) -> i32 {
        self.compact_grid_metrics().map_or(0, |(_, gap)| gap)
    }

    /// Legacy `CollectionGroupItemRect`.
    #[must_use]
    pub fn item_rect(&self, index: usize) -> RECT {
        let Some(data) = self.data() else {
            return RECT::default();
        };
        let content = self.content_rect();
        let scroll = self.scrolling.scroll_offset(self.max_scroll_offset());
        if data.list_mode {
            let item_height = self.widget().cu(38.0);
            let mut rect = make_rect(
                content.left,
                content.top + index as i32 * item_height - scroll,
                content.right,
                content.top + (index as i32 + 1) * item_height - scroll,
            );
            inflate(&mut rect, -self.widget().cu(4.0), -self.widget().cu(2.0));
            return rect;
        }
        let columns = data.grid_span.columns.max(1);
        let column = (index as i32) % columns;
        let row = (index as i32) / columns;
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

    fn content_height(&self, item_count: usize) -> i32 {
        let Some(data) = self.data() else {
            return 0;
        };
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

    fn list_toggle_rect(&self) -> RECT {
        let handle = self.scrolling.container.move_handle_rect();
        let scale = self.widget().bar_scale();
        let size = self.widget().cu(14.0 * scale);
        let gap = self.widget().cu(4.0 * scale);
        let resize_reserve = self.widget().cu(20.0 * scale);
        make_rect(
            handle.right - resize_reserve - gap - size,
            handle.top + (handle.bottom - handle.top - size) / 2,
            handle.right - resize_reserve - gap,
            handle.top + (handle.bottom - handle.top + size) / 2,
        )
    }

    /// Legacy `GetTabRectById`.
    #[must_use]
    pub fn tab_rect_by_id(&self, collection_id: &str) -> RECT {
        let children = self.visible_collection_ids();
        children
            .iter()
            .position(|id| id == collection_id)
            .map_or_else(RECT::default, |index| self.tab_rect(index))
    }

    /// Legacy `EnsureTabVisible`.
    pub fn ensure_tab_visible(&mut self, tab_index: usize) {
        let Some(data_ptr) = self.widget().data() else {
            return;
        };
        let children = self.visible_collection_ids();
        if tab_index >= children.len() {
            return;
        }
        let tabs = self.tabs_rect();
        if is_rect_empty_rect(&tabs) {
            return;
        }
        let viewport_width = (tabs.right - tabs.left).max(0);
        let widths = self.tab_widths(viewport_width);
        if tab_index >= widths.len() {
            return;
        }
        let max_scroll = (widths.iter().sum::<i32>() - viewport_width).max(0);
        // SAFETY: the desktop model owns the widget data.
        let mut scroll = unsafe { (*data_ptr).tab_scroll_offset };
        let mut raw_left = tabs.left - scroll;
        for width in widths.iter().take(tab_index) {
            raw_left += *width;
        }
        let raw_right = raw_left + widths[tab_index];
        if raw_left < tabs.left {
            scroll -= tabs.left - raw_left;
        } else if raw_right > tabs.right {
            scroll += raw_right - tabs.right;
        }
        scroll = scroll.clamp(0, max_scroll);
        // SAFETY: the desktop model owns the widget data.
        unsafe { (*data_ptr).tab_scroll_offset = scroll };
    }

    /// Legacy `GetTabItemAtPoint`.
    #[must_use]
    pub fn tab_item_at_point(&self, pt: POINT) -> Option<*mut CollectionGroupEntryItem> {
        let tab_index = self.tab_index_at_point(pt)?;
        let app = self.app()?;
        let children = self.visible_collection_ids();
        if tab_index >= children.len() {
            return None;
        }
        let child = app.widget_ptr_by_id(&children[tab_index])?;
        let mut cache = self.tab_item_cache.borrow_mut();
        *cache = Some(Box::new(CollectionGroupEntryItem::new(
            child,
            Some(self.self_ptr()),
            self.app_ptr(),
        )));
        let item = cache.as_mut().expect("just stored");
        item.set_bounds(self.tab_rect(tab_index));
        Some(&mut **item as *mut CollectionGroupEntryItem)
    }

    /// Legacy `GetSlotCount`.
    #[must_use]
    pub fn slot_count(&self) -> usize {
        self.visible_item_keys().len()
    }

    /// Legacy `GetItemHeight`.
    #[must_use]
    pub fn item_height(&self) -> i32 {
        let Some(data) = self.data() else {
            return self.widget().cu(38.0);
        };
        if data.list_mode {
            return self.widget().cu(38.0);
        }
        self.cell_height()
    }

    /// Legacy `GetItemWidth`.
    #[must_use]
    pub fn item_width(&self) -> i32 {
        let content = self.content_viewport_rect();
        let Some(data) = self.data() else {
            return (content.right - content.left).max(1);
        };
        if data.list_mode {
            return (content.right - content.left).max(1);
        }
        ((content.right - content.left) / data.grid_span.columns.max(1)).max(1)
    }

    fn get_slot_item(&self, index: usize) -> Option<ItemPtr> {
        let keys = self.visible_item_keys();
        if index >= keys.len() || self.app().is_none() {
            return None;
        }
        let app_host = self.app().map(|app| app.item_render_host_ptr());
        if let Some(scene) = self.preview_scene() {
            // SAFETY: the preview scene outlives the render call.
            let item_ptr = unsafe { (*scene).find_desktop_item(&keys[index])? };
            let icon = Box::new(DesktopIcon::new(
                std::ptr::from_mut(item_ptr),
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

    fn build_group_slots(&mut self) -> Vec<Slot> {
        self.slot_item_cache.borrow_mut().clear();
        let Some(data_ptr) = self.widget().data() else {
            return Vec::new();
        };
        if self.app().is_none() {
            return Vec::new();
        }
        let count = self.visible_item_keys().len();
        if count == 0 {
            return Vec::new();
        }
        let content = self.content_viewport_rect();
        let visible_height = (content.bottom - content.top).max(1);
        // SAFETY: the desktop model owns the widget data.
        let data = unsafe { &*data_ptr };
        let scroll = self.scrolling.scroll_offset(self.max_scroll_offset());
        let first_index: usize;
        let last_index: usize;
        if data.list_mode {
            let height = self.widget().cu(38.0);
            let first_row = 0.max(scroll / height - 1);
            let last_row = (scroll + visible_height + height - 1) / height + 1;
            first_index = first_row as usize;
            last_index = count.min(last_row.max(first_row) as usize);
        } else {
            let columns = data.grid_span.columns.max(1);
            let height = self.item_height().max(1);
            let first_row = 0.max(scroll / height - 1);
            let last_row = (scroll + visible_height + height - 1) / height + 1;
            first_index = count.min((first_row * columns) as usize);
            last_index = count.min((last_row.max(first_row) * columns) as usize);
        }
        let mut slots = Vec::with_capacity(last_index - first_index);
        for index in first_index..last_index {
            let bounds = self.item_rect(index);
            if is_rect_empty_rect(&bounds) {
                continue;
            }
            let mut slot = Slot::new(Some(self.self_ptr()), bounds, index);
            if let Some(item) = self.get_slot_item(index) {
                // SAFETY: the item is owned by the render host.
                unsafe { (*item).set_bounds(bounds) };
                slot.set_item(Some(item));
            }
            slots.push(slot);
        }
        slots
    }

    /// Legacy `GetMemberItem`.
    #[must_use]
    pub fn member_item(&self, index: usize) -> Option<ItemPtr> {
        let app = self.app()?;
        let keys = self.visible_item_keys();
        if index >= keys.len() {
            return None;
        }
        let item_index = app.find_item_index_by_key(&keys[index])?;
        let item_ptr = app.desktop_item_ptr(item_index)?;
        let app_host = app.item_render_host_ptr();
        let bounds = self.item_rect(index);
        let icon = Box::new(DesktopIcon::new(
            item_ptr,
            Some(self.self_ptr()),
            Some(app_host),
        ));
        let mut cache = self.member_item_cache.borrow_mut();
        cache.push(icon);
        let icon = cache.last_mut().expect("just pushed");
        Item::set_bounds(&mut **icon, bounds);
        Some(&mut **icon as *mut DesktopIcon as *mut dyn Item)
    }

    /// Legacy `GetSelectedItems`.
    #[must_use]
    pub fn selected_items(&self) -> Vec<*mut dyn Item> {
        let mut cache = self.drag_source_cache.borrow_mut();
        cache.clear();
        let mut result = Vec::new();
        let Some(data) = self.data() else {
            return result;
        };
        if self.app().is_none() {
            return result;
        }
        for (index, id) in data.child_widget_ids.iter().enumerate() {
            let Some(child) = self.find_collection_widget(id) else {
                continue;
            };
            // SAFETY: the desktop model owns the widget data.
            if !unsafe { (*child).selected } {
                continue;
            }
            let mut item = Box::new(CollectionGroupEntryItem::new(
                child,
                Some(self.self_ptr()),
                self.app_ptr(),
            ));
            Item::set_bounds(&mut *item, self.tab_rect(index));
            let raw: *mut dyn Item = &mut *item;
            cache.push(item);
            result.push(raw);
        }
        if !result.is_empty() {
            return result;
        }
        let keys = self.visible_item_keys();
        for (index, key) in keys.iter().enumerate() {
            let Some(app) = self.app() else {
                break;
            };
            let Some(item_index) = app.find_item_index_by_key(key) else {
                continue;
            };
            let Some(item_ptr) = app.desktop_item_ptr(item_index) else {
                continue;
            };
            // SAFETY: the desktop model owns the item.
            if !unsafe { (*item_ptr).selected } {
                continue;
            }
            if let Some(item) = self.member_item(index) {
                result.push(item);
            }
        }
        result
    }

    /// Legacy `GetSelectedMemberIndices`.
    #[must_use]
    pub fn selected_member_indices(&self) -> Vec<usize> {
        let mut result = Vec::new();
        let Some(data) = self.data() else {
            return result;
        };
        if self.app().is_none() {
            return result;
        }
        for (index, id) in data.child_widget_ids.iter().enumerate() {
            let Some(child) = self.find_collection_widget(id) else {
                continue;
            };
            // SAFETY: the desktop model owns the widget data.
            if unsafe { (*child).selected } {
                result.push(index);
            }
        }
        result
    }

    /// Legacy `ReorderMembers`.
    pub fn reorder_members(&mut self, indices: &[usize], insert_before: usize) {
        let Some(data_ptr) = self.widget().data() else {
            return;
        };
        if indices.is_empty() {
            return;
        }
        // SAFETY: the desktop model owns the widget data.
        let children = unsafe { (*data_ptr).child_widget_ids.clone() };
        let reordered = reorder_items(&children, indices, insert_before);
        // SAFETY: the desktop model owns the widget data.
        unsafe { (*data_ptr).child_widget_ids = reordered };
        self.invalidate_filter_cache();
    }

    fn compiled_tab_drop_slot_ptr(&self) -> *mut Slot {
        let mut slot = self.tab_drop_slot.borrow_mut();
        slot.as_mut()
            .map_or(std::ptr::null_mut(), |slot| &mut **slot as *mut Slot)
    }

    /// Legacy `GetDropInsertIndex`.
    #[must_use]
    pub fn drop_insert_index(&self, target_slot: Option<*mut Slot>, region: HitRegion) -> usize {
        let Some(data) = self.data() else {
            return 0;
        };
        if let Some(slot) = target_slot {
            if slot == self.compiled_tab_drop_slot_ptr() {
                let mut index = data.child_widget_ids.len().min(
                    // SAFETY: the caller hands us a slot owned here or by the app.
                    unsafe { (*slot).index() },
                );
                if region == HitRegion::SortAfter {
                    index = data.child_widget_ids.len().min(index + 1);
                }
                return index;
            }
        }
        let Some(active) = self.active_collection() else {
            return 0;
        };
        let visible = self.visible_item_keys();
        let mut visible_insert = target_slot.map_or_else(
            || visible.len(),
            |slot| {
                // SAFETY: the caller hands us a slot from this container.
                unsafe { (*slot).index() }
            },
        );
        if target_slot.is_some() && region == HitRegion::SortAfter {
            visible_insert += 1;
        }
        if visible_insert < visible.len() {
            let anchor = to_upper_invariant(&visible[visible_insert]);
            // SAFETY: the desktop model owns the widget data.
            let item_keys = unsafe { (*active).item_keys.clone() };
            for (index, key) in item_keys.iter().enumerate() {
                if to_upper_invariant(key) == anchor {
                    return index;
                }
            }
        }
        // SAFETY: the desktop model owns the widget data.
        unsafe { (*active).item_keys.len() }
    }

    /// Legacy `GetTotalContentHeight`.
    #[must_use]
    pub fn total_content_height(&self) -> i32 {
        self.content_height(self.visible_item_keys().len())
    }

    /// Legacy `GetVisibleContentHeight`.
    #[must_use]
    pub fn visible_content_height(&self) -> i32 {
        let content = self.content_viewport_rect();
        (content.bottom - content.top).max(0)
    }

    /// Legacy `GetMaxScrollOffset`.
    #[must_use]
    pub fn max_scroll_offset(&self) -> i32 {
        (self.total_content_height() - self.visible_content_height()
            + self.widget().cu(MIN_CELL_HEIGHT as f32 / 2.0))
        .max(0)
    }

    /// Legacy `ApplyMarqueeSelection`.
    pub fn apply_marquee_selection(&self, content_rect: RECT) {
        if self.data().is_none() || self.app().is_none() {
            return;
        }
        let active = self.active_collection_id();
        if let Some(child) = self.find_collection_widget(&active) {
            // SAFETY: the desktop model owns the widget data.
            let item_keys = unsafe { (*child).item_keys.clone() };
            if let Some(app) = self.app() {
                for key in &item_keys {
                    if let Some(item_index) = app.find_item_index_by_key(key) {
                        if let Some(item_ptr) = app.desktop_item_ptr(item_index) {
                            // SAFETY: the desktop model owns the item.
                            unsafe { (*item_ptr).selected = false };
                        }
                    }
                }
            }
        }
        let keys = self.visible_item_keys();
        let scroll = self.scrolling.scroll_offset(self.max_scroll_offset());
        let Some(app) = self.app() else {
            return;
        };
        for (index, key) in keys.iter().enumerate() {
            let Some(item_index) = app.find_item_index_by_key(key) else {
                continue;
            };
            let Some(item_ptr) = app.desktop_item_ptr(item_index) else {
                continue;
            };
            let item_rect = self.item_rect(index);
            let selected = marquee_selects_viewport_item(
                RuleRect::new(
                    item_rect.left,
                    item_rect.top,
                    item_rect.right,
                    item_rect.bottom,
                ),
                scroll,
                &RuleRect::new(
                    content_rect.left,
                    content_rect.top,
                    content_rect.right,
                    content_rect.bottom,
                ),
            );
            // SAFETY: the desktop model owns the item.
            unsafe { (*item_ptr).selected = selected };
        }
    }

    /// Legacy `CategoryIdAtPoint`.
    #[must_use]
    pub fn category_id_at_point(&self, pt: POINT) -> String {
        let Some(index) = self.tab_index_at_point(pt) else {
            return String::new();
        };
        let children = self.visible_collection_ids();
        children.get(index).cloned().unwrap_or_default()
    }

    /// Legacy `TryScrollTabs`.
    pub fn try_scroll_tabs(&mut self, pt: POINT, delta: i32) -> bool {
        let Some(data_ptr) = self.widget().data() else {
            return false;
        };
        let tabs = self.tabs_rect();
        if is_rect_empty_rect(&tabs) || !pt_in_rect(&tabs, pt) {
            return false;
        }
        let widths = self.tab_widths(tabs.right - tabs.left);
        let max_scroll = (widths.iter().sum::<i32>() - (tabs.right - tabs.left)).max(0);
        if max_scroll <= 0 {
            return false;
        }
        // SAFETY: the desktop model owns the widget data.
        unsafe {
            (*data_ptr).tab_scroll_offset =
                ((*data_ptr).tab_scroll_offset - delta / 2).clamp(0, max_scroll);
        }
        true
    }

    /// Legacy `HitTestWidget`.
    #[must_use]
    pub fn group_hit_test_widget(&self, pt: POINT) -> WidgetHit {
        let base = self.scrolling.container.hit_test_widget(pt);
        if base == WidgetHit::None {
            return base;
        }
        let search = self.search_box_rect();
        if !is_rect_empty_rect(&search) && pt_in_rect(&search, pt) {
            return WidgetHit::SearchBox;
        }
        if !self.category_id_at_point(pt).is_empty() {
            return WidgetHit::CategoryTab;
        }
        if base == WidgetHit::MoveHandle && pt_in_rect(&self.list_toggle_rect(), pt) {
            return WidgetHit::ListToggleBtn;
        }
        base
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
        let light = app.is_light_content_theme();
        let privacy_active = data.privacy_mode
            && !app.drag_session_active()
            && !app.external_drag_active()
            && !pt_in_rect(&data.bounds, app.last_mouse_point());
        self.scrolling
            .draw_search_box(context, self.search_box_rect());

        let children = self.visible_collection_ids();
        let tabs = self.tabs_rect();
        if !is_rect_empty_rect(&tabs) {
            let active = self.active_collection_id();
            let clip = app.to_d2d_rect(tabs);
            // SAFETY: paired with PopAxisAlignedClip below.
            unsafe { context.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
            for (index, id) in children.iter().enumerate() {
                let tab = self.tab_rect(index);
                if is_rect_empty_rect(&tab) {
                    continue;
                }
                let selected = *id == active;
                let hovered = !self.widget().is_preview_rendering()
                    && pt_in_rect(&tab, app.last_mouse_point());
                let label = self.tab_display_text(index);
                self.scrolling
                    .draw_categorized_tab(context, tab, &label, selected, hovered);
            }
            // SAFETY: paired with PushAxisAlignedClip above.
            unsafe { context.PopAxisAlignedClip() };
        }

        let content = self.content_viewport_rect();
        let empty_text = |key: &str| {
            let format = self
                .widget()
                .cu_text_format(13.0, false, true)
                .or_else(|| app.fallback_list_item_text_format());
            app.draw_d2d_text(
                &target,
                &l10n::tr(key),
                content,
                format.as_ref(),
                if light {
                    color(0.0, 0.0, 0.0, 0.68)
                } else {
                    color(1.0, 1.0, 1.0, 0.66)
                },
                DWRITE_WORD_WRAPPING_WRAP,
            );
        };
        if children.is_empty() {
            empty_text("widget.collection_group.empty");
            return;
        }

        let keys = self.visible_item_keys();
        if keys.is_empty() {
            if self.scrolling.search_text().is_empty() {
                empty_text("widget.collection_group.empty_items");
            } else {
                empty_text("widget.categories.no_results");
            }
            return;
        }

        let clip = app.to_d2d_rect(content);
        // SAFETY: paired with PopAxisAlignedClip below.
        unsafe { context.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        for slot in self.scrolling.container.cached_slots() {
            let Some(item) = slot.item() else {
                continue;
            };
            let row = slot.bounds();
            if row.bottom <= content.top || row.top >= content.bottom {
                continue;
            }
            let icon = item as *mut DesktopIcon;
            // SAFETY: slots hold icons while their cache is alive.
            let item_ptr = unsafe { (*icon).desktop_item() };
            if item_ptr.is_null() {
                continue;
            }
            // SAFETY: the desktop model owns the item.
            let item_ref = unsafe { &*item_ptr };
            if data.list_mode {
                if privacy_active {
                    self.scrolling.draw_privacy_placeholder(
                        context,
                        row,
                        &item_ref.name,
                        false,
                        true,
                    );
                } else {
                    self.scrolling.draw_list_item(
                        context,
                        row,
                        item_ref
                            .icon_bitmap
                            .as_ref()
                            .map(crate::types::OwnedBitmap::handle)
                            .unwrap_or(HBITMAP(std::ptr::null_mut())),
                        item_ref.sys_icon_index,
                        &item_ref.name,
                        item_ref.selected,
                    );
                }
            } else if privacy_active {
                self.scrolling
                    .draw_privacy_placeholder(context, row, &item_ref.name, false, true);
            } else {
                let body = self.scrolling.container.body_rect();
                let hovered = !self.widget().is_preview_rendering()
                    && !item_ref.selected
                    && pt_in_rect(&row, app.last_mouse_point())
                    && pt_in_rect(&body, app.last_mouse_point());
                // SAFETY: the icon is boxed in the slot item cache.
                unsafe {
                    (*icon).draw_with_options(
                        &target,
                        row,
                        if item_ref.selected {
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
        }
        // SAFETY: paired with PushAxisAlignedClip above.
        unsafe { context.PopAxisAlignedClip() };
    }

    /// Legacy `DrawButtons`.
    pub fn draw_buttons(&self, context: &ID2D1DeviceContext, _handle_rect: RECT, _hovered: bool) {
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
        let scale = self.widget().bar_scale();
        let format = self
            .widget()
            .cu_fluent_text_format(14.0 * scale)
            .or_else(|| app.fluent_icon_text_format())
            .or_else(|| app.fallback_list_item_text_format());
        let list_toggle = self.list_toggle_rect();
        let list_hot = !self.widget().is_preview_rendering()
            && pt_in_rect(&list_toggle, app.last_mouse_point());
        app.draw_d2d_text(
            &target,
            if data.list_mode {
                "\u{F462}"
            } else {
                "\u{F4ED}"
            },
            list_toggle,
            format.as_ref(),
            if light {
                color(0.10, 0.12, 0.16, if list_hot { 0.85 } else { 0.50 })
            } else {
                color(1.0, 1.0, 1.0, if list_hot { 0.95 } else { 0.60 })
            },
            DWRITE_WORD_WRAPPING_NO_WRAP,
        );
    }

    /// Legacy `DrawDropPreview`.
    pub fn draw_group_drop_preview(
        &self,
        context: &ID2D1DeviceContext,
        slot: *mut Slot,
        region: HitRegion,
    ) {
        let Some(app) = self.app() else {
            return;
        };
        let Ok(target) = context.cast::<ID2D1RenderTarget>() else {
            return;
        };
        if app.drag_session_source_has_collection_entries() && region == HitRegion::Empty {
            let mut frame = self.scrolling.container.frame_rect();
            let padding = self.widget().cu(3.0);
            inflate(&mut frame, padding, padding);
            app.draw_d2d_rounded_rectangle_stroke(
                &target,
                frame,
                self.widget().cu(10.0) as f32,
                color(1.0, 0.72, 0.12, 0.14),
                color(1.0, 0.72, 0.12, 0.92),
                self.widget().cu(2.5) as f32,
            );
            return;
        }
        self.scrolling.container.draw_drop_preview(
            context,
            if slot.is_null() { None } else { Some(slot) },
            region,
            self.scrolling.single_column(),
        );
    }
}

impl Item for CollectionGroup {
    fn kind(&self) -> ItemKind {
        ItemKind::Widget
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

impl Container for CollectionGroup {
    fn title(&self) -> String {
        Item::title(self.widget())
    }

    fn slot_surface_kind(&self) -> SlotSurfaceKind {
        slot_contract::surface_for_widget_type(DesktopWidgetType::CollectionGroup)
    }

    fn slot_cache(&mut self) -> &mut SlotCache {
        &mut self.scrolling.container.cache
    }

    fn slot_cache_ref(&self) -> &SlotCache {
        &self.scrolling.container.cache
    }

    fn build_slots(&mut self) -> Vec<Slot> {
        self.build_group_slots()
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
        let all_collections = source_items
            .iter()
            .all(|item| unsafe { (*(*item)).kind() } == ItemKind::CollectionGroupEntry);
        let force_append = all_collections
            && self
                .category_id_at_point(app.drag_session_current_point())
                .is_empty();
        app.execute_collection_group_drop(
            source_items,
            origin,
            self.self_ptr(),
            target_slot,
            region,
            mods,
            force_append,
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
        let frame = self.scrolling.container.frame_rect();
        if !pt_in_rect(&frame, pt) {
            return (std::ptr::null_mut(), HitRegion::None);
        }
        if let Some(tab_index) = self.tab_index_at_point(pt) {
            let tab = self.tab_rect(tab_index);
            let mut cached = self.tab_drop_slot.borrow_mut();
            *cached = Some(Box::new(Slot::new(Some(self.self_ptr()), tab, tab_index)));
            let slot = cached.as_mut().expect("just stored");
            let region = if pt.x < tab.left + (tab.right - tab.left) / 2 {
                HitRegion::SortBefore
            } else {
                HitRegion::SortAfter
            };
            return (&mut **slot as *mut Slot, region);
        }
        if let Some(app) = self.app() {
            if app.drag_session_source_has_collection_entries() {
                return (std::ptr::null_mut(), HitRegion::Empty);
            }
        }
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
        if region == HitRegion::None || region == HitRegion::Blocked || source_items.is_empty() {
            return String::new();
        }
        let all_collections = source_items
            .iter()
            .all(|item| unsafe { (*(*item)).kind() } == ItemKind::CollectionGroupEntry);
        if all_collections {
            return if origin == Some(self.self_ptr()) {
                l10n::tr("widget.collection_group.reorder_hint")
            } else {
                l10n::tr("widget.collection_group.add_hint")
            };
        }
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
        self.draw_group_drop_preview(context, slot, region);
    }

    fn needs_shell_reload_after_drop(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widget_data() -> DesktopWidget {
        let mut data = DesktopWidget::new();
        data.bounds = make_rect(100, 100, 300, 240);
        data
    }

    fn make_group(data: &mut DesktopWidget) -> CollectionGroup {
        CollectionGroup::new(Some(data as *mut DesktopWidget), None)
    }

    #[test]
    fn content_rect_reserves_the_search_box() {
        let mut data = widget_data();
        let group = make_group(&mut data);
        assert_eq!(group.search_box_rect(), RECT::default());
        assert_eq!(group.content_rect(), make_rect(108, 112, 292, 206));
        data.show_search_box = true;
        assert_eq!(group.search_box_rect(), make_rect(116, 116, 284, 146));
        assert_eq!(group.content_rect(), make_rect(108, 154, 292, 206));
    }

    #[test]
    fn grid_item_rects_follow_the_cell_height() {
        let mut data = widget_data();
        data.grid_span = crate::types::GridSpan {
            columns: 2,
            rows: 2,
        };
        let group = make_group(&mut data);
        assert_eq!(group.item_rect(0), make_rect(108, 112, 200, 228));
        assert_eq!(group.item_rect(1), make_rect(200, 112, 292, 228));
        assert_eq!(group.item_rect(2), make_rect(108, 228, 200, 344));
    }

    #[test]
    fn list_item_rects_stack_rows_and_inset() {
        let mut data = widget_data();
        data.list_mode = true;
        let group = make_group(&mut data);
        assert_eq!(group.item_rect(0), make_rect(112, 114, 288, 148));
        assert_eq!(group.item_rect(1), make_rect(112, 152, 288, 186));
    }

    #[test]
    fn item_metrics_match_the_list_and_grid_modes() {
        let mut data = widget_data();
        let group = make_group(&mut data);
        assert_eq!(group.item_height(), 116);
        assert_eq!(group.item_width(), 184);
        data.grid_span = crate::types::GridSpan {
            columns: 2,
            rows: 2,
        };
        assert_eq!(group.item_width(), 92);
        data.list_mode = true;
        assert_eq!(group.item_height(), 38);
        assert_eq!(group.item_width(), 184);
    }

    #[test]
    fn list_toggle_sits_left_of_the_resize_reserve() {
        let mut data = widget_data();
        let group = make_group(&mut data);
        assert_eq!(group.list_toggle_rect(), make_rect(254, 215, 268, 229));
    }

    #[test]
    fn entry_items_report_collection_identity() {
        let mut data = widget_data();
        data.id = "collection-1".to_owned();
        data.title = "Inbox".to_owned();
        let mut item = CollectionGroupEntryItem::new(&mut data as *mut DesktopWidget, None, None);
        assert_eq!(item.kind(), ItemKind::CollectionGroupEntry);
        assert_eq!(item.title(), "Inbox");
        assert_eq!(item.collection_id(), "collection-1");
        Item::set_bounds(&mut item, make_rect(1, 2, 3, 4));
        assert_eq!(Item::bounds(&item), make_rect(1, 2, 3, 4));
        Item::set_selected(&mut item, true);
        assert!(data.selected);
    }
}
