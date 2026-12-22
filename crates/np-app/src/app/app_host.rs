//! Host trait implementations that connect the runtime object tree to the app.

use std::collections::HashSet;

use windows::core::Interface;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1DeviceContext, ID2D1RenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, DWRITE_WORD_WRAPPING,
};

use crate::app::desktop_app::{DesktopApp, DockWindowVisualState as AppDockWindowVisualState};
use crate::core::container::ContainerPtr;
use crate::core::desktop::{DesktopHost, DockEntryDragInfo};
use crate::core::dock::{DockHost, DockWindowVisualState};
use crate::core::drag_session::DragSession;
use crate::core::drop_model::{DragSourceList, DropAction, DropPreviewList};
use crate::core::item::{Item, ItemRenderHost};
use crate::core::slot::{HitRegion, Slot};
use crate::personalization::PersonalizationSettings;
use crate::types::{
    DesktopItem, DesktopWidget, DesktopWidgetType, DockEntry, GridCell, GridPage, GridSpan,
};
use crate::widgets::lua_script::LuaWidgetEngine;
use crate::widgets::widget_base::{WidgetApp, WidgetHit};

impl DesktopApp {
    /// Mutable view of the app from a host callback.
    ///
    /// The app lives in a `Box` for the whole message loop, so the stored
    /// self pointer stays stable, mirroring the legacy `DesktopApp*` member.
    #[allow(clippy::mut_from_ref)]
    fn host_mut(&self) -> Option<&mut DesktopApp> {
        let pointer = self.self_ptr.get();
        if pointer.is_null() {
            return None;
        }
        // SAFETY: `self_ptr` is set once after boxing and never moves.
        Some(unsafe { &mut *pointer })
    }
}

impl ItemRenderHost for DesktopApp {
    fn resolved_personalization(&self) -> PersonalizationSettings {
        self.get_resolved_personalization()
    }

    fn item_layout_scale(&self, bounds: RECT) -> f32 {
        self.get_item_layout_scale(bounds)
    }

    fn draw_d2d_rounded_rectangle(
        &self,
        context: &ID2D1RenderTarget,
        rect: RECT,
        radius: f32,
        fill: D2D1_COLOR_F,
        stroke: D2D1_COLOR_F,
    ) {
        self.draw_d2d_rounded_rectangle_impl(context, rect, radius, fill, stroke);
    }

    fn item_icon_rect(&self, bounds: RECT) -> RECT {
        self.get_item_icon_rect(bounds)
    }

    fn item_selection_rect(&self, bounds: RECT, expanded: bool) -> RECT {
        self.get_item_selection_rect(bounds, expanded)
    }

    fn draw_placeholder_icon(
        &self,
        context: &ID2D1RenderTarget,
        sys_icon_index: i32,
        icon_rect: RECT,
        alpha: f32,
    ) {
        DesktopApp::draw_placeholder_icon(self, context, sys_icon_index, icon_rect, alpha);
    }

    fn get_or_create_d2d_bitmap(
        &self,
        context: &ID2D1RenderTarget,
        bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
    ) -> Option<ID2D1Bitmap> {
        self.get_or_create_d2d_bitmap_for_target(context, bitmap)
    }

    fn should_draw_shortcut_arrow(&self, is_shortcut: bool, is_application_shortcut: bool) -> bool {
        if !is_shortcut {
            return false;
        }
        match self.shortcut_arrow_mode {
            1 => false,
            2 => true,
            _ => !is_application_shortcut,
        }
    }

    fn draw_shortcut_arrow_overlay(
        &self,
        context: &ID2D1RenderTarget,
        icon_rect: RECT,
        alpha: f32,
    ) {
        DesktopApp::draw_shortcut_arrow_overlay(self, context, icon_rect, alpha);
    }

    fn draw_item_text(
        &self,
        context: &ID2D1RenderTarget,
        bounds: RECT,
        text: &str,
        selected: bool,
        alpha: f32,
        light_theme: bool,
    ) {
        DesktopApp::draw_item_text(self, context, bounds, text, selected, alpha, light_theme);
    }
}

impl WidgetApp for DesktopApp {
    fn dwrite_factory(&self) -> Option<IDWriteFactory> {
        self.dwrite_factory.clone()
    }

    fn d2d_factory(&self) -> Option<windows::Win32::Graphics::Direct2D::ID2D1Factory1> {
        self.d2d_factory.clone()
    }

    fn personalization(&self) -> Option<PersonalizationSettings> {
        self.settings_window
            .as_ref()
            .map(|window| window.personalization_.clone())
    }

    fn widget_personalization(&self, widget_id: &str) -> PersonalizationSettings {
        DesktopApp::get_widget_personalization(self, widget_id)
    }

    fn component_spacing_scale(&self) -> f32 {
        self.component_spacing_scale
    }

    fn categorized_widget_tab_font_size(&self) -> f32 {
        DesktopApp::categorized_widget_tab_font_size(self)
    }

    fn is_grouped_widget(&self, widget: &DesktopWidget) -> bool {
        DesktopApp::is_grouped_widget(self, widget)
    }

