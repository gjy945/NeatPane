//! Port of the legacy `src/widgets/file_group.cpp`.
//!
//! `FileGroup` hosts `FileCategories` or `FolderMapping` children behind a
//! source-tab strip. The hosted child keeps ownership of its data; the group
//! temporarily projects its own geometry/search state onto it while drawing
//! or measuring, exactly like the legacy `HostedFileSourceScope`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use windows::core::Interface;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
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
use crate::core::dock::DockEntryItem;
use crate::core::item::{DesktopIcon, FolderEntryIcon, Item, ItemKind, ItemPtr, ItemRenderHost};
use crate::core::slot::{HitRegion, Slot};
use crate::core::slot_contract::{self, SlotSurfaceKind};
use crate::l10n;
use crate::menu_fluent_glyphs::K_DATE_HEADER;
use crate::types::{DesktopWidget, DesktopWidgetType, DockEntryType, GridPage, GridSpan};
use crate::utils::{is_rect_empty_rect, make_rect, to_upper_invariant};
use crate::widget_preview_scene::{WidgetPreviewScene, WidgetRenderOptions};
use crate::widgets::collection_group_rules::{
    clamp_independent_tab_scroll, clip_to_viewport, reorder_items, resolve_active_item,
    should_show_file_group_source_tabs, should_show_inner_category_tabs, Rect as RuleRect,
};
use crate::widgets::file_categories::FileCategories;
use crate::widgets::folder_mapping::FolderMapping;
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

fn bitmap_handle(bitmap: Option<HBITMAP>) -> HBITMAP {
    bitmap.unwrap_or(HBITMAP(std::ptr::null_mut()))
}

fn is_source_type(widget_type: DesktopWidgetType) -> bool {
    widget_type == DesktopWidgetType::FileCategories
        || widget_type == DesktopWidgetType::FolderMapping
}

/// Adapter item standing in for a hosted file source's label.
pub struct FileGroupEntryItem {
    child: *mut DesktopWidget,
    container: Option<ContainerPtr>,
    app: Option<WidgetAppPtr>,
    bounds: RECT,
}

impl FileGroupEntryItem {
    /// Creates the adapter over the hosted source widget's data.
    #[must_use]
    pub fn new(
        child: *mut DesktopWidget,
        container: Option<ContainerPtr>,
        app: Option<WidgetAppPtr>,
    ) -> Self {
        Self {
            child,
            container,
            app,
            bounds: RECT::default(),
        }
    }

    /// Legacy `GetChildWidgetId`.
    #[must_use]
    pub fn child_widget_id(&self) -> String {
        if self.child.is_null() {
            return String::new();
        }
        // SAFETY: the desktop model owns the widget data.
        unsafe { (*self.child).id.clone() }
    }
}

impl Item for FileGroupEntryItem {
    fn kind(&self) -> ItemKind {
        ItemKind::FileGroupEntry
    }

    fn title(&self) -> String {
        if self.child.is_null() {
            return String::new();
        }
        // SAFETY: the desktop model owns the widget data.
        unsafe { (*self.child).title.clone() }
    }

    fn path(&self) -> String {
        if self.child.is_null() {
            return String::new();
        }
        // SAFETY: the desktop model owns the widget data.
        unsafe { (*self.child).source_folder_path.clone() }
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
        if self.child.is_null() {
            return false;
        }
        // SAFETY: the desktop model owns the widget data.
        unsafe { (*self.child).selected }
    }

    fn set_selected(&mut self, selected: bool) {
        if !self.child.is_null() {
            // SAFETY: the desktop model owns the widget data.
            unsafe { (*self.child).selected = selected };
        }
    }

    fn container(&self) -> Option<ContainerPtr> {
        self.container
    }