    fn widget_page_gap(&self, page_id: &str) -> Option<(i32, i32)> {
        crate::app::grid_geometry::find_grid_page(&self.grid_pages, page_id)
            .map(|page| (page.gap_x, page.gap_y))
    }

    fn selected_lua_widget_package_id(&self) -> String {
        DesktopApp::selected_lua_widget_package_id(self)
    }

    fn desktop_grid_pages(&self) -> Vec<GridPage> {
        self.grid_pages.clone()
    }

    fn item_font_weight(&self) -> i32 {
        self.item_font_weight
    }

    fn item_font_size(&self) -> f32 {
        self.item_font_size
    }

    fn item_text_format(&self) -> Option<IDWriteTextFormat> {
        self.item_text_format.clone()
    }

    fn cached_item_text_layout(&self, key: &str) -> Option<IDWriteTextLayout> {
        self.item_text_layout_cache.borrow().get(key).cloned()
    }

    fn store_item_text_layout(&self, key: String, layout: IDWriteTextLayout) {
        self.item_text_layout_cache.borrow_mut().insert(key, layout);
    }

    fn draw_styled_item_text_layout(
        &self,
        context: &ID2D1RenderTarget,
        layout: &IDWriteTextLayout,
        shadow_key: &str,
        origin: (f32, f32),
        size: (f32, f32),
        layout_scale: f32,
        opacity: f32,
        light_theme: bool,
    ) {
        DesktopApp::draw_styled_item_text_layout(
            self,
            context,
            layout,
            shadow_key,
            origin,
            size,
            layout_scale,
            opacity,
            light_theme,
        );
    }

    fn draw_d2d_text(
        &self,
        context: &ID2D1RenderTarget,
        text: &str,
        rect: RECT,
        format: Option<&IDWriteTextFormat>,
        color: D2D1_COLOR_F,
        wrapping: DWRITE_WORD_WRAPPING,
    ) {
        DesktopApp::draw_d2d_text(self, context, text, rect, format, color, wrapping);
    }

    fn saved_page_ids(&self) -> Vec<String> {
        self.saved_page_ids.clone()
    }

    fn grid_page_count(&self) -> usize {
        self.grid_pages.len()
    }

    fn mouse_down(&self) -> bool {
        self.mouse_down
    }

    fn pending_guide_action(&self) -> WidgetHit {
        WidgetHit::None
    }

    fn standalone_widget_frame_rect(&self, data: &DesktopWidget) -> RECT {
        self.get_standalone_widget_frame_rect(data)
    }

    fn standalone_widget_move_handle_rect(&self, data: &DesktopWidget) -> RECT {
        self.get_standalone_widget_move_handle_rect(data)
    }

    fn standalone_widget_resize_handle_rect(&self, data: &DesktopWidget) -> RECT {
        self.get_standalone_widget_resize_handle_rect(data)
    }

    fn to_d2d_rect(&self, rect: RECT) -> windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
        DesktopApp::to_d2d_rect_impl(rect)
    }

    fn widget_engine(&self) -> Option<*mut dyn LuaWidgetEngine> {
        let engine = self.widget_engine.as_ref()?;
        // SAFETY: the engine lives in the app for the whole draw; the legacy
        // raw-pointer architecture hands the renderer a mutable view and all
        // calls happen on the UI thread.
        Some(engine.as_ref() as *const crate::widget_engine::WidgetEngine
            as *mut crate::widget_engine::WidgetEngine as *mut dyn LuaWidgetEngine)
    }

    fn item_render_host_ptr(&self) -> *mut dyn ItemRenderHost {
        self as *const DesktopApp as *mut DesktopApp as *mut dyn ItemRenderHost
    }

    fn find_item_index_by_key(&self, key: &str) -> Option<usize> {
        DesktopApp::find_item_index_by_key(self, key)
    }

    fn desktop_item_ptr(&self, index: usize) -> Option<*mut DesktopItem> {
        self.items
            .get(index)
            .map(|item| item as *const DesktopItem as *mut DesktopItem)
    }

    fn desktop_item_count(&self) -> usize {
        self.items.len()
    }

    fn is_item_in_any_widget(&self, index: usize) -> bool {
        self.items
            .get(index)
            .is_some_and(|item| DesktopApp::is_item_in_any_widget(self, item))
    }

    fn visible_collection_item_bounds(&self, index: usize) -> RECT {
        // 旧版 `Collection::GetSelectedItems` 走
        // `app_->GetVisibleCollectionItemBounds(idx)`：返回该项在组件槽位
        // （或集合弹窗）里的可见矩形。此前这里退回 DesktopItem::bounds，
        // 而组件内成员的 bounds 是桌面网格上的旧格子，导致拖拽影子锚定
        // 到组件左上角（看起来像“影子跑到第一个”）。
        self.get_visible_collection_item_bounds(index).0
    }

    fn drag_session_active(&self) -> bool {
        self.drag_session.is_active()
    }

    fn execute_widget_drop(
        &self,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        target: ContainerPtr,
        target_slot: *mut Slot,
        region: HitRegion,
        mods: i32,
    ) {
        let Some(app) = self.host_mut() else {
            return;
        };
        // 旧版 Collection::OnItemsDropped：先构建拖拽源列表与落点预览，再走
        // 同一条放置管线。此前这里是空实现，把图标拖进集合组件松手后
        // 既不会写入集合内容，也不会从桌面移除，表现为“拖进集合没反应”。
        // SAFETY: identical slice layout; only the trait-object lifetime is
        // extended, matching the other drag-path call sites.
        let source_items: &[*mut dyn Item] = unsafe { std::mem::transmute(source_items) };
        let source_list = app.build_drag_source_list_full(source_items, origin);
        let point = app.drag_session.current_point();
        let preview = app.build_drop_preview_list_full(
            &source_list,
            target,
            if target_slot.is_null() {
                None
            } else {
                Some(target_slot)
            },
            region,
            mods,
            point,
        );
        app.execute_drop_pipeline_full(&source_list, &preview, None);
    }

    fn fluent_icon_text_format(&self) -> Option<IDWriteTextFormat> {
        self.fluent_icon_text_format.clone()
    }

    fn category_settings(&self) -> crate::category_settings::CategorySettings {
        self.category_settings.clone()
    }

    fn draw_widget_panel_background(
        &self,
        context: &ID2D1DeviceContext,
        frame: RECT,
        radius: f32,
        fill: D2D1_COLOR_F,
        border: D2D1_COLOR_F,
        selected: bool,
        stroke_width: f32,
        appearance_override: Option<&PersonalizationSettings>,
        register_backdrop: bool,
    ) {
        DesktopApp::draw_widget_panel_background_impl(
            self,
            context,
            frame,
            radius,
            fill,
            border,
            selected,
            stroke_width,
            appearance_override,
            register_backdrop,
        );
    }

    fn draw_privacy_fa_icon(&self, context: &ID2D1RenderTarget, rect: RECT, is_directory: bool) {
        DesktopApp::draw_privacy_fa_icon(self, context, rect, is_directory);
    }

    fn fallback_list_item_text_format(&self) -> Option<IDWriteTextFormat> {
        self.list_item_text_format.clone()
    }

    fn last_mouse_point(&self) -> POINT {
        self.last_mouse_point
    }

    fn is_light_content_theme(&self) -> bool {
        DesktopApp::is_light_content_theme(self)
    }

    fn widget_drop_visual(
        &self,
        data: *mut crate::types::DesktopWidget,
    ) -> crate::widgets::widget_drop_feedback::WidgetDropVisual {
        DesktopApp::widget_drop_visual_for_data(self, data)
    }

    fn solid_brush(
        &self,
        context: &ID2D1RenderTarget,
        color: D2D1_COLOR_F,
    ) -> Option<ID2D1SolidColorBrush> {
        self.cached_brush(context, color)
    }

    fn external_drag_active(&self) -> bool {
        false
    }

    fn external_drag_has_shortcut(&self) -> bool {
        false
    }

    fn widget_ptr_by_id(&self, id: &str) -> Option<*mut DesktopWidget> {
        self.find_widget_index_by_id(id).map(|index| {
            // SAFETY: `index` comes from the model and stays in bounds.
            unsafe { self.widgets.as_ptr().add(index) as *mut DesktopWidget }
        })
    }

    fn widget_index_by_id(&self, id: &str) -> Option<usize> {
        self.find_widget_index_by_id(id)
    }

    fn drag_session_source_uses_file_group_insertion(&self) -> bool {
        self.drag_session
            .source_list()
            .uses_file_group_source_insertion()
    }

    fn drag_session_origin_matches(&self, container: ContainerPtr) -> bool {
        self.drag_session.source() == Some(container)
    }

    fn drag_session_action_is_move(&self) -> bool {
        self.drag_session.is_move_action()
    }

    fn execute_file_group_drop(
        &self,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        target: ContainerPtr,
        target_slot: *mut Slot,
        region: HitRegion,
        mods: i32,
        force_append_labels: bool,
    ) {
        let Some(app) = self.host_mut() else {
            return;
        };
        // SAFETY: identical slice layout; only the trait-object lifetime is
        // extended, matching the other drag-path call sites.
        let source_items: &[crate::core::item::ItemPtr] =
            unsafe { std::mem::transmute(source_items) };
        app.execute_file_group_drop_impl(
            source_items,
            origin,
            target,
            target_slot,
            region,
            mods,
            force_append_labels,
        );
    }

    fn execute_file_group_hosted_drop(
        &self,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        group: ContainerPtr,
        target_slot: *mut Slot,
        region: HitRegion,
        mods: i32,
        search_active: bool,
    ) {
        let Some(app) = self.host_mut() else {
            return;
        };
        // SAFETY: identical slice layout; only the trait-object lifetime is
        // extended, matching the other drag-path call sites.
        let source_items: &[crate::core::item::ItemPtr] =
            unsafe { std::mem::transmute(source_items) };
        app.execute_file_group_hosted_drop_impl(
            source_items,
            origin,
            group,
            target_slot,
            region,
            mods,
            search_active,
        );
    }

    fn move_folder_mappings_to_file_group(
        &self,
        source_items: &[*mut dyn Item],
        group_index: usize,
        insert_index: usize,
    ) {
        if let Some(app) = self.host_mut() {
            app.move_folder_mappings_to_file_group(source_items, group_index, insert_index);
        }
    }

    fn invalidate_window(&self) {
        if self.hwnd.0.is_null() {
            return;
        }
        // SAFETY: plain invalidation of the app-owned overlay window.
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn drag_session_source_has_collection_entries(&self) -> bool {
        self.drag_session.source_list().has_collection_group_entries
    }

    fn drag_session_current_point(&self) -> POINT {
        self.drag_session.current_point()
    }

    fn execute_collection_group_drop(
        &self,
        source_items: &[*mut dyn Item],
        origin: ContainerPtr,
        target: ContainerPtr,
        target_slot: *mut Slot,
        region: HitRegion,
        mods: i32,
        force_append: bool,
    ) {
        let Some(app) = self.host_mut() else {
            return;
        };
        // SAFETY: identical slice layout; only the trait-object lifetime is
        // extended, matching the other drag-path call sites.
        let source_items: &[crate::core::item::ItemPtr] =
            unsafe { std::mem::transmute(source_items) };
        app.execute_collection_group_drop_impl(
            source_items,
            origin,
            target,
            target_slot,
            region,
            mods,
            force_append,
        );
    }

    fn draw_d2d_rounded_rectangle_stroke(
        &self,
        context: &ID2D1RenderTarget,
        rect: RECT,
        radius: f32,
        fill: D2D1_COLOR_F,
        stroke: D2D1_COLOR_F,
        stroke_width: f32,
    ) {
        DesktopApp::draw_d2d_rounded_rectangle_stroke_impl(
            self,
            context,
            rect,
            radius,
            fill,
            stroke,
            stroke_width,
        );
    }
}