    fn draw(&mut self, context: &ID2D1RenderTarget, rect: RECT, state: i32) {
        let Some(app) = self.app else {
            return;
        };
        if self.child.is_null() {
            return;
        }
        // SAFETY: the app owns the widgets for the session.
        let app = unsafe { &*app };
        // SAFETY: the desktop model owns the widget data.
        let child = unsafe { &*self.child };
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
            &child.title,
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

/// One wrapped hosted child widget.
pub enum HostedSource {
    Categories(FileCategories),
    Mapping(FolderMapping),
}

impl HostedSource {
    fn scrolling(&self) -> &ScrollingItemWidget {
        match self {
            Self::Categories(widget) => &widget.scrolling,
            Self::Mapping(widget) => &widget.scrolling,
        }
    }

    fn scrolling_mut(&mut self) -> &mut ScrollingItemWidget {
        match self {
            Self::Categories(widget) => &mut widget.scrolling,
            Self::Mapping(widget) => &mut widget.scrolling,
        }
    }

    pub fn data_ptr(&self) -> Option<*mut DesktopWidget> {
        self.scrolling().container.widget.data()
    }

    fn set_render_options(&mut self, options: Option<*const WidgetRenderOptions>) {
        self.scrolling_mut()
            .container
            .widget
            .set_render_options(options);
    }

    pub fn container_ptr(&mut self) -> ContainerPtr {
        match self {
            Self::Categories(widget) => {
                let container: &mut dyn Container = widget;
                container as *mut dyn Container
            }
            Self::Mapping(widget) => {
                let container: &mut dyn Container = widget;
                container as *mut dyn Container
            }
        }
    }

    fn draw_content(&self, context: &ID2D1DeviceContext, body: RECT) {
        match self {
            Self::Categories(widget) => widget.draw_content(context, body),
            Self::Mapping(widget) => widget.draw_content(context, body),
        }
    }

    fn build_slots(&mut self) -> Vec<Slot> {
        match self {
            Self::Categories(widget) => Container::build_slots(widget),
            Self::Mapping(widget) => Container::build_slots(widget),
        }
    }

    fn slot_count(&self) -> usize {
        match self {
            Self::Categories(widget) => widget.slot_count(),
            Self::Mapping(widget) => widget.visible_entry_indices().len(),
        }
    }

    fn item_height(&self) -> i32 {
        match self {
            Self::Categories(widget) => widget.item_height(),
            Self::Mapping(widget) => widget.item_height_value(),
        }
    }

    fn item_width(&self) -> i32 {
        match self {
            Self::Categories(widget) => widget.item_width(),
            Self::Mapping(widget) => widget.item_width_value(),
        }
    }

    fn total_content_height(&self) -> i32 {
        match self {
            Self::Categories(widget) => widget.total_content_height(),
            Self::Mapping(widget) => widget.total_content_height(),
        }
    }

    fn visible_content_height(&self) -> i32 {
        match self {
            Self::Categories(widget) => widget.visible_content_height(),
            Self::Mapping(widget) => widget.visible_content_height_value(),
        }
    }

    fn max_scroll_offset(&self) -> i32 {
        match self {
            Self::Categories(widget) => widget.max_scroll_offset(),
            Self::Mapping(widget) => widget.max_scroll_offset(),
        }
    }

    fn content_viewport_rect(&self) -> RECT {
        match self {
            Self::Categories(widget) => widget.content_viewport_rect(),
            Self::Mapping(widget) => widget.content_rect(),
        }
    }

    fn search_box_rect(&self) -> RECT {
        match self {
            Self::Categories(widget) => widget.search_box_rect(),
            Self::Mapping(widget) => widget.search_box_rect(),
        }
    }

    fn category_id_at_point(&self, pt: POINT) -> String {
        match self {
            Self::Categories(widget) => widget.category_id_at_point(pt),
            Self::Mapping(widget) => widget.category_id_at_point(pt),
        }
    }

    fn try_scroll_tabs(&mut self, pt: POINT, delta: i32) -> bool {
        match self {
            Self::Categories(widget) => widget.try_scroll_tabs(pt, delta),
            Self::Mapping(widget) => widget.try_scroll_tabs(pt, delta),
        }
    }

    fn hit_test_widget(&self, pt: POINT) -> WidgetHit {
        match self {
            Self::Categories(widget) => widget.file_hit_test_widget(pt),
            Self::Mapping(widget) => widget.folder_hit_test_widget(pt),
        }
    }

    fn hit_test_drag(&mut self, pt: POINT) -> (*mut Slot, HitRegion) {
        match self {
            Self::Categories(widget) => Container::hit_test_drag(widget, pt),
            Self::Mapping(widget) => Container::hit_test_drag(widget, pt),
        }
    }

    fn drag_hint(
        &self,
        slot: *mut Slot,
        region: HitRegion,
        source_items: &[*mut dyn Item],
        origin: Option<ContainerPtr>,
        mods: i32,
    ) -> String {
        match self {
            Self::Categories(widget) => {
                Container::drag_hint(widget, slot, region, source_items, origin, mods)
            }
            Self::Mapping(widget) => {
                Container::drag_hint(widget, slot, region, source_items, origin, mods)
            }
        }
    }

    fn draw_drop_preview(&self, context: &ID2D1DeviceContext, slot: *mut Slot, region: HitRegion) {
        match self {
            Self::Categories(widget) => Container::draw_drop_preview(widget, context, slot, region),
            Self::Mapping(widget) => Container::draw_drop_preview(widget, context, slot, region),
        }
    }

    fn drop_insert_index(&self, slot: *mut Slot, region: HitRegion) -> usize {
        match self {
            Self::Categories(widget) => {
                widget.drop_insert_index(if slot.is_null() { None } else { Some(slot) }, region)
            }
            Self::Mapping(widget) => {
                widget.drop_insert_index(if slot.is_null() { None } else { Some(slot) }, region)
            }
        }
    }

    fn apply_marquee_selection(&self, content_rect: RECT) {
        match self {
            Self::Categories(widget) => widget.apply_marquee_selection(content_rect),
            Self::Mapping(widget) => widget.apply_marquee_selection(content_rect),
        }
    }

    fn selected_items(&self) -> Vec<*mut dyn Item> {
        match self {
            Self::Categories(widget) => widget.selected_items(),
            Self::Mapping(widget) => widget.selected_items(),
        }
    }

    fn member_item(&self, index: usize) -> Option<ItemPtr> {
        match self {
            Self::Categories(widget) => widget.member_item(index),
            Self::Mapping(widget) => widget.member_item(index),
        }
    }

    fn visible_category_ids(&self) -> Option<Vec<String>> {
        match self {
            Self::Categories(widget) => Some(widget.cached_visible_category_ids()),
            Self::Mapping(widget) => Some(widget.visible_category_ids()),
        }
    }

    fn visible_item_keys(&self) -> Option<Vec<String>> {
        match self {
            Self::Categories(widget) => Some(widget.search_result_keys()),
            Self::Mapping(_) => None,
        }
    }

    fn visible_folder_indices(&self) -> Option<Vec<usize>> {
        match self {
            Self::Categories(_) => None,
            Self::Mapping(widget) => Some(widget.visible_entry_indices()),
        }
    }

    fn invalidate(&mut self) {
        match self {
            Self::Categories(widget) => widget.invalidate_category_cache(),
            Self::Mapping(widget) => widget.invalidate_filter_cache(),
        }
    }
}

/// Saved state restored when a hosted scope ends.
struct HostedSaved {
    grid_span: GridSpan,
    grid_cell: crate::types::GridCell,
    bounds: RECT,
    cell_scale: f32,
    list_mode: bool,
    date_headers: bool,
    show_categories: bool,
    show_search: bool,
    privacy: bool,
    scroll_offset: i32,
    search_text: String,
    search_cursor: usize,
    search_anchor: usize,
    search_composition: String,
    search_composition_cursor: usize,
    search_focused: bool,
}

/// Legacy `HostedFileSourceScope`: projects the group's data onto the hosted
/// child while it is alive and restores the child state on drop.
pub(crate) struct HostedFileSourceScope {
    group_data: *mut DesktopWidget,
    source_data: *mut DesktopWidget,
    source: *mut ScrollingItemWidget,
    saved: HostedSaved,
    search_text_changed: bool,
    active: bool,
}

impl Drop for HostedFileSourceScope {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        // SAFETY: both pointers live for the group/source lifetime.
        unsafe {
            (*self.group_data).scroll_offset = (*self.source_data).scroll_offset.max(0);
            (*self.source).clear_categorized_host_options();
            (*self.source).container.set_hosted_frame(None);
            (*self.source_data).grid_span = self.saved.grid_span;
            (*self.source_data).grid_cell = self.saved.grid_cell.clone();
            (*self.source_data).bounds = self.saved.bounds;
            (*self.source_data).cell_scale = self.saved.cell_scale;
            (*self.source_data).list_mode = self.saved.list_mode;
            (*self.source_data).date_headers = self.saved.date_headers;
            (*self.source_data).show_file_categories = self.saved.show_categories;
            (*self.source_data).show_search_box = self.saved.show_search;
            (*self.source_data).privacy_mode = self.saved.privacy;
            (*self.source_data).scroll_offset = self.saved.scroll_offset;
            if self.search_text_changed {
                (*self.source).set_search_text(&self.saved.search_text);
            }
            (*self.source).set_search_focused(self.saved.search_focused);
            (*self.source).set_search_editing_state(
                self.saved.search_cursor,
                self.saved.search_anchor,
                &self.saved.search_composition,
                self.saved.search_composition_cursor,
            );
        }
    }
}

/// One search hit that belongs to a hosted source.
#[derive(Debug, Clone)]
pub struct SearchResultRef {
    /// Source widget id.
    pub source_id: String,
    /// Whether the hit lives in a `FolderMapping`.
    pub folder_mapping: bool,
    /// Desktop layout key, valid when not a folder mapping.
    pub desktop_key: String,
    /// Folder entry index, valid when a folder mapping.
    pub folder_entry_index: usize,
}

struct ButtonRects {
    date: RECT,
    list: RECT,
    open: RECT,
}

/// File group: source-tab strip hosting file categories and folder mappings.
pub struct FileGroup {
    /// Shared scrolling widget state.
    pub scrolling: ScrollingItemWidget,
    #[allow(clippy::vec_box)]
    slot_item_cache: RefCell<Vec<Box<dyn Item>>>,
    #[allow(clippy::vec_box)]
    drag_source_cache: RefCell<Vec<Box<dyn Item>>>,
    visible_source_ids: RefCell<Vec<String>>,
    group_search_cache_valid: Cell<bool>,
    group_search_cache_query: RefCell<String>,
    group_search_results: RefCell<Vec<SearchResultRef>>,
    hosted_source_cache: RefCell<HashMap<String, Box<HostedSource>>>,
    #[allow(clippy::vec_box)]
    source_tab_item_cache: RefCell<Option<Box<FileGroupEntryItem>>>,
    #[allow(clippy::vec_box)]
    source_tab_drop_slot: RefCell<Option<Box<Slot>>>,
    #[allow(clippy::vec_box)]
    hosted_drop_item: RefCell<Option<Box<dyn Item>>>,
    #[allow(clippy::vec_box)]
    hosted_drop_slot: RefCell<Option<Box<Slot>>>,
    drop_preview_valid: Cell<bool>,
    drop_preview_source_tab: Cell<bool>,
    drop_preview_bounds: Cell<RECT>,
    drop_preview_index: Cell<usize>,
}

impl FileGroup {
    /// Creates a file group over the legacy data and app pointers.
    #[must_use]
    pub fn new(data: Option<*mut DesktopWidget>, app: Option<WidgetAppPtr>) -> Self {
        Self {
            scrolling: ScrollingItemWidget::new(data, app),
            slot_item_cache: RefCell::new(Vec::new()),
            drag_source_cache: RefCell::new(Vec::new()),
            visible_source_ids: RefCell::new(Vec::new()),
            group_search_cache_valid: Cell::new(false),
            group_search_cache_query: RefCell::new(String::new()),
            group_search_results: RefCell::new(Vec::new()),
            hosted_source_cache: RefCell::new(HashMap::new()),
            source_tab_item_cache: RefCell::new(None),
            source_tab_drop_slot: RefCell::new(None),
            hosted_drop_item: RefCell::new(None),
            hosted_drop_slot: RefCell::new(None),
            drop_preview_valid: Cell::new(false),
            drop_preview_source_tab: Cell::new(false),
            drop_preview_bounds: Cell::new(RECT::default()),
            drop_preview_index: Cell::new(0),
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

    fn app_ptr(&self) -> Option<WidgetAppPtr> {
        self.widget().app()
    }

    fn preview_scene(&self) -> Option<*mut WidgetPreviewScene> {
        self.widget().preview_scene()
    }

    fn self_ptr(&self) -> ContainerPtr {
        let this: *const FileGroup = self;
        this as *mut FileGroup as ContainerPtr
    }

    fn pages(&self) -> Vec<GridPage> {
        self.app()
            .map_or_else(Vec::new, WidgetApp::desktop_grid_pages)
    }

    fn find_source_widget(&self, id: &str) -> Option<*mut DesktopWidget> {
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

    pub fn get_source_container_by_id(&self, child_id: &str) -> Option<*mut HostedSource> {
        if child_id.is_empty() || self.app().is_none() {
            return None;
        }
        let child = self.find_source_widget(child_id)?;
        // SAFETY: the desktop model owns the widget data.
        if !is_source_type(unsafe { (*child).widget_type }) {
            return None;
        }
        let render_options = self.widget().render_options();
        let mut cache = self.hosted_source_cache.borrow_mut();
        if let Some(existing) = cache.get(child_id) {
            if existing.data_ptr() == Some(child) {
                let source = &**existing as *const HostedSource as *mut HostedSource;
                drop(cache);
                // SAFETY: the boxed source lives in the cache.
                unsafe { (*source).set_render_options(render_options) };
                return Some(source);
            }
        }
        let app = self.app_ptr();
        let mut source = if (unsafe { (*child).widget_type }) == DesktopWidgetType::FileCategories {
            HostedSource::Categories(FileCategories::new(Some(child), app))
        } else {
            HostedSource::Mapping(FolderMapping::new(Some(child), app))
        };
        source.set_render_options(render_options);
        cache.insert(child_id.to_owned(), Box::new(source));
        let stored = cache.get(child_id).expect("just inserted");
        Some(&**stored as *const HostedSource as *mut HostedSource)
    }

    /// Legacy `GetActiveSourceContainer`.
    #[must_use]
    pub fn get_active_source_container(&self) -> Option<*mut HostedSource> {
        self.get_source_container_by_id(&self.active_source_id())
    }

    /// Desktop widget data of the active hosted source.
    #[must_use]
    pub fn active_source_data_ptr(&self) -> Option<*mut DesktopWidget> {
        let source = self.get_active_source_container()?;
        // SAFETY: the hosted source lives in the cache.
        unsafe { (*source).data_ptr() }
    }

    /// Desktop widget data owned by this group.
    #[must_use]
    pub fn widget_data_ptr(&self) -> Option<*mut DesktopWidget> {
        self.widget().data()
    }

    fn create_hosted_scope(
        &self,
        source: *mut ScrollingItemWidget,
    ) -> Option<HostedFileSourceScope> {
        let group_data = self.widget().data()?;
        // SAFETY: the source belongs to the app-owned hosted widget.
        let source_data = unsafe { (*source).container.widget.data() }?;
        // SAFETY: both data blocks stay alive while the scope is held.
        let group = unsafe { &*group_data };
        let child = unsafe { &mut *source_data };

        let saved = HostedSaved {
            grid_span: child.grid_span,
            grid_cell: child.grid_cell.clone(),
            bounds: child.bounds,
            cell_scale: child.cell_scale,
            list_mode: child.list_mode,
            date_headers: child.date_headers,
            show_categories: child.show_file_categories,
            show_search: child.show_search_box,
            privacy: child.privacy_mode,
            scroll_offset: child.scroll_offset,
            search_text: unsafe { (*source).search_text() },
            search_cursor: unsafe { (*source).search_cursor_position() },
            search_anchor: unsafe { (*source).search_selection_anchor() },
            search_composition: unsafe { (*source).search_composition_text() },
            search_composition_cursor: unsafe { (*source).search_composition_cursor() },
            search_focused: unsafe { (*source).is_search_focused() },
        };

        child.grid_span = group.grid_span;
        child.grid_cell = group.grid_cell.clone();
        child.bounds = group.bounds;
        child.cell_scale = group.cell_scale;
        child.list_mode = group.list_mode;
        child.date_headers = group.date_headers;
        child.show_file_categories = group.show_file_categories;
        child.show_search_box = group.show_search_box;
        child.privacy_mode = group.privacy_mode;
        child.scroll_offset = group.scroll_offset;

        let group_search = self.scrolling.search_text();
        let mut changed = false;
        // SAFETY: the source pointer is valid for the whole scope.
        unsafe {
            if saved.search_text != group_search {
                (*source).set_search_text(&group_search);
                changed = true;
            }
            (*source).set_search_focused(self.scrolling.is_search_focused());
            (*source).set_search_editing_state(
                self.scrolling.search_cursor_position(),
                self.scrolling.search_selection_anchor(),
                &self.scrolling.search_composition_text(),
                self.scrolling.search_composition_cursor(),
            );
        }

        let frame = self.scrolling.container.frame_rect();
        // SAFETY: the source pointer is valid for the whole scope.
        unsafe { (*source).container.set_hosted_frame(Some(frame)) };
        let searching = group.show_search_box && !group_search.is_empty();
        // SAFETY: the source pointer is valid for the whole scope.
        unsafe {
            (*source).set_categorized_host_options(
                1,
                true,
                group.show_search_box,
                true,
                should_show_inner_category_tabs(
                    group.show_file_categories,
                    group.show_search_box,
                    !searching,
                ),
                true,
            );
        }
        Some(HostedFileSourceScope {
            group_data,
            source_data,
            source,
            saved,
            search_text_changed: changed,
            active: true,
        })
    }

    /// Projects the active hosted source and returns its drop target.
    ///
    /// The scope stays alive in the caller until the drop preview has been
    /// built, mirroring the legacy `HostedFileSourceScope` lifetime.
    pub(crate) fn create_hosted_scope_with_target(
        &self,
    ) -> Option<(HostedFileSourceScope, ContainerPtr)> {
        let source = self.get_active_source_container()?;
        // SAFETY: the hosted source lives in the cache until the scope ends.
        let scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let scope = self.create_hosted_scope(scrolling)?;
        // SAFETY: the hosted source lives in the cache until the scope ends.
        let target = unsafe { (*source).container_ptr() };
        Some((scope, target))
    }

    /// Legacy `GetVisibleSourceIds`.
    #[must_use]
    pub fn visible_source_ids(&self) -> Vec<String> {
        let mut visible = self.visible_source_ids.borrow_mut();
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
                    if is_source_type(child.widget_type) {
                        visible.push(id.clone());
                    }
                }
                continue;
            }
            if let Some(child) = self.app().and_then(|app| app.widget_ptr_by_id(id)) {
                // SAFETY: the desktop model owns the widget data.
                if is_source_type(unsafe { (*child).widget_type }) {
                    visible.push(id.clone());
                }
            }
        }
        visible.clone()
    }