impl DesktopHost for DesktopApp {
    fn collected_keys_contains(&self, key: &str) -> bool {
        self.collected_keys_cache.contains(key)
    }

    fn hit_test_item(&self, pt: POINT) -> Option<usize> {
        self.hit_test_icon(pt)
    }

    fn cell_from_point_for_drag(&self, pt: POINT) -> GridCell {
        DesktopApp::cell_from_point_for_drag(self, pt)
    }

    fn widget_grid_bounds(
        &self,
        pages: &[GridPage],
        cell: &GridCell,
        span: GridSpan,
    ) -> windows::Win32::Foundation::RECT {
        if self.compact_item_grid_active() {
            crate::app::grid_geometry::get_compact_widget_grid_rect(pages, cell, span, 1.0)
        } else {
            crate::app::grid_geometry::get_grid_rect(pages, cell, span)
        }
    }

    fn move_dock_items_to_desktop(&self, items: &[*mut dyn Item], target: GridCell) {
        let Some(app) = self.host_mut() else {
            return;
        };
        // SAFETY: identical slice layout; only the trait-object lifetime is
        // extended, matching the other drag-path call sites.
        let items: &[crate::core::item::ItemPtr] = unsafe { std::mem::transmute(items) };
        app.move_dock_items_to_desktop(items, target);
    }

    fn is_dock_container(&self, container: ContainerPtr) -> bool {
        self.dock_container_ptrs
            .iter()
            .any(|candidate| std::ptr::addr_eq(*candidate, container))
    }

    fn is_file_group_container(&self, container: ContainerPtr) -> bool {
        self.widget_data_for_container(container)
            .is_some_and(|data| {
                // SAFETY: widget data lives in the app-owned model.
                unsafe { (*data).widget_type == DesktopWidgetType::FileGroup }
            })
    }

    fn drag_session_source_is_dock(&self) -> bool {
        self.drag_session
            .source()
            .is_some_and(|source| self.is_dock_container(source))
    }

    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    fn dock_entry_info(&self, item: *mut dyn Item) -> Option<DockEntryDragInfo> {
        if item.is_null() {
            return None;
        }
        // SAFETY: drag items are live for the duration of the session.
        let kind = unsafe { (*item).kind() };
        if kind != crate::core::item::ItemKind::DockEntry {
            return None;
        }
        // SAFETY: kind check guarantees the dock adapter item.
        let dock_item = unsafe { &*(item as *const crate::core::dock::DockEntryItem) };
        Some(DockEntryDragInfo {
            kind: dock_item.entry_type(),
            index: dock_item.entry_index(),
            reference: dock_item.reference(),
        })
    }

    fn widget_type_by_id(&self, id: &str) -> Option<DesktopWidgetType> {
        self.find_widget_index_by_id(id)
            .map(|index| self.widgets[index].widget_type)
    }

    fn widget_index_by_id(&self, id: &str) -> Option<usize> {
        self.find_widget_index_by_id(id)
    }

    fn widget_grid_span(&self, index: usize) -> Option<GridSpan> {
        self.widgets.get(index).map(|widget| widget.grid_span)
    }

    fn widget_count(&self) -> usize {
        self.widgets.len()
    }

    fn widget_ptr(&self, index: usize) -> Option<*mut DesktopWidget> {
        self.widgets
            .get(index)
            .map(|widget| widget as *const DesktopWidget as *mut DesktopWidget)
    }

    fn is_grouped_widget(&self, widget: &DesktopWidget) -> bool {
        DesktopApp::is_grouped_widget(self, widget)
    }

    fn item_count(&self) -> usize {
        self.items.len()
    }