    /// Legacy `GetActiveSourceId`.
    #[must_use]
    pub fn active_source_id(&self) -> String {
        let Some(data) = self.data() else {
            return String::new();
        };
        resolve_active_item(&self.visible_source_ids(), &data.active_category_id)
    }

    /// Legacy `GetActiveSourceId` alias used by the app.
    #[must_use]
    pub fn get_active_source_id(&self) -> String {
        self.active_source_id()
    }

    /// Legacy `IsGroupSearchActive`.
    #[must_use]
    pub fn is_group_search_active(&self) -> bool {
        self.data().is_some_and(|data| data.show_search_box)
            && !self.scrolling.search_text().is_empty()
    }

    /// Legacy `GetGroupSearchResults`.
    #[must_use]
    pub fn group_search_results(&self) -> Vec<SearchResultRef> {
        let query = if self.is_group_search_active() {
            self.scrolling.search_text()
        } else {
            String::new()
        };
        if self.group_search_cache_valid.get() && *self.group_search_cache_query.borrow() == query {
            return self.group_search_results.borrow().clone();
        }
        self.group_search_results.borrow_mut().clear();
        *self.group_search_cache_query.borrow_mut() = query.clone();
        self.group_search_cache_valid.set(true);
        if query.is_empty() || self.app().is_none() {
            return Vec::new();
        }

        let mut desktop_keys: HashSet<String> = HashSet::new();
        let mut results = Vec::new();
        for source_id in self.visible_source_ids() {
            let Some(child) = self.find_source_widget(&source_id) else {
                continue;
            };
            // SAFETY: the desktop model owns the widget data.
            let child = unsafe { &*child };
            if child.widget_type == DesktopWidgetType::FileCategories {
                for key in &child.item_keys {
                    let Some(app) = self.app() else {
                        continue;
                    };
                    let Some(item_index) = app.find_item_index_by_key(key) else {
                        continue;
                    };
                    let Some(item_ptr) = app.desktop_item_ptr(item_index) else {
                        continue;
                    };
                    // SAFETY: the desktop model owns the item.
                    let item = unsafe { &*item_ptr };
                    if !crate::search_match::name_matches_query(&item.name, &query) {
                        continue;
                    }
                    let normalized = to_upper_invariant(&item.layout_key);
                    if !desktop_keys.insert(normalized) {
                        continue;
                    }
                    results.push(SearchResultRef {
                        source_id: source_id.clone(),
                        folder_mapping: false,
                        desktop_key: item.layout_key.clone(),
                        folder_entry_index: 0,
                    });
                }
            } else if child.widget_type == DesktopWidgetType::FolderMapping {
                for (index, entry) in child.folder_entries.iter().enumerate() {
                    if !crate::search_match::name_matches_query(&entry.name, &query) {
                        continue;
                    }
                    results.push(SearchResultRef {
                        source_id: source_id.clone(),
                        folder_mapping: true,
                        desktop_key: String::new(),
                        folder_entry_index: index,
                    });
                }
            }
        }
        *self.group_search_results.borrow_mut() = results.clone();
        results
    }

    fn create_group_search_item(&self, index: usize, drag_cache: bool) -> Option<ItemPtr> {
        let results = self.group_search_results();
        let result = results.get(index)?.clone();
        let app = self.app()?;
        let app_host = app.item_render_host_ptr();
        let item: Box<dyn Item> = if !result.folder_mapping {
            let desktop_index = app.find_item_index_by_key(&result.desktop_key)?;
            let item_ptr = app.desktop_item_ptr(desktop_index)?;
            Box::new(DesktopIcon::new(
                item_ptr,
                Some(self.self_ptr()),
                Some(app_host),
            ))
        } else {
            let source = self.find_source_widget(&result.source_id)?;
            // SAFETY: the desktop model owns the widget data.
            let child = unsafe { &mut *source };
            if result.folder_entry_index >= child.folder_entries.len() {
                return None;
            }
            // SAFETY: the index is within the folder entry vector above.
            let entry_ptr = unsafe {
                child
                    .folder_entries
                    .as_mut_ptr()
                    .add(result.folder_entry_index)
            };
            Box::new(FolderEntryIcon::new(
                entry_ptr,
                Some(self.self_ptr()),
                Some(app_host),
            ))
        };
        let mut item = item;
        let raw = &mut *item as *mut dyn Item;
        if drag_cache {
            self.drag_source_cache.borrow_mut().push(item);
        } else {
            self.slot_item_cache.borrow_mut().push(item);
        }
        Some(raw)
    }

    /// Legacy `GetSourceContainerForItem`.
    ///
    /// The item pointer is owned by the group's item caches; no ownership
    /// transfer happens here.
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    #[must_use]
    pub fn source_container_for_item(&self, item: *mut dyn Item) -> Option<*mut HostedSource> {
        if item.is_null() {
            return self.get_active_source_container();
        }
        if !self.is_group_search_active() {
            return self.get_active_source_container();
        }
        let results = self.group_search_results();
        // SAFETY: the item pointer comes from this group's caches.
        let kind = unsafe { (*item).kind() };
        if kind == ItemKind::DesktopIcon {
            let icon = item as *mut DesktopIcon;
            // SAFETY: kind checked above.
            let desktop_item = unsafe { (*icon).desktop_item() };
            if desktop_item.is_null() {
                return None;
            }
            // SAFETY: the desktop model owns the item.
            let key = to_upper_invariant(unsafe { &*desktop_item }.layout_key.as_str());
            for result in &results {
                if !result.folder_mapping && to_upper_invariant(&result.desktop_key) == key {
                    return self.get_source_container_by_id(&result.source_id);
                }
            }
        } else if kind == ItemKind::FolderEntryIcon {
            let icon = item as *mut FolderEntryIcon;
            // SAFETY: kind checked above.
            let entry = unsafe { (*icon).folder_entry() };
            if entry.is_null() {
                return self.get_active_source_container();
            }
            for result in &results {
                if !result.folder_mapping {
                    continue;
                }
                let Some(source) = self.find_source_widget(&result.source_id) else {
                    continue;
                };
                // SAFETY: the desktop model owns the widget data.
                let child = unsafe { &mut *source };
                if result.folder_entry_index >= child.folder_entries.len() {
                    continue;
                }
                let candidate =
                    unsafe { child.folder_entries.as_ptr().add(result.folder_entry_index) };
                if candidate == entry {
                    return self.get_source_container_by_id(&result.source_id);
                }
            }
        }
        self.get_active_source_container()
    }

    /// Legacy `InvalidateHostedView`.
    pub fn invalidate_hosted_view(&mut self) {
        self.visible_source_ids.borrow_mut().clear();
        self.group_search_cache_valid.set(false);
        self.group_search_results.borrow_mut().clear();
        self.drop_preview_valid.set(false);
        self.drop_preview_source_tab.set(false);
        self.scrolling.container.invalidate_slots();
        for source in self.hosted_source_cache.borrow_mut().values_mut() {
            source.invalidate();
        }
    }

    /// Legacy `GetSearchBoxRect`.
    #[must_use]
    pub fn search_box_rect(&self) -> RECT {
        self.scrolling
            .categorized_search_box_rect(self.data().is_some_and(|data| data.show_search_box))
    }

    /// Legacy `FileGroupSourceTabsRect`.
    #[must_use]
    pub fn source_tabs_rect(&self) -> RECT {
        let data = self.data();
        let show = should_show_file_group_source_tabs(
            data.is_some_and(|data| data.show_search_box),
            self.scrolling.search_text().is_empty(),
        ) && !self.visible_source_ids().is_empty();
        self.scrolling
            .categorized_tabs_rect(show, self.search_box_rect())
    }

    /// Legacy `SourceIdAtPoint`.
    #[must_use]
    pub fn source_id_at_point(&self, pt: POINT) -> String {
        let sources = self.visible_source_ids();
        self.source_tab_index_at_point(pt)
            .and_then(|index| sources.get(index).cloned())
            .unwrap_or_default()
    }

    /// Legacy `CategoryIdAtPoint`.
    #[must_use]
    pub fn group_category_id_at_point(&self, pt: POINT) -> String {
        let Some(source) = self.get_active_source_container() else {
            return String::new();
        };
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
            return String::new();
        };
        // SAFETY: the hosted source is still alive.
        unsafe { (*source).category_id_at_point(pt) }
    }

    /// Legacy `GetSourceTabRectById`.
    #[must_use]
    pub fn source_tab_rect_by_id(&self, child_id: &str) -> RECT {
        let sources = self.visible_source_ids();
        sources
            .iter()
            .position(|id| id == child_id)
            .map_or_else(RECT::default, |index| self.source_tab_rect(index))
    }

    /// Legacy `EnsureSourceTabVisible`.
    pub fn ensure_source_tab_visible(&mut self, tab_index: usize) {
        let Some(data_ptr) = self.widget().data() else {
            return;
        };
        let tabs = self.source_tabs_rect();
        let sources = self.visible_source_ids();
        if is_rect_empty_rect(&tabs) || tab_index >= sources.len() {
            return;
        }
        let widths = self.source_tab_widths(tabs.right - tabs.left);
        // SAFETY: the desktop model owns the widget data.
        let data = unsafe { &mut *data_ptr };
        let mut raw_left = tabs.left;
        for width in widths.iter().take(tab_index) {
            raw_left += *width;
        }
        let raw_right = raw_left + widths.get(tab_index).copied().unwrap_or(0);
        let viewport = tabs.right - tabs.left;
        if raw_left - data.tab_scroll_offset < tabs.left {
            data.tab_scroll_offset = (raw_left - tabs.left).max(0);
        } else if raw_right - data.tab_scroll_offset > tabs.right {
            data.tab_scroll_offset = (raw_right - tabs.right).max(0);
        }
        data.tab_scroll_offset =
            clamp_independent_tab_scroll(data.tab_scroll_offset, widths.iter().sum(), viewport);
    }

    /// Legacy `GetSourceTabItemAtPoint`.
    #[must_use]
    pub fn source_tab_item_at_point(&self, pt: POINT) -> Option<*mut FileGroupEntryItem> {
        let tab_index = self.source_tab_index_at_point(pt)?;
        let sources = self.visible_source_ids();
        if self.app().is_none() || tab_index >= sources.len() {
            return None;
        }
        let child = self.find_source_widget(&sources[tab_index])?;
        let mut cache = self.source_tab_item_cache.borrow_mut();
        *cache = Some(Box::new(FileGroupEntryItem::new(
            child,
            Some(self.self_ptr()),
            self.app_ptr(),
        )));
        let item = cache.as_mut().expect("just stored");
        item.set_bounds(self.source_tab_rect(tab_index));
        Some(&mut **item as *mut FileGroupEntryItem)
    }

    fn source_tab_text(&self, tab_index: usize) -> String {
        let sources = self.visible_source_ids();
        if self.app().is_none() || tab_index >= sources.len() {
            return String::new();
        }
        let Some(child) = self.find_source_widget(&sources[tab_index]) else {
            return String::new();
        };
        // SAFETY: the desktop model owns the widget data.
        let child = unsafe { &*child };
        let count = if child.widget_type == DesktopWidgetType::FolderMapping {
            child.folder_entries.len()
        } else {
            child.item_keys.len()
        };
        format!("{} {}", child.title, count)
    }

    fn source_tab_widths(&self, available_width: i32) -> Vec<i32> {
        let sources = self.visible_source_ids();
        let mut labels = Vec::with_capacity(sources.len());
        for index in 0..sources.len() {
            labels.push(self.source_tab_text(index));
        }
        self.scrolling
            .build_categorized_tab_widths(&labels, available_width)
    }

    fn source_tab_rect(&self, tab_index: usize) -> RECT {
        let Some(data_ptr) = self.widget().data() else {
            return RECT::default();
        };
        let sources = self.visible_source_ids();
        if tab_index >= sources.len() {
            return RECT::default();
        }
        let tabs = self.source_tabs_rect();
        if is_rect_empty_rect(&tabs) {
            return RECT::default();
        }
        let widths = self.source_tab_widths(tabs.right - tabs.left);
        if tab_index >= widths.len() {
            return RECT::default();
        }
        // SAFETY: the desktop model owns the widget data.
        unsafe {
            (*data_ptr).tab_scroll_offset = clamp_independent_tab_scroll(
                (*data_ptr).tab_scroll_offset,
                widths.iter().sum(),
                tabs.right - tabs.left,
            );
        }
        // SAFETY: the desktop model owns the widget data.
        let scroll = unsafe { (*data_ptr).tab_scroll_offset };
        let mut left = tabs.left - scroll;
        for width in widths.iter().take(tab_index) {
            left += *width;
        }
        let mut result = make_rect(left, tabs.top, left + widths[tab_index], tabs.bottom);
        inflate(&mut result, -self.widget().cu(2.0), -self.widget().cu(2.0));
        clip_to_viewport(
            &RuleRect::new(result.left, result.top, result.right, result.bottom),
            &RuleRect::new(tabs.left, tabs.top, tabs.right, tabs.bottom),
        )
        .map_or_else(RECT::default, |clipped| {
            make_rect(clipped.left, clipped.top, clipped.right, clipped.bottom)
        })
    }

    fn source_tab_index_at_point(&self, pt: POINT) -> Option<usize> {
        let sources = self.visible_source_ids();
        for index in 0..sources.len() {
            let rect = self.source_tab_rect(index);
            if !is_rect_empty_rect(&rect) && pt_in_rect(&rect, pt) {
                return Some(index);
            }
        }
        None
    }

    fn button_rects(&self, include_open: bool) -> ButtonRects {
        let handle = self.scrolling.container.move_handle_rect();
        let scale = self.widget().bar_scale();
        let size = self.widget().cu(14.0 * scale);
        let gap = self.widget().cu(4.0 * scale);
        let between = self.widget().cu(7.0 * scale);
        let resize_reserve = self.widget().cu(20.0 * scale);
        let height = handle.bottom - handle.top;
        let mut right = handle.right - resize_reserve - gap;
        let mut result = ButtonRects {
            date: RECT::default(),
            list: RECT::default(),
            open: RECT::default(),
        };
        if include_open {
            result.open = make_rect(
                right - size,
                handle.top + (height - size) / 2,
                right,
                handle.top + (height + size) / 2,
            );
            right = result.open.left - between;
        }
        result.list = make_rect(
            right - size,
            handle.top + (height - size) / 2,
            right,
            handle.top + (height + size) / 2,
        );
        right = result.list.left - between;
        result.date = make_rect(
            right - size,
            handle.top + (height - size) / 2,
            right,
            handle.top + (height + size) / 2,
        );
        result
    }

    fn compact_grid_metrics(&self) -> Option<(i32, i32)> {
        let data = self.data()?;
        let app = self.app()?;
        super::widget_base::widget_compact_grid_metrics(app, data)
    }

    fn search_cell_height(&self) -> i32 {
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

    /// Vertical gap between grid rows of the group search results.
    fn search_row_gap_y(&self) -> i32 {
        self.compact_grid_metrics().map_or(0, |(_, gap)| gap)
    }

    fn search_content_height(&self, count: usize) -> i32 {
        let Some(data) = self.data() else {
            return 0;
        };
        if data.list_mode {
            return count as i32 * self.widget().cu(38.0);
        }
        let columns = data.grid_span.columns.max(1);
        let rows = count.div_ceil(columns as usize) as i32;
        if rows <= 0 {
            return 0;
        }
        rows * self.search_cell_height() + (rows - 1) * self.search_row_gap_y()
    }

    fn search_item_rect(&self, index: usize) -> RECT {
        let Some(data) = self.data() else {
            return RECT::default();
        };
        let content = self.content_viewport_rect();
        let scroll = self.scrolling.scroll_offset(self.max_scroll_offset());
        if data.list_mode {
            let height = self.widget().cu(38.0);
            let mut result = make_rect(
                content.left,
                content.top + index as i32 * height - scroll,
                content.right,
                content.top + (index as i32 + 1) * height - scroll,
            );
            inflate(&mut result, -self.widget().cu(4.0), -self.widget().cu(2.0));
            return result;
        }
        let columns = data.grid_span.columns.max(1);
        let column = (index as i32) % columns;
        let row = (index as i32) / columns;
        let width = ((content.right - content.left) / columns).max(1);
        let height = self.search_cell_height();
        let row_step = height + self.search_row_gap_y();
        make_rect(
            content.left + column * width,
            content.top + row * row_step - scroll,
            if column + 1 == columns {
                content.right
            } else {
                content.left + (column + 1) * width
            },
            content.top + row * row_step + height - scroll,
        )
    }

    /// Legacy `GetContentViewportRect`.
    #[must_use]
    pub fn content_viewport_rect(&self) -> RECT {
        if self.is_group_search_active() {
            let mut body = self.scrolling.container.body_rect();
            inflate(&mut body, -self.widget().cu(4.0), -self.widget().cu(8.0));
            let search = self.search_box_rect();
            if !is_rect_empty_rect(&search) {
                body.top = body.bottom.min(search.bottom + self.widget().cu(4.0));
            }
            return body;
        }
        let Some(source) = self.get_active_source_container() else {
            let mut body = self.scrolling.container.body_rect();
            inflate(&mut body, -self.widget().cu(4.0), -self.widget().cu(8.0));
            let search = self.search_box_rect();
            if !is_rect_empty_rect(&search) {
                body.top = body.bottom.min(search.bottom + self.widget().cu(4.0));
            }
            let tabs = self.source_tabs_rect();
            if !is_rect_empty_rect(&tabs) {
                body.top = body.bottom.min(tabs.bottom + self.widget().cu(8.0));
            }
            return body;
        };
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
            return RECT::default();
        };
        // SAFETY: the hosted source is still alive.
        unsafe { (*source).content_viewport_rect() }
    }