    fn item_ptr(&self, index: usize) -> Option<*mut DesktopItem> {
        self.items
            .get(index)
            .map(|item| item as *const DesktopItem as *mut DesktopItem)
    }

    fn item_grid_span(&self, index: usize) -> Option<GridSpan> {
        self.items.get(index).map(|item| item.grid_span)
    }

    fn is_item_in_any_widget(&self, item: &DesktopItem) -> bool {
        DesktopApp::is_item_in_any_widget(self, item)
    }

    fn find_item_index_by_key(&self, key: &str) -> Option<usize> {
        DesktopApp::find_item_index_by_key(self, key)
    }

    fn release_widget_from_file_group(&self, id: &str, target: GridCell) {
        if let Some(app) = self.host_mut() {
            app.release_widget_from_file_group(id, target);
        }
    }

    fn drop_selected_items_on_target(&self, index: usize) {
        let Some(app) = self.host_mut() else {
            return;
        };
        let Ok(index) = i32::try_from(index) else {
            return;
        };
        app.drop_selected_items_on_target(index);
    }

    fn save_layout_slots(&self) {
        if let Some(app) = self.host_mut() {
            app.save_layout_slots();
        }
    }

    fn clear_selection(&self) {
        let Some(app) = self.host_mut() else {
            return;
        };
        DesktopApp::clear_selection(app);
    }

    fn reload_items(&self) {
        if let Some(app) = self.host_mut() {
            app.reload_items_with_layout(false);
        }
    }

    fn build_drag_source_list(
        &self,
        items: &[crate::core::item::ItemPtr],
        origin: ContainerPtr,
    ) -> DragSourceList {
        DesktopApp::build_drag_source_list_full(self, items, origin)
    }

    fn build_drop_preview_list(
        &self,
        source: &DragSourceList,
        target: ContainerPtr,
        slot: Option<*mut Slot>,
        region: HitRegion,
        mods: i32,
        point: POINT,
    ) -> DropPreviewList {
        DesktopApp::build_drop_preview_list_full(self, source, target, slot, region, mods, point)
    }

    fn execute_drop_pipeline(&self, source: DragSourceList, preview: DropPreviewList) {
        if let Some(app) = self.host_mut() {
            app.execute_drop_pipeline_full(&source, &preview, None);
        }
    }

    fn drag_session_active(&self) -> bool {
        self.drag_session.is_active()
    }

    fn drag_session_current_point(&self) -> POINT {
        self.drag_session.current_point()
    }

    fn drag_session_items(&self) -> Vec<*mut dyn Item> {
        self.drag_session.items().to_vec()
    }

    fn drag_session_source(&self) -> Option<ContainerPtr> {
        self.drag_session.source()
    }

    fn drag_session_source_list(&self) -> DragSourceList {
        self.drag_session.source_list().clone()
    }

    fn drag_session_action(&self) -> DropAction {
        self.drag_session.action()
    }

    fn item_icon_rect(&self, bounds: RECT) -> RECT {
        DesktopApp::get_item_icon_rect(self, bounds)
    }

    fn find_best_drop_cell(&self, requested: GridCell) -> GridCell {
        DesktopApp::find_best_drop_cell(self, requested)
    }

    fn is_grid_area_occupied_by_unselected(&self, cell: GridCell, span: GridSpan) -> bool {
        DesktopApp::is_grid_area_occupied_by_unselected(self, &cell, span)
    }

    fn has_selected_move(&self, cell: GridCell) -> bool {
        !self.build_selected_move(cell).is_empty()
    }

    fn drag_target_point(&self, pt: POINT) -> POINT {
        self.get_drag_target_point(pt)
    }

    fn desktop_grid_ptr(&self) -> ContainerPtr {
        self.desktop_grid_ptr
    }

    fn widget_data_for_container(&self, container: ContainerPtr) -> Option<*mut DesktopWidget> {
        if self.is_dock_folder_popup_container(container) {
            return Some(
                self.dock_folder_popup_widget.as_ref() as *const DesktopWidget
                    as *mut DesktopWidget,
            );
        }
        self.container_widget_data
            .get(&((container as *mut ()) as usize))
            .copied()
            .filter(|data| !data.is_null())
    }

    fn selected_desktop_icon_items(&self) -> Vec<*mut dyn Item> {
        let Some(app) = self.host_mut() else {
            return Vec::new();
        };
        app.items_oo
            .iter_mut()
            .filter(|item| {
                item.kind() == crate::core::item::ItemKind::DesktopIcon && item.is_selected()
            })
            .map(|item| &mut **item as *mut dyn Item)
            .collect()
    }

    fn mark_grid_area(&self, used: &mut HashSet<String>, cell: GridCell, span: GridSpan) {
        crate::app::app_desktop_reload::mark_grid_area(used, &cell, span);
    }

    fn try_find_free_cell(
        &self,
        span: GridSpan,
        used: &HashSet<String>,
        landing: &mut GridCell,
        page_id: &str,
        start_slot: i32,
    ) -> bool {
        if let Some(cell) = DesktopApp::try_find_free_cell(self, span, used, page_id, start_slot) {
            *landing = cell;
            true
        } else {
            false
        }
    }