    /// Legacy `ApplyMarqueeSelection`.
    pub fn apply_marquee_selection(&self, content_rect: RECT) {
        let Some(app) = self.app() else {
            return;
        };
        if self.is_group_search_active() {
            let results = self.group_search_results();
            for result in &results {
                if !result.folder_mapping {
                    if let Some(index) = app.find_item_index_by_key(&result.desktop_key) {
                        if let Some(item_ptr) = app.desktop_item_ptr(index) {
                            // SAFETY: the desktop model owns the item.
                            unsafe { (*item_ptr).selected = false };
                        }
                    }
                } else if let Some(source) = self.find_source_widget(&result.source_id) {
                    // SAFETY: the desktop model owns the widget data.
                    let child = unsafe { &mut *source };
                    if result.folder_entry_index < child.folder_entries.len() {
                        child.folder_entries[result.folder_entry_index].selected = false;
                    }
                }
            }
            let scroll = self.scrolling.scroll_offset(self.max_scroll_offset());
            for (index, _) in results.iter().enumerate() {
                let mut item_rect = self.search_item_rect(index);
                item_rect.top += scroll;
                item_rect.bottom += scroll;
                if !crate::utils::rects_intersect(&item_rect, &content_rect) {
                    continue;
                }
                if let Some(item) = self.create_group_search_item(index, true) {
                    // SAFETY: the item comes from the group's caches.
                    unsafe { (*item).set_selected(true) };
                }
            }
            return;
        }
        let Some(source) = self.get_active_source_container() else {
            return;
        };
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
            return;
        };
        // SAFETY: the hosted source is still alive.
        unsafe { (*source).apply_marquee_selection(content_rect) };
    }

    /// Legacy `TryScrollTabs`.
    pub fn try_scroll_tabs(&mut self, pt: POINT, delta: i32) -> bool {
        let Some(data_ptr) = self.widget().data() else {
            return false;
        };
        if self.app().is_none() {
            return false;
        }
        let source_tabs = self.source_tabs_rect();
        if !is_rect_empty_rect(&source_tabs) && pt_in_rect(&source_tabs, pt) {
            let widths = self.source_tab_widths(source_tabs.right - source_tabs.left);
            let max_scroll =
                (widths.iter().sum::<i32>() - (source_tabs.right - source_tabs.left)).max(0);
            if max_scroll <= 0 {
                return false;
            }
            // SAFETY: the desktop model owns the widget data.
            let old = unsafe { (*data_ptr).tab_scroll_offset };
            let next = clamp_independent_tab_scroll(
                old - delta / 2,
                widths.iter().sum(),
                source_tabs.right - source_tabs.left,
            );
            // SAFETY: the desktop model owns the widget data.
            unsafe { (*data_ptr).tab_scroll_offset = next };
            if old != next {
                self.invalidate_hosted_view();
                if let Some(app) = self.app() {
                    app.invalidate_window();
                }
                return true;
            }
            return false;
        }
        let Some(source) = self.get_active_source_container() else {
            return false;
        };
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
            return false;
        };
        // SAFETY: the hosted source is still alive.
        unsafe { (*source).try_scroll_tabs(pt, delta) }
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
        if !self.source_id_at_point(pt).is_empty() {
            return WidgetHit::SourceTab;
        }
        if let Some(source) = self.get_active_source_container() {
            // SAFETY: the boxed hosted source lives in the cache.
            let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
            let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
                return base;
            };
            // SAFETY: the hosted source is still alive.
            let child_hit = unsafe { (*source).hit_test_widget(pt) };
            if matches!(
                child_hit,
                WidgetHit::CategoryTab
                    | WidgetHit::DateHeaderToggleBtn
                    | WidgetHit::ListToggleBtn
                    | WidgetHit::OpenFolderBtn
            ) {
                return child_hit;
            }
        }
        base
    }

    fn store_hosted_drop_slot(
        &mut self,
        bounds: RECT,
        index: usize,
        mut item: Option<Box<dyn Item>>,
    ) -> *mut Slot {
        let raw: Option<*mut dyn Item> = item.as_mut().map(|entry| {
            let entry_item: &mut dyn Item = &mut **entry;
            entry_item.set_bounds(bounds);
            std::ptr::from_mut(entry_item)
        });
        *self.hosted_drop_item.borrow_mut() = item;
        let mut slot = Box::new(Slot::new(Some(self.self_ptr()), bounds, index));
        slot.set_item(raw);
        *self.hosted_drop_slot.borrow_mut() = Some(slot);
        let mut holder = self.hosted_drop_slot.borrow_mut();
        holder
            .as_mut()
            .map_or(std::ptr::null_mut(), |slot| &mut **slot as *mut Slot)
    }

    /// Legacy `HitTestDrag`.
    pub fn group_hit_test_drag(&mut self, pt: POINT) -> (*mut Slot, HitRegion) {
        self.drop_preview_valid.set(false);
        self.drop_preview_source_tab.set(false);
        let frame = self.scrolling.container.frame_rect();
        if !pt_in_rect(&frame, pt) {
            return (std::ptr::null_mut(), HitRegion::None);
        }
        if let Some(index) = self.source_tab_index_at_point(pt) {
            let tab = self.source_tab_rect(index);
            let mut cached = self.source_tab_drop_slot.borrow_mut();
            *cached = Some(Box::new(Slot::new(Some(self.self_ptr()), tab, index)));
            let slot = cached.as_mut().expect("just stored");
            self.drop_preview_bounds.set(tab);
            self.drop_preview_index.set(index);
            self.drop_preview_valid.set(true);
            self.drop_preview_source_tab.set(true);
            let region = if pt.x < tab.left + (tab.right - tab.left) / 2 {
                HitRegion::SortBefore
            } else {
                HitRegion::SortAfter
            };
            return (&mut **slot as *mut Slot, region);
        }
        if self
            .app()
            .is_some_and(WidgetApp::drag_session_source_uses_file_group_insertion)
        {
            return (std::ptr::null_mut(), HitRegion::Empty);
        }
        if self.is_group_search_active() {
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
            let Some(base_index) = base_index else {
                return (std::ptr::null_mut(), base_region);
            };
            let (bounds, index) = {
                let slots = self.slots();
                // SAFETY: `base_index` is within the built slot list.
                let slot = unsafe { &*slots.as_ptr().add(base_index) };
                (slot.bounds(), slot.index())
            };
            let item = {
                let slots = self.slots();
                // SAFETY: `base_index` is within the built slot list.
                unsafe { (&*slots.as_ptr().add(base_index)).item() }
            };
            let app_host = self.app().map(|app| app.item_render_host_ptr());
            let drop_item =
                item.and_then(|item| clone_hosted_item(item, self.self_ptr(), app_host));
            self.drop_preview_bounds.set(bounds);
            self.drop_preview_index.set(index);
            self.drop_preview_valid.set(true);
            let slot = self.store_hosted_drop_slot(bounds, index, drop_item);
            return (slot, base_region);
        }

        let Some(source) = self.get_active_source_container() else {
            return (std::ptr::null_mut(), HitRegion::Empty);
        };
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let scope = self.create_hosted_scope(source_scrolling);
        if scope.is_none() {
            return (std::ptr::null_mut(), HitRegion::Empty);
        }
        // SAFETY: the hosted source is alive for the scope below.
        let (source_slot, result) = unsafe { (*source).hit_test_drag(pt) };
        drop(scope);
        if source_slot.is_null() {
            return (std::ptr::null_mut(), result);
        }
        // SAFETY: the caller hands us a slot from the hosted source.
        let (bounds, index) = unsafe { ((*source_slot).bounds(), (*source_slot).index()) };
        let item = unsafe { (*source_slot).item() };
        let app_host = self.app().map(|app| app.item_render_host_ptr());
        let drop_item = item.and_then(|item| clone_hosted_item(item, self.self_ptr(), app_host));
        self.drop_preview_bounds.set(bounds);
        self.drop_preview_index.set(index);
        self.drop_preview_valid.set(true);
        let slot = self.store_hosted_drop_slot(bounds, index, drop_item);
        (slot, result)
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
        if app.drag_session_source_uses_file_group_insertion() {
            if self.drop_preview_source_tab.get()
                && self.drop_preview_valid.get()
                && matches!(region, HitRegion::SortBefore | HitRegion::SortAfter)
            {
                let bounds = self.drop_preview_bounds.get();
                let width = self.widget().cu(3.0) as f32;
                let x = (if region == HitRegion::SortBefore {
                    bounds.left
                } else {
                    bounds.right
                } as f32)
                    - width / 2.0;
                if let Some(brush) = app.solid_brush(&target, color(0.39, 0.66, 1.0, 0.92)) {
                    let rect = D2D_RECT_F {
                        left: x,
                        top: (bounds.top + self.widget().cu(2.0)) as f32,
                        right: x + width,
                        bottom: (bounds.bottom - self.widget().cu(2.0)) as f32,
                    };
                    // SAFETY: plain D2D drawing.
                    unsafe { target.FillRectangle(&rect, &brush) };
                }
                return;
            }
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
        if self.drop_preview_valid.get() {
            let bounds = self.drop_preview_bounds.get();
            let index = self.drop_preview_index.get();
            let stable = Slot::new(Some(self.self_ptr()), bounds, index);
            let item_pad = if self.scrolling.single_column() {
                self.widget().cu(2.0) as f32
            } else {
                0.0
            };
            stable.draw_drop_indicator(context, region, item_pad);
            return;
        }
        let _ = slot;
    }

    /// Legacy `GetDragHint`.
    #[must_use]
    pub fn group_drag_hint(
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
        let all_sources = source_items
            .iter()
            .all(|item| (unsafe { (*(*item)).kind() }) == ItemKind::FileGroupEntry);
        if all_sources {
            return if origin == Some(self.self_ptr()) {
                l10n::tr("widget.file_group.reorder_hint")
            } else {
                l10n::tr("widget.file_group.add_hint")
            };
        }
        let Some(source) = self.get_active_source_container() else {
            return self.scrolling.container.drag_hint(
                self.self_ptr(),
                if slot.is_null() { None } else { Some(slot) },
                region,
                source_items,
                origin,
                mods,
            );
        };
        let Some(app) = self.app() else {
            return String::new();
        };
        let data = self.data();
        if data.is_some_and(|data| data.date_headers)
            && app.drag_session_origin_matches(
                // SAFETY: the hosted source lives in the cache.
                unsafe { (*source).container_ptr() },
            )
            && app.drag_session_action_is_move()
        {
            return l10n::tr("widget.desktop.sort_after_date");
        }
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
            return String::new();
        };
        // SAFETY: the hosted source is still alive.
        unsafe { (*source).drag_hint(slot, region, source_items, origin, mods) }
    }

    /// Legacy `OnItemsDropped`.
    pub fn handle_items_dropped(
        &mut self,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        target_slot: *mut Slot,
        region: HitRegion,
        mods: i32,
    ) {
        if self.app().is_none() || self.data().is_none() || source_items.is_empty() {
            return;
        }
        let all_folder_mappings = source_items.iter().all(|item| {
            if item.is_null() {
                return false;
            }
            // SAFETY: the item comes from the drag pipeline.
            let kind = unsafe { (*(*item)).kind() };
            let child_id = match kind {
                ItemKind::DockEntry => {
                    // SAFETY: kind check guarantees the dock adapter item.
                    let dock_item = unsafe { &*(*item as *const DockEntryItem) };
                    if dock_item.entry_type() != DockEntryType::FolderMapping {
                        return false;
                    }
                    dock_item.reference()
                }
                ItemKind::FileGroupEntry => {
                    // SAFETY: kind check guarantees the group adapter item.
                    let entry = unsafe { &*(*item as *mut FileGroupEntryItem) };
                    entry.child_widget_id()
                }
                _ => return false,
            };
            self.find_source_widget(&child_id).is_some_and(|child| {
                // SAFETY: the desktop model owns the widget data.
                (unsafe { (*child).widget_type }) == DesktopWidgetType::FolderMapping
            })
        });
        if all_folder_mappings {
            let Some(data) = self.data() else {
                return;
            };
            let mut insert_index = self.drop_insert_index(
                if target_slot.is_null() {
                    None
                } else {
                    Some(target_slot)
                },
                region,
            );
            let Some(app) = self.app() else {
                return;
            };
            if self
                .source_id_at_point(app.drag_session_current_point())
                .is_empty()
            {
                insert_index = data.child_widget_ids.len();
            }
            let group_index = app.widget_index_by_id(&data.id).unwrap_or(0);
            app.move_folder_mappings_to_file_group(source_items, group_index, insert_index);
            return;
        }
        let all_sources = source_items
            .iter()
            .all(|item| (unsafe { (*(*item)).kind() }) == ItemKind::FileGroupEntry);
        if all_sources {
            let app = self.app();
            let force_append = app.is_some_and(|app| {
                self.source_id_at_point(app.drag_session_current_point())
                    .is_empty()
            });
            if let Some(app) = app {
                app.execute_file_group_drop(
                    source_items,
                    origin,
                    self.self_ptr(),
                    target_slot,
                    region,
                    mods,
                    force_append,
                );
            }
            return;
        }
        if self.get_active_source_container().is_none() {
            return;
        }
        let search_active = self.is_group_search_active();
        let group = self.self_ptr();
        let Some(app) = self.app() else {
            return;
        };
        app.execute_file_group_hosted_drop(
            source_items,
            origin,
            group,
            if search_active {
                std::ptr::null_mut()
            } else {
                target_slot
            },
            region,
            mods,
            search_active,
        );
    }

    fn build_file_group_slots(&mut self) -> Vec<Slot> {
        self.slot_item_cache.borrow_mut().clear();
        let Some(data_ptr) = self.widget().data() else {
            return Vec::new();
        };
        let mut result = Vec::new();
        if self.app().is_none() {
            return result;
        }
        if self.is_group_search_active() {
            let results = self.group_search_results();
            if results.is_empty() {
                return result;
            }
            let content = self.content_viewport_rect();
            let visible_height = (content.bottom - content.top).max(1);
            // SAFETY: the desktop model owns the widget data.
            let data = unsafe { &*data_ptr };
            let scroll = self.scrolling.scroll_offset(self.max_scroll_offset());
            let first: usize;
            let last: usize;
            if data.list_mode {
                let height = self.widget().cu(38.0).max(1);
                let first_row = 0.max(scroll / height - 1);
                let last_row = (scroll + visible_height + height - 1) / height + 1;
                first = first_row as usize;
                last = results.len().min(last_row as usize);
            } else {
                let columns = data.grid_span.columns.max(1);
                let row_step = (self.search_cell_height() + self.search_row_gap_y()).max(1);
                let first_row = 0.max(scroll / row_step - 1);
                let last_row = (scroll + visible_height + row_step - 1) / row_step + 1;
                first = results.len().min((first_row * columns) as usize);
                last = results.len().min((last_row * columns) as usize);
            }
            result.reserve(last.saturating_sub(first));
            for index in first..last {
                let cell = self.search_item_rect(index);
                let mut slot = Slot::new(Some(self.self_ptr()), cell, index);
                if let Some(item) = self.create_group_search_item(index, false) {
                    // SAFETY: the item is owned by the group cache.
                    unsafe { (*item).set_bounds(cell) };
                    slot.set_item(Some(item));
                }
                result.push(slot);
            }
            return result;
        }

        let Some(source) = self.get_active_source_container() else {
            return result;
        };
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let scope = self.create_hosted_scope(source_scrolling);
        if scope.is_none() {
            return result;
        }
        // SAFETY: the hosted source is alive until the scope is dropped.
        let source_slots = unsafe { (*source).build_slots() };
        let app_host = self.app().map(|app| app.item_render_host_ptr());
        let mut group_slots = Vec::with_capacity(source_slots.len());
        for source_slot in &source_slots {
            let bounds = source_slot.bounds();
            let index = source_slot.index();
            let mut slot = Slot::new(Some(self.self_ptr()), bounds, index);
            if let Some(item) = source_slot.item() {
                // SAFETY: the hosted item lives while the source slot lives.
                if let Some(mut clone) = clone_hosted_item(item, self.self_ptr(), app_host) {
                    clone.set_bounds(bounds);
                    let raw: *mut dyn Item = &mut *clone;
                    self.slot_item_cache.borrow_mut().push(clone);
                    slot.set_item(Some(raw));
                }
            }
            group_slots.push(slot);
        }
        drop(scope);
        group_slots
    }

    /// Legacy `GetSlotCount`.
    #[must_use]
    pub fn slot_count(&self) -> usize {
        if self.is_group_search_active() {
            return self.group_search_results().len();
        }
        let Some(source) = self.get_active_source_container() else {
            return 0;
        };
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
            return 0;
        };
        // SAFETY: the hosted source is still alive.
        unsafe { (*source).slot_count() }
    }

    /// Legacy `GetItemHeight`.
    #[must_use]
    pub fn item_height(&self) -> i32 {
        if self.is_group_search_active() {
            return if self.data().is_some_and(|data| data.list_mode) {
                self.widget().cu(38.0)
            } else {
                self.search_cell_height()
            };
        }
        let Some(source) = self.get_active_source_container() else {
            return self.widget().cu(38.0);
        };
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
            return self.widget().cu(38.0);
        };
        // SAFETY: the hosted source is still alive.
        unsafe { (*source).item_height() }
    }

    /// Legacy `GetItemWidth`.
    #[must_use]
    pub fn item_width(&self) -> i32 {
        if self.is_group_search_active() {
            let content = self.content_viewport_rect();
            let Some(data) = self.data() else {
                return 1;
            };
            if data.list_mode {
                return (content.right - content.left).max(1);
            }
            return ((content.right - content.left) / data.grid_span.columns.max(1)).max(1);
        }
        let Some(source) = self.get_active_source_container() else {
            return 1;
        };
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
            return 1;
        };
        // SAFETY: the hosted source is still alive.
        unsafe { (*source).item_width() }
    }

    /// Legacy `GetSlotItem`.
    #[must_use]
    pub fn slot_item(&self, idx: usize) -> Option<*mut dyn Item> {
        self.scrolling
            .container
            .cached_slots()
            .iter()
            .find(|slot| slot.index() == idx)
            .and_then(Slot::item)
    }

    /// Legacy `GetMemberItem`.
    #[must_use]
    pub fn member_item(&self, idx: usize) -> Option<*mut dyn Item> {
        if self.is_group_search_active() {
            return self.create_group_search_item(idx, true);
        }
        let item = self.slot_item(idx)?;
        let app_host = self.app().map(|app| app.item_render_host_ptr());
        let mut clone = clone_hosted_item(item, self.self_ptr(), app_host)?;
        // SAFETY: the source item's bounds are readable.
        clone.set_bounds(unsafe { (*item).bounds() });
        let raw: *mut dyn Item = &mut *clone;
        self.drag_source_cache.borrow_mut().push(clone);
        Some(raw)
    }

    /// Legacy `GetSelectedItems`.
    #[must_use]
    pub fn selected_items(&self) -> Vec<*mut dyn Item> {
        self.drag_source_cache.borrow_mut().clear();
        let mut result = Vec::new();
        if self.data().is_none() || self.app().is_none() {
            return result;
        }
        let sources = self.visible_source_ids();
        if self.is_group_search_active() {
            let results = self.group_search_results();
            for index in 0..results.len() {
                if let Some(item) = self.create_group_search_item(index, true) {
                    // SAFETY: the item comes from the group's caches.
                    if unsafe { (*item).is_selected() } {
                        result.push(item);
                    }
                }
            }
            return result;
        }
        for (index, source_id) in sources.iter().enumerate() {
            let Some(child) = self.find_source_widget(source_id) else {
                continue;
            };
            // SAFETY: the desktop model owns the widget data.
            if !unsafe { (*child).selected } {
                continue;
            }
            let mut entry = Box::new(FileGroupEntryItem::new(
                child,
                Some(self.self_ptr()),
                self.app_ptr(),
            ));
            entry.set_bounds(self.source_tab_rect(index));
            let raw: *mut dyn Item = &mut *entry;
            self.drag_source_cache.borrow_mut().push(entry);
            result.push(raw);
        }
        if !result.is_empty() {
            return result;
        }
        for slot in self.scrolling.container.cached_slots() {
            let item = slot.item();
            let Some(item) = item else {
                continue;
            };
            // SAFETY: the slot item is owned by the source caches.
            if !unsafe { (*item).is_selected() } {
                continue;
            }
            let app_host = self.app().map(|app| app.item_render_host_ptr());
            if let Some(mut clone) = clone_hosted_item(item, self.self_ptr(), app_host) {
                clone.set_bounds(slot.bounds());
                let raw: *mut dyn Item = &mut *clone;
                self.drag_source_cache.borrow_mut().push(clone);
                result.push(raw);
            }
        }
        result
    }

    /// Legacy `GetSelectedMemberIndices`.
    #[must_use]
    pub fn selected_member_indices(&self) -> Vec<usize> {
        let mut result = Vec::new();
        if self.data().is_none() || self.app().is_none() {
            return result;
        }
        if self.is_group_search_active() {
            let results = self.group_search_results();
            for index in 0..results.len() {
                if let Some(item) = self.create_group_search_item(index, true) {
                    // SAFETY: the item comes from the group's caches.
                    if unsafe { (*item).is_selected() } {
                        result.push(index);
                    }
                }
            }
            return result;
        }
        let sources = self.visible_source_ids();
        for (index, source_id) in sources.iter().enumerate() {
            let Some(child) = self.find_source_widget(source_id) else {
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
        if indices.is_empty() || self.is_group_search_active() {
            return;
        }
        // SAFETY: the desktop model owns the widget data.
        let children = unsafe { (*data_ptr).child_widget_ids.clone() };
        let reordered = reorder_items(&children, indices, insert_before);
        // SAFETY: the desktop model owns the widget data.
        unsafe { (*data_ptr).child_widget_ids = reordered };
        self.invalidate_hosted_view();
    }

    fn compiled_source_tab_drop_slot_ptr(&self) -> *mut Slot {
        let mut slot = self.source_tab_drop_slot.borrow_mut();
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
            if slot == self.compiled_source_tab_drop_slot_ptr() {
                let app = self.app();
                if app.is_some_and(WidgetApp::drag_session_source_uses_file_group_insertion) {
                    let mut index = data.child_widget_ids.len().min(
                        // SAFETY: the caller hands us a slot owned here.
                        unsafe { (*slot).index() },
                    );
                    if region == HitRegion::SortAfter {
                        index = data.child_widget_ids.len().min(index + 1);
                    }
                    return index;
                }
                let Some(source) = self.get_active_source_container() else {
                    return 0;
                };
                // SAFETY: the boxed hosted source lives in the cache.
                let source_scrolling =
                    unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
                let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
                    return 0;
                };
                // SAFETY: the hosted source is still alive.
                return unsafe {
                    (*source).drop_insert_index(std::ptr::null_mut(), HitRegion::SortAfter)
                };
            }
        }
        if self.is_group_search_active() {
            let Some(source) = self.get_active_source_container() else {
                return 0;
            };
            // SAFETY: the boxed hosted source lives in the cache.
            let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
            let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
                return 0;
            };
            // SAFETY: the hosted source is still alive.
            return unsafe {
                (*source).drop_insert_index(std::ptr::null_mut(), HitRegion::SortAfter)
            };
        }
        let Some(source) = self.get_active_source_container() else {
            return 0;
        };
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
            return 0;
        };
        // SAFETY: the hosted source is still alive.
        unsafe { (*source).drop_insert_index(target_slot.unwrap_or(std::ptr::null_mut()), region) }
    }

    /// Legacy `GetTotalContentHeight`.
    #[must_use]
    pub fn total_content_height(&self) -> i32 {
        if self.is_group_search_active() {
            return self.search_content_height(self.group_search_results().len());
        }
        let Some(source) = self.get_active_source_container() else {
            return 0;
        };
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
            return 0;
        };
        // SAFETY: the hosted source is still alive.
        unsafe { (*source).total_content_height() }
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
        if self.is_group_search_active() {
            return (self.total_content_height() - self.visible_content_height()
                + self.widget().cu(MIN_CELL_HEIGHT as f32 / 2.0))
            .max(0);
        }
        let Some(source) = self.get_active_source_container() else {
            return 0;
        };
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
            return 0;
        };
        // SAFETY: the hosted source is still alive.
        unsafe { (*source).max_scroll_offset() }
    }

    /// Legacy `GetHostedSelectedItemsForSource`.
    #[must_use]
    pub fn hosted_selected_items_for_source(&self, child_id: &str) -> Vec<*mut dyn Item> {
        self.drag_source_cache.borrow_mut().clear();
        let mut result = Vec::new();
        let Some(source) = self.get_source_container_by_id(child_id) else {
            return result;
        };
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let scope = self.create_hosted_scope(source_scrolling);
        if scope.is_none() {
            return result;
        }
        // SAFETY: the hosted source is alive for the scope below.
        let items = unsafe { (*source).selected_items() };
        let app_host = self.app().map(|app| app.item_render_host_ptr());
        for item in items {
            if let Some(mut clone) = clone_hosted_item(item, self.self_ptr(), app_host) {
                // SAFETY: the source item's bounds are readable.
                clone.set_bounds(unsafe { (*item).bounds() });
                let raw: *mut dyn Item = &mut *clone;
                self.drag_source_cache.borrow_mut().push(clone);
                result.push(raw);
            }
        }
        drop(scope);
        result
    }

    /// Legacy `GetHostedVisibleCategoryIds`.
    #[must_use]
    pub fn hosted_visible_category_ids(&self) -> Vec<String> {
        let Some(source) = self.get_active_source_container() else {
            return Vec::new();
        };
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
            return Vec::new();
        };
        // SAFETY: the hosted source is still alive.
        unsafe { (*source).visible_category_ids() }.unwrap_or_default()
    }

    /// Legacy `GetHostedVisibleItemKeys`.
    #[must_use]
    pub fn hosted_visible_item_keys(&self) -> Vec<String> {
        let Some(source) = self.get_active_source_container() else {
            return Vec::new();
        };
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
            return Vec::new();
        };
        // SAFETY: the hosted source is still alive.
        unsafe { (*source).visible_item_keys() }.unwrap_or_default()
    }

    /// Legacy `GetHostedVisibleFolderIndices`.
    #[must_use]
    pub fn hosted_visible_folder_indices(&self) -> Vec<usize> {
        let Some(source) = self.get_active_source_container() else {
            return Vec::new();
        };
        // SAFETY: the boxed hosted source lives in the cache.
        let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
        let Some(_scope) = self.create_hosted_scope(source_scrolling) else {
            return Vec::new();
        };
        // SAFETY: the hosted source is still alive.
        unsafe { (*source).visible_folder_indices() }.unwrap_or_default()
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
        if self.is_group_search_active() {
            self.scrolling
                .draw_search_box(context, self.search_box_rect());
            let results = self.group_search_results();
            let content = self.content_viewport_rect();
            if results.is_empty() {
                let format = self
                    .widget()
                    .cu_text_format(13.0, false, true)
                    .or_else(|| app.fallback_list_item_text_format());
                app.draw_d2d_text(
                    &target,
                    &l10n::tr("widget.categories.no_results"),
                    content,
                    format.as_ref(),
                    if light {
                        color(0.0, 0.0, 0.0, 0.68)
                    } else {
                        color(1.0, 1.0, 1.0, 0.66)
                    },
                    DWRITE_WORD_WRAPPING_WRAP,
                );
                return;
            }
            let privacy_active = data.privacy_mode
                && !app.drag_session_active()
                && !app.external_drag_active()
                && !pt_in_rect(&data.bounds, app.last_mouse_point());
            let clip = app.to_d2d_rect(content);
            // SAFETY: paired with PopAxisAlignedClip below.
            unsafe { context.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
            for slot in self.scrolling.container.cached_slots() {
                let cell = slot.bounds();
                if cell.bottom <= content.top || cell.top >= content.bottom {
                    continue;
                }
                let Some(item) = slot.item() else {
                    continue;
                };
                let mut is_directory = false;
                let mut sys_icon_index = -1;
                // SAFETY: the item kind decides the concrete wrapper.
                match unsafe { (*item).kind() } {
                    ItemKind::DesktopIcon => {
                        let icon = item as *mut DesktopIcon;
                        // SAFETY: kind checked above.
                        let desktop = unsafe { (*icon).desktop_item() };
                        if !desktop.is_null() {
                            // SAFETY: the desktop model owns the item.
                            sys_icon_index = unsafe { (*desktop).sys_icon_index };
                        }
                    }
                    ItemKind::FolderEntryIcon => {
                        let icon = item as *mut FolderEntryIcon;
                        // SAFETY: kind checked above.
                        let entry = unsafe { (*icon).folder_entry() };
                        if !entry.is_null() {
                            // SAFETY: the desktop model owns the entry.
                            is_directory = unsafe { (*entry).is_directory };
                            sys_icon_index = unsafe { (*entry).sys_icon_index };
                        }
                    }
                    _ => {}
                }
                // SAFETY: the slot item lives while the cache does.
                let title = unsafe { (*item).title() };
                // SAFETY: the slot item lives while the cache does.
                let selected = unsafe { (*item).is_selected() };
                if privacy_active {
                    self.scrolling.draw_privacy_placeholder(
                        context,
                        cell,
                        &title,
                        is_directory,
                        true,
                    );
                } else if data.list_mode {
                    // SAFETY: the slot item lives while the cache does.
                    let bitmap = bitmap_handle(unsafe { (*item).icon_bitmap() });
                    self.scrolling.draw_list_item(
                        context,
                        cell,
                        bitmap,
                        sys_icon_index,
                        &title,
                        selected,
                    );
                } else {
                    let hovered = !selected && pt_in_rect(&cell, app.last_mouse_point());
                    let state = if selected {
                        2
                    } else if hovered {
                        1
                    } else {
                        0
                    };
                    // SAFETY: the slot item lives while the cache does.
                    unsafe { (*item).draw(&target, cell, state) };
                }
            }
            // SAFETY: paired with PushAxisAlignedClip above.
            unsafe { context.PopAxisAlignedClip() };
            return;
        }

        if let Some(source) = self.get_active_source_container() {
            // SAFETY: the boxed hosted source lives in the cache.
            let source_scrolling = unsafe { (*source).scrolling_mut() as *mut ScrollingItemWidget };
            let scope = self.create_hosted_scope(source_scrolling);
            if scope.is_some() {
                // SAFETY: the hosted source is alive for the scope below.
                let body = unsafe { (*source).scrolling().container.body_rect() };
                // SAFETY: the hosted source is alive for the scope below.
                unsafe { (*source).draw_content(context, body) };
            }
            drop(scope);
        } else {
            self.scrolling
                .draw_search_box(context, self.search_box_rect());
            let content = self.content_viewport_rect();
            let format = self
                .widget()
                .cu_text_format(13.0, false, true)
                .or_else(|| app.fallback_list_item_text_format());
            app.draw_d2d_text(
                &target,
                &l10n::tr("widget.file_group.empty"),
                content,
                format.as_ref(),
                if light {
                    color(0.0, 0.0, 0.0, 0.68)
                } else {
                    color(1.0, 1.0, 1.0, 0.66)
                },
                DWRITE_WORD_WRAPPING_WRAP,
            );
        }

        let sources = self.visible_source_ids();
        let tabs = self.source_tabs_rect();
        if is_rect_empty_rect(&tabs) {
            return;
        }
        let active = self.active_source_id();
        let clip = app.to_d2d_rect(tabs);
        // SAFETY: paired with PopAxisAlignedClip below.
        unsafe { context.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        for (index, source_id) in sources.iter().enumerate() {
            let tab = self.source_tab_rect(index);
            if is_rect_empty_rect(&tab) {
                continue;
            }
            let label = self.source_tab_text(index);
            let hovered =
                !self.widget().is_preview_rendering() && pt_in_rect(&tab, app.last_mouse_point());
            self.scrolling.draw_categorized_tab(
                context,
                tab,
                &label,
                *source_id == active,
                hovered,
            );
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
        let active_id = self.active_source_id();
        let include_open = self.find_source_widget(&active_id).is_some_and(|source| {
            // SAFETY: the desktop model owns the widget data.
            (unsafe { (*source).widget_type }) == DesktopWidgetType::FolderMapping
        });
        let buttons = self.button_rects(include_open);
        let light = app.is_light_content_theme();
        let scale = self.widget().bar_scale();
        let format = self
            .widget()
            .cu_fluent_text_format(14.0 * scale)
            .or_else(|| app.fluent_icon_text_format())
            .or_else(|| app.fallback_list_item_text_format());
        let draw = |rect: RECT, glyph: &str, active: bool| {
            if is_rect_empty_rect(&rect) {
                return;
            }
            let hot =
                !self.widget().is_preview_rendering() && pt_in_rect(&rect, app.last_mouse_point());
            let text_color = if light {
                if active {
                    color(0.10, 0.12, 0.16, if hot { 0.85 } else { 0.50 })
                } else if hot {
                    color(0.10, 0.12, 0.16, 0.45)
                } else {
                    color(0.10, 0.12, 0.16, 0.25)
                }
            } else if active {
                color(1.0, 1.0, 1.0, if hot { 0.95 } else { 0.60 })
            } else if hot {
                color(1.0, 1.0, 1.0, 0.50)
            } else {
                color(1.0, 1.0, 1.0, 0.28)
            };
            app.draw_d2d_text(
                &target,
                glyph,
                rect,
                format.as_ref(),
                text_color,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            );
        };
        draw(buttons.date, K_DATE_HEADER, data.date_headers);
        draw(
            buttons.list,
            if data.list_mode {
                "\u{F462}"
            } else {
                "\u{F4ED}"
            },
            true,
        );
        if include_open {
            draw(buttons.open, "\u{F42E}", true);
        }
    }
}

/// Legacy `CloneHostedItem`.
fn clone_hosted_item(
    item: *mut dyn Item,
    container: ContainerPtr,
    app: Option<*mut dyn ItemRenderHost>,
) -> Option<Box<dyn Item>> {
    if item.is_null() {
        return None;
    }
    // SAFETY: the kind decides the concrete wrapper.
    match unsafe { (*item).kind() } {
        ItemKind::DesktopIcon => {
            let icon = item as *mut DesktopIcon;
            // SAFETY: kind checked above.
            let data = unsafe { (*icon).desktop_item() };
            if data.is_null() {
                return None;
            }
            Some(Box::new(DesktopIcon::new(data, Some(container), app)))
        }
        ItemKind::FolderEntryIcon => {
            let icon = item as *mut FolderEntryIcon;
            // SAFETY: kind checked above.
            let entry = unsafe { (*icon).folder_entry() };
            if entry.is_null() {
                return None;
            }
            Some(Box::new(FolderEntryIcon::new(entry, Some(container), app)))
        }
        _ => None,
    }
}

impl Item for FileGroup {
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

impl Container for FileGroup {
    fn title(&self) -> String {
        Item::title(self.widget())
    }

    fn slot_surface_kind(&self) -> SlotSurfaceKind {
        slot_contract::surface_for_widget_type(DesktopWidgetType::FileGroup)
    }

    fn slot_cache(&mut self) -> &mut SlotCache {
        &mut self.scrolling.container.cache
    }

    fn slot_cache_ref(&self) -> &SlotCache {
        &self.scrolling.container.cache
    }

    fn build_slots(&mut self) -> Vec<Slot> {
        self.build_file_group_slots()
    }

    fn on_items_dropped(
        &mut self,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        target_slot: *mut Slot,
        region: HitRegion,
        mods: i32,
    ) {
        self.handle_items_dropped(source_items, origin, target_slot, region, mods);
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
        self.group_hit_test_drag(pt)
    }

    fn drag_hint(
        &self,
        slot: *mut Slot,
        region: HitRegion,
        source_items: &[*mut dyn Item],
        origin: Option<ContainerPtr>,
        mods: i32,
    ) -> String {
        self.group_drag_hint(slot, region, source_items, origin, mods)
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

    fn make_group(data: &mut DesktopWidget) -> FileGroup {
        FileGroup::new(Some(data as *mut DesktopWidget), None)
    }

    #[test]
    fn content_rect_without_sources_reserves_search_box() {
        let mut data = widget_data();
        let group = make_group(&mut data);
        assert_eq!(group.content_viewport_rect(), make_rect(108, 112, 292, 206));
        data.show_search_box = true;
        assert_eq!(group.search_box_rect(), make_rect(116, 116, 284, 146));
        assert_eq!(group.content_viewport_rect(), make_rect(108, 150, 292, 206));
        assert!(is_rect_empty_rect(&group.source_tabs_rect()));
    }

    #[test]
    fn group_search_list_items_stack_rows() {
        let mut data = widget_data();
        data.show_search_box = true;
        data.list_mode = true;
        let mut group = make_group(&mut data);
        group.scrolling.set_search_text("report");
        assert!(group.is_group_search_active());
        assert_eq!(group.search_item_rect(0), make_rect(112, 152, 288, 186));
        assert_eq!(group.search_item_rect(1), make_rect(112, 190, 288, 224));
    }

    #[test]
    fn group_search_grid_items_use_search_cell_height() {
        let mut data = widget_data();
        data.show_search_box = true;
        data.grid_span = crate::types::GridSpan {
            columns: 2,
            rows: 2,
        };
        let mut group = make_group(&mut data);
        group.scrolling.set_search_text("report");
        assert_eq!(group.search_item_rect(0), make_rect(108, 150, 200, 266));
        assert_eq!(group.search_item_rect(1), make_rect(200, 150, 292, 266));
        assert_eq!(group.search_item_rect(2), make_rect(108, 266, 200, 382));
    }

    #[test]
    fn search_content_height_follows_mode() {
        let mut data = widget_data();
        let group = make_group(&mut data);
        data.list_mode = true;
        assert_eq!(group.search_content_height(3), 114);
        data.list_mode = false;
        data.grid_span = crate::types::GridSpan {
            columns: 2,
            rows: 2,
        };
        assert_eq!(group.search_content_height(3), 232);
    }

    #[test]
    fn buttons_shift_left_to_make_room_for_open() {
        let mut data = widget_data();
        let group = make_group(&mut data);
        let closed = group.button_rects(false);
        assert_eq!(closed.date, make_rect(233, 215, 247, 229));
        assert_eq!(closed.list, make_rect(254, 215, 268, 229));
        assert!(is_rect_empty_rect(&closed.open));
        let open = group.button_rects(true);
        assert_eq!(open.date, make_rect(212, 215, 226, 229));
        assert_eq!(open.list, make_rect(233, 215, 247, 229));
        assert_eq!(open.open, make_rect(254, 215, 268, 229));
    }

    #[test]
    fn entry_items_report_child_identity() {
        let mut data = widget_data();
        data.id = "folder-mapping-1".to_owned();
        data.title = "Downloads".to_owned();
        data.source_folder_path = "C:\\Downloads".to_owned();
        let mut item = FileGroupEntryItem::new(&mut data as *mut DesktopWidget, None, None);
        assert_eq!(item.kind(), ItemKind::FileGroupEntry);
        assert_eq!(item.title(), "Downloads");
        assert_eq!(item.path(), "C:\\Downloads");
        assert_eq!(item.child_widget_id(), "folder-mapping-1");
        Item::set_bounds(&mut item, make_rect(5, 6, 7, 8));
        assert_eq!(Item::bounds(&item), make_rect(5, 6, 7, 8));
        Item::set_selected(&mut item, true);
        assert!(data.selected);
    }
}