    fn find_file_group_release_landing(
        &self,
        widget_index: usize,
        requested: GridCell,
        used: &mut HashSet<String>,
    ) -> Option<(GridCell, GridSpan)> {
        self.find_file_group_release_landing_impl(widget_index, requested, used)
    }

    #[allow(clippy::too_many_arguments)]
    fn cached_desktop_drop_preview(
        &self,
        has_item_drag: bool,
        source: &DragSourceList,
        target: ContainerPtr,
        slot: Option<*mut Slot>,
        region: HitRegion,
        mods: i32,
        point: POINT,
    ) -> DropPreviewList {
        DesktopApp::get_cached_desktop_drop_preview(
            self,
            has_item_drag,
            source,
            target,
            slot,
            region,
            mods,
            point,
        )
    }

    fn draw_desktop_drop_preview_list(&self, ctx: &ID2D1DeviceContext, preview: &DropPreviewList) {
        DesktopApp::draw_desktop_drop_preview_impl(self, ctx, preview);
    }

    fn draw_d2d_rounded_rectangle_stroke(
        &self,
        ctx: &ID2D1DeviceContext,
        rect: RECT,
        radius: f32,
        fill: D2D1_COLOR_F,
        stroke: D2D1_COLOR_F,
        width: f32,
    ) {
        DesktopApp::draw_d2d_rounded_rectangle_stroke_impl(
            self, ctx, rect, radius, fill, stroke, width,
        );
    }
}

impl DockHost for DesktopApp {
    fn dock_settings(&self) -> &crate::dock_settings::DockSettings {
        &self.dock_settings
    }

    fn draw_dock_entry(
        &self,
        context: &ID2D1DeviceContext,
        entry: &DockEntry,
        rect: RECT,
        state: i32,
    ) {
        DesktopApp::draw_dock_entry(self, context, entry, rect, state);
    }

    fn draw_dock_control_background(
        &self,
        context: &ID2D1DeviceContext,
        rect: RECT,
        state: i32,
        force_white_style: bool,
    ) {
        let _ =
            DesktopApp::draw_dock_control_background(self, context, rect, state, force_white_style);
    }

    fn commit_dock_drop(
        &self,
        source_items: &[*mut dyn crate::core::item::Item],
        origin: ContainerPtr,
        target: ContainerPtr,
        insert_index: usize,
        mods: i32,
    ) {
        if let Some(app) = self.host_mut() {
            // SAFETY: the dock host is only called while the app owns the
            // drag session, so the borrowing rules match the legacy raw
            // pointer list.
            let items: &[crate::core::item::ItemPtr] = unsafe { std::mem::transmute(source_items) };
            DesktopApp::commit_dock_drop(
                app,
                items,
                origin,
                target as *mut crate::core::dock::DockContainer,
                insert_index,
                mods,
            );
        }
    }

    fn dock_running_app_count(&self) -> usize {
        self.dock_unpinned_running_apps.len()
    }

    fn dock_running_app_title(&self, index: usize) -> String {
        self.dock_unpinned_running_apps
            .get(index)
            .map_or_else(String::new, |app| app.title.clone())
    }

    fn dock_running_app_path(&self, index: usize) -> String {
        self.dock_unpinned_running_apps
            .get(index)
            .map_or_else(String::new, |app| app.executable_path.clone())
    }

    fn dock_running_app_icon(
        &self,
        index: usize,
    ) -> Option<windows::Win32::Graphics::Gdi::HBITMAP> {
        self.dock_unpinned_running_apps
            .get(index)
            .and_then(|app| app.icon_bitmap)
    }

    fn dock_running_app_identity_key(&self, index: usize) -> String {
        self.dock_unpinned_running_apps
            .get(index)
            .map_or_else(String::new, |app| app.identity_key.clone())
    }

    fn clear_dock_running_app_selection(&self, index: usize) {
        let Some(app) = self.host_mut() else {
            return;
        };
        if let Some(running) = app.dock_unpinned_running_apps.get_mut(index) {
            running.selected = false;
        }
    }

    fn draw_dock_running_app(
        &self,
        context: &ID2D1DeviceContext,
        index: usize,
        rect: RECT,
        state: i32,
    ) {
        let Some(running) = self.dock_unpinned_running_apps.get(index) else {
            return;
        };
        DesktopApp::draw_dock_running_app(self, context, running, rect, state);
    }

    fn dock_window_visual_state(&self, item_index: usize) -> DockWindowVisualState {
        match DesktopApp::get_dock_window_visual_state(self, item_index) {
            AppDockWindowVisualState::Closed => DockWindowVisualState::Closed,
            AppDockWindowVisualState::Running => DockWindowVisualState::Running,
            AppDockWindowVisualState::Foreground => DockWindowVisualState::Foreground,
            AppDockWindowVisualState::Minimized => DockWindowVisualState::Minimized,
        }
    }

    fn dock_entry_count(&self) -> usize {
        self.dock_entries.len()
    }

    fn dock_entry_at(&self, index: usize) -> Option<DockEntry> {
        self.dock_entries.get(index).cloned()
    }

    fn dock_entry_ref(&self, index: usize) -> Option<&DockEntry> {
        self.dock_entries.get(index)
    }

    fn set_dock_entry_selected(&self, index: usize, selected: bool) {
        let Some(app) = self.host_mut() else {
            return;
        };
        if let Some(entry) = app.dock_entries.get_mut(index) {
            entry.selected = selected;
        }
    }

    fn dock_main_entry_count(&self) -> usize {
        DesktopApp::dock_main_entry_count(self)
    }

    fn dock_folder_entry_count(&self) -> usize {
        DesktopApp::dock_folder_entry_count(self)
    }

    fn is_recycle_bin_dock_entry(&self, entry: &DockEntry) -> bool {
        DesktopApp::is_recycle_bin_dock_entry(self, entry)
    }

    fn is_folder_dock_entry(&self, entry: &DockEntry) -> bool {
        DesktopApp::is_folder_dock_entry(self, entry)
    }

    fn resolve_dock_folder_target(&self, entry: &DockEntry) -> crate::item_location::FolderTarget {
        DesktopApp::resolve_dock_folder_target(self, entry)
    }

    fn find_item_index_by_key(&self, key: &str) -> Option<usize> {
        DesktopApp::find_item_index_by_key(self, key)
    }

    fn desktop_item_count(&self) -> usize {
        self.items.len()
    }

    fn desktop_item_name(&self, index: usize) -> String {
        self.items
            .get(index)
            .map_or_else(String::new, |item| item.name.clone())
    }

    fn desktop_item_path(&self, index: usize) -> String {
        self.items
            .get(index)
            .map_or_else(String::new, |item| item.parsing_name.clone())
    }

    fn desktop_item_icon(&self, index: usize) -> Option<windows::Win32::Graphics::Gdi::HBITMAP> {
        self.items
            .get(index)
            .and_then(|item| item.icon_bitmap.as_ref())
            .map(crate::types::OwnedBitmap::handle)
    }

    fn desktop_item_layout_key(&self, index: usize) -> String {
        self.items
            .get(index)
            .map_or_else(String::new, |item| item.layout_key.clone())
    }

    fn desktop_item_selected(&self, index: usize) -> bool {
        self.items.get(index).is_some_and(|item| item.selected)
    }

    fn set_desktop_item_selected(&self, index: usize, selected: bool) {
        let Some(app) = self.host_mut() else {
            return;
        };
        if let Some(item) = app.items.get_mut(index) {
            item.selected = selected;
        }
    }

    fn widget_title(&self, id: &str) -> Option<String> {
        self.find_widget_index_by_id(id)
            .map(|index| self.widgets[index].title.clone())
    }

    fn find_widget_index_by_id(&self, id: &str) -> Option<usize> {
        DesktopApp::find_widget_index_by_id(self, id)
    }

    fn widget_type(&self, index: usize) -> Option<DesktopWidgetType> {
        self.widgets.get(index).map(|widget| widget.widget_type)
    }

    fn drag_session_active(&self) -> bool {
        self.drag_session.is_active()
    }

    fn drag_session_items(&self) -> Vec<*mut dyn Item> {
        self.drag_session.items().to_vec()
    }

    fn drag_session_source_is_dock(&self) -> bool {
        self.drag_session
            .source()
            .is_some_and(|source| self.is_dock_container(source))
    }

    fn drag_session_source_list_has_widgets(&self) -> bool {
        self.drag_session.source_list().has_widgets
    }

    fn widget_action_is_move(&self) -> bool {
        self.widget_action == crate::app::desktop_app::WidgetAction::Move
    }

    fn mouse_down_widget_index(&self) -> Option<usize> {
        (self.mouse_down_widget_index < self.widgets.len()).then_some(self.mouse_down_widget_index)
    }

    fn dock_folder_popup_source_id(&self) -> Option<String> {
        self.dock_folder_popup_source_id()
    }

    fn begin_dock_handoff_dwell(&self, slot_index: usize) {
        if let Some(app) = self.host_mut() {
            app.begin_dock_handoff_dwell(slot_index);
        }
    }

    fn reset_dock_handoff_dwell(&self) {
        if let Some(app) = self.host_mut() {
            app.reset_dock_handoff_dwell();
        }
    }

    fn dock_handoff_dwell_index(&self) -> usize {
        self.dock_handoff_dwell_index
    }

    fn dock_handoff_dwell_ready(&self) -> bool {
        self.dock_handoff_dwell_ready
    }

    fn dock_handoff_dwell_elapsed_ms(&self) -> u32 {
        DesktopApp::dock_handoff_dwell_elapsed_ms(self)
    }

    fn mark_dock_handoff_dwell_ready(&self) {
        if let Some(app) = self.host_mut() {
            app.mark_dock_handoff_dwell_ready();
        }
    }

    fn grid_page_from_point(&self, pt: POINT) -> Option<GridPage> {
        DesktopApp::grid_page_from_point(self, pt).cloned()
    }

    fn grid_page_item_icon_size(&self, page: &GridPage) -> i32 {
        DesktopApp::get_grid_page_item_icon_size(self, page)
    }

    fn dock_item_icon_size_at(&self, pt: POINT) -> i32 {
        DesktopApp::grid_page_from_point(self, pt).map_or(crate::constants::ICON_SIZE, |page| {
            DesktopApp::get_grid_page_item_icon_size(self, page)
        })
    }

    fn dock_edge_margin_at(&self, pt: POINT, vertical: bool) -> i32 {
        if let Some(page) = DesktopApp::grid_page_from_point(self, pt) {
            return DesktopApp::get_component_edge_margin(self, page, vertical);
        }
        crate::widget_spacing_rules::effective_component_edge_gap(
            if vertical {
                crate::constants::GRID_MARGIN_X
            } else {
                crate::constants::GRID_MARGIN_Y
            },
            0,
            1.0,
            DockHost::component_spacing_scale(self),
        )
    }

    fn dock_grid_page_bounds_containing(&self, pt: POINT) -> Option<RECT> {
        self.grid_pages
            .iter()
            .find(|page| {
                pt.x >= page.bounds.left
                    && pt.x < page.bounds.right
                    && pt.y >= page.bounds.top
                    && pt.y < page.bounds.bottom
            })
            .map(|page| page.bounds)
    }

    fn component_edge_margin(&self, page: &GridPage, vertical: bool) -> i32 {
        DesktopApp::get_component_edge_margin(self, page, vertical)
    }

    fn component_spacing_scale(&self) -> f32 {
        self.component_spacing_scale
    }

    fn grid_pages(&self) -> Vec<GridPage> {
        self.grid_pages.clone()
    }

    fn dwrite_factory(&self) -> Option<IDWriteFactory> {
        self.dwrite_factory.clone()
    }

    fn is_light_content_theme(&self) -> bool {
        DesktopApp::is_light_content_theme(self)
    }

    fn last_mouse_point(&self) -> POINT {
        self.last_mouse_point
    }

    fn settings_personalization(&self) -> Option<PersonalizationSettings> {
        self.settings_window
            .as_ref()
            .map(|window| window.personalization_.clone())
    }

    fn is_rendering_floating_dock(&self) -> bool {
        self.rendering_floating_dock
    }

    fn default_personalization(&self) -> PersonalizationSettings {
        self.get_resolved_personalization()
    }

    fn resolved_personalization(&self) -> PersonalizationSettings {
        DesktopApp::get_resolved_personalization(self)
    }

    fn draw_widget_panel_background(
        &self,
        context: &ID2D1DeviceContext,
        frame: RECT,
        radius: f32,
        fill: D2D1_COLOR_F,
        border: D2D1_COLOR_F,
        selected: bool,
        stroke_width: f32,
        appearance: Option<&PersonalizationSettings>,
        register_backdrop: bool,
    ) {
        DesktopApp::draw_widget_panel_background_impl(
            self,
            context,
            frame,
            radius,
            fill,
            border,
            selected,
            stroke_width,
            appearance,
            register_backdrop,
        );
    }

    fn draw_glass_border(
        &self,
        context: &ID2D1DeviceContext,
        frame: RECT,
        radius: f32,
        color: D2D1_COLOR_F,
        width: f32,
    ) -> bool {
        DesktopApp::draw_glass_border_impl(self, context, frame, radius, color, width)
    }

    fn draw_d2d_rounded_rectangle(
        &self,
        context: &ID2D1DeviceContext,
        rect: RECT,
        radius: f32,
        fill: D2D1_COLOR_F,
        stroke: D2D1_COLOR_F,
    ) {
        DesktopApp::draw_d2d_rounded_rectangle_impl(self, context, rect, radius, fill, stroke);
    }

    fn draw_d2d_rounded_rectangle_stroke(
        &self,
        context: &ID2D1DeviceContext,
        rect: RECT,
        radius: f32,
        fill: D2D1_COLOR_F,
        stroke: D2D1_COLOR_F,
        width: f32,
    ) {
        DesktopApp::draw_d2d_rounded_rectangle_stroke_impl(
            self, context, rect, radius, fill, stroke, width,
        );
    }

    fn draw_d2d_text_ellipsis(
        &self,
        context: &ID2D1DeviceContext,
        text: &str,
        rect: RECT,
        format: Option<&IDWriteTextFormat>,
        color: D2D1_COLOR_F,
        text_alignment: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
        paragraph_alignment: windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT,
        single_line: bool,
    ) {
        let Ok(target) = context.cast::<windows::Win32::Graphics::Direct2D::ID2D1RenderTarget>()
        else {
            return;
        };
        DesktopApp::draw_d2d_text_ellipsis(
            self,
            &target,
            text,
            rect,
            format,
            color,
            text_alignment,
            paragraph_alignment,
            single_line,
        );
    }
}

/// Axis-aligned rectangle intersection test.
#[must_use]
pub(crate) fn rect_intersects(a: &RECT, b: &RECT) -> bool {
    a.left.max(b.left) < a.right.min(b.right) && a.top.max(b.top) < a.bottom.min(b.bottom)
}

/// Null pointer for a trait-object container slot.
#[must_use]
pub(crate) fn null_container_ptr() -> ContainerPtr {
    // SAFETY: a null fat pointer is never dereferenced by the app.
    unsafe { std::mem::transmute::<[usize; 2], ContainerPtr>([0, 0]) }
}

/// Keeps trait/import compatibility references used by the Dock renderer.
const _: Option<DragSession> = None;
const _: Option<ID2D1Bitmap> = None;
const _: Option<DockWindowVisualState> = None;
