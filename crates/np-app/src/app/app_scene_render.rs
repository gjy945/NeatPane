//! Port of the legacy `src/app/app_scene_render.cpp`.
//!
//! Static desktop scene composition and the dynamic overlay pass: desktop
//! icons, widgets, the Dock, popups, drag previews, dragged items, marquee
//! and page navigation overlays.

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
};
use windows_numerics::Matrix3x2;

use crate::app::app_host::rect_intersects;
use crate::app::desktop_app::{DesktopApp, WidgetAction};
use crate::constants::COLLECTION_POPUP_GAP_X;
use crate::core::desktop::DesktopHost;
use crate::core::item::{Item, ItemKind};
use crate::core::slot::{HitRegion, Slot};
use crate::popup_drag_rules::{self, DropPreviewLayer};
use crate::types::{DesktopWidget, DesktopWidgetType};
use crate::widget_visibility_rules::should_render_widget;
use crate::widgets::widget_base::WidgetInstance;

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn point_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

fn is_rect_empty(rect: &RECT) -> bool {
    rect.right <= rect.left || rect.bottom <= rect.top
}

fn intersects_update(bounds: RECT, overdraw: i32, update_rect: Option<*const RECT>) -> bool {
    let Some(update) = update_rect else {
        return true;
    };
    // SAFETY: `update` points at the caller's update rectangle.
    let update = unsafe { &*update };
    let mut bounds = bounds;
    if overdraw > 0 {
        bounds.left -= overdraw;
        bounds.top -= overdraw;
        bounds.right += overdraw;
        bounds.bottom += overdraw;
    }
    rect_intersects(&bounds, update)
}

impl DesktopApp {
    /// Legacy `DrawStaticBackground`.
    pub(crate) unsafe fn draw_static_background(
        &mut self,
        context: &ID2D1DeviceContext,
        update_rect: Option<*const RECT>,
        hidden_mode: bool,
    ) {
        self.sync_widget_drop_feedback_target();
        let suppress_desktop_widget_targets = self.suppress_desktop_widget_drag_targets();
        let popup_occludes_pointer = self.is_point_occluded_by_open_popup(self.last_mouse_point);
        // 集合弹窗（含开/关动画期间）遮挡指针时，被遮挡元素不得渲染 hover
        // 反馈（图标高亮、组件 chrome、Dock 放大），但弹窗自身在动态层仍可
        // 用 lastMousePoint_ 绘制 item hover。
        let interaction_mouse_point = if suppress_desktop_widget_targets || popup_occludes_pointer {
            POINT {
                x: i32::MIN,
                y: i32::MIN,
            }
        } else {
            self.last_mouse_point
        };

        // Desktop icons.
        let mouse_over_widget = self.is_point_over_widget_chrome(interaction_mouse_point);
        if !hidden_mode {
            let desktop_marquee_active = self.marquee_active
                && !self.marquee_dock_folder_popup
                && self.marquee_widget_index >= self.widgets.len();
            for item in &mut self.items_oo {
                if item.kind() != ItemKind::DesktopIcon {
                    continue;
                }
                let Some(icon) = (item.as_mut() as *mut dyn Item
                    as *mut crate::core::item::DesktopIcon)
                    .as_mut()
                else {
                    continue;
                };
                let desktop_item = icon.desktop_item();
                if desktop_item.is_null() {
                    continue;
                }
                // SAFETY: desktop items live in the app-owned model.
                let data = unsafe { &*desktop_item };
                if is_rect_empty(&data.bounds) {
                    continue;
                }
                if !intersects_update(data.bounds, 8, update_rect) {
                    continue;
                }
                if self.drag_session.is_active()
                    && !self.drag_session.items().is_empty()
                    && self.drag_session.is_move_action()
                    && data.selected
                {
                    continue;
                }
                let hovered = !desktop_marquee_active
                    && !mouse_over_widget
                    && point_in_rect(&data.bounds, interaction_mouse_point);
                let selected = data.selected && !desktop_marquee_active;
                let state = if selected {
                    2
                } else if hovered {
                    1
                } else {
                    0
                };
                // SAFETY: drawing into the frame's device context.
                icon.draw(context, data.bounds, state);
            }
        }

        // Widgets.
        for index in 0..self.widgets.len() {
            if hidden_mode && !self.widgets[index].keep_when_desktop_hidden {
                continue;
            }
            if is_rect_empty(&self.widgets[index].bounds) {
                continue;
            }
            let widget_frame = self.get_standalone_widget_frame_rect(&self.widgets[index]);
            if !intersects_update(widget_frame, 2, update_rect) {
                continue;
            }
            if matches!(
                self.widget_action,
                WidgetAction::Move | WidgetAction::Resize
            ) && self.mouse_down_widget_index == index
            {
                continue;
            }

            let popup_open = self.popup_widget_index == index;
            let interaction_pinned = !self.interaction_pinned_widget_id.is_empty()
                && self.widgets[index].id == self.interaction_pinned_widget_id;
            let interaction_retained = popup_open || interaction_pinned;
            if !should_render_widget(
                self.widgets[index].show_on_hover_only,
                self.drag_session.is_active(),
                self.drag_drop_controller.is_external_drag_active(),
                self.widget_action == WidgetAction::Move,
                self.widgets[index].selected,
                interaction_retained,
                point_in_rect(&widget_frame, interaction_mouse_point),
            ) {
                continue;
            }
            self.draw_widget_instance(context, index, interaction_mouse_point);
        }

        // Dock.
        for index in 0..self.dock_container_ptrs.len() {
            let container_ptr = self.dock_container_ptrs[index];
            if container_ptr.is_null() {
                continue;
            }
            if hidden_mode && !self.dock_settings.keep_when_desktop_hidden {
                continue;
            }
            // SAFETY: dock containers live in the app-owned runtime tree.
            let dock = unsafe { &mut *container_ptr };
            let dock_bounds = dock.bounds();
            if !intersects_update(dock_bounds, 4, update_rect) {
                continue;
            }
            dock.draw_chrome(context, interaction_mouse_point);
            dock.draw_contents(context);
        }
    }

    /// Draws one widget instance by model index.
    fn draw_widget_instance(
        &mut self,
        context: &ID2D1DeviceContext,
        index: usize,
        mouse_point: POINT,
    ) {
        let data_ptr = &mut self.widgets[index] as *mut DesktopWidget;
        let state = self.widgets[index].selected as i32 * 2;
        let bounds = self.widgets[index].bounds;
        let widget_id = self.widgets[index].id.clone();
        // Expose this widget's resolved appearance to every `resolved_personalization`
        // / `is_light_content_theme` call made while its content is painted.
        *self.active_style_widget.borrow_mut() = Some(widget_id);
        for instance in &mut self.widget_instances {
            if instance.widget_data() != Some(data_ptr) {
                continue;
            }
            if let WidgetInstance::LuaScript(script) = &mut **instance {
                // Lua 组件没有 WidgetContainer：旧版通过 `LuaScript::Draw` 自行绘制
                // 背景、裁剪、脚本内容与标题栏，必须走 `draw_script`（`Item::draw`
                // 对 LuaScript 是空实现，直接调用会导致组件添加后完全不可见）。
                script.draw_script(context, bounds, state);
            } else if let Some(container_ptr) = instance.container_ptr() {
                // SAFETY: the instance lives in `widget_instances` for the
                // whole rebuild generation.
                let container = unsafe { &mut *container_ptr };
                // 旧版对桌面组件只调 `WidgetContainer::DrawChrome`（内容在内部按圆角
                // 裁剪绘制）；`DrawContents` 仅用于 Dock。多调一次会把滚动视口外的
                // slot 以未裁剪的方式再画一遍，内容就会溢出组件面板。
                container.draw_chrome(context, mouse_point);
            } else {
                // SAFETY: drawing into the frame's device context.
                Item::draw(&mut **instance, context, bounds, state);
            }
            break;
        }
        *self.active_style_widget.borrow_mut() = None;
    }

    /// Legacy `IsPointOverWidgetChrome` for the ported widget chrome.
    pub(crate) fn is_point_over_widget_chrome(&self, pt: POINT) -> bool {
        if pt.x == i32::MIN && pt.y == i32::MIN {
            return false;
        }
        for widget in &self.widgets {
            if is_rect_empty(&widget.bounds) {
                continue;
            }
            let frame = self.get_standalone_widget_frame_rect(widget);
            if point_in_rect(&frame, pt) {
                return true;
            }
        }
        false
    }

    /// Legacy `DrawDynamicOverlays`.
    /// Applies the popup opening animation transform around the popup rect.
    fn begin_popup_animation_transform(
        &self,
        context: &ID2D1DeviceContext,
        popup: RECT,
    ) -> Option<Matrix3x2> {
        let animation = self.popup_animation.get_visual();
        if !animation.visible || animation.progress >= 1.0 {
            return None;
        }
        let mut previous = Matrix3x2::identity();
        // SAFETY: reads the current D2D transform.
        unsafe { context.GetTransform(&mut previous) };
        let mut origin = (
            (popup.left + popup.right) as f32 * 0.5,
            (popup.top + popup.bottom) as f32 * 0.5,
        );
        if self.popup_has_anchor {
            origin.0 =
                (self.popup_anchor_point.x as f32).clamp(popup.left as f32, popup.right as f32);
            origin.1 =
                (self.popup_anchor_point.y as f32).clamp(popup.top as f32, popup.bottom as f32);
        }
        let transform =
            crate::app::app_popup_render::scale_about_origin(origin, animation.scale, &previous);
        // SAFETY: applies the popup transform for the caller's scope.
        unsafe { context.SetTransform(&transform) };
        Some(previous)
    }

    fn widget_content_viewport(&self, instance_index: usize) -> RECT {
        match &*self.widget_instances[instance_index] {
            WidgetInstance::Collection(widget) => widget.content_viewport_rect(),
            WidgetInstance::CollectionGroup(widget) => widget.content_viewport_rect(),
            WidgetInstance::FileGroup(widget) => widget.content_viewport_rect(),
            WidgetInstance::FileCategories(widget) => widget.content_viewport_rect(),
            WidgetInstance::FolderMapping(widget) => widget.content_viewport_rect(),
            WidgetInstance::LuaScript(_) | WidgetInstance::Guide(_) => RECT::default(),
        }
    }

    fn widget_instance_for_container_data(&self, data: *mut DesktopWidget) -> Option<usize> {
        let widget_index = self.widget_index_for_data_ptr(data)?;
        self.widget_instance_index_for_data(widget_index)
    }

    /// Legacy `drawDropPreviewLayer`.
    unsafe fn draw_drop_preview_layer(
        &mut self,
        context: &ID2D1DeviceContext,
        hidden_mode: bool,
        popup_layer: bool,
    ) {
        let Some(target_container) = self.drag_session.target_container() else {
            return;
        };
        let target_slot = self.drag_session.target_slot();
        let target_region = self.drag_session.target_region();
        // OLE external drags join the activity check through the controller.
        if !(self.drag_session.is_active() || self.drag_drop_controller.is_external_drag_active())
            || (hidden_mode && !self.is_retained_container(target_container))
            || target_region == HitRegion::None
        {
            return;
        }

        let popup_target = self.get_open_popup_widget().is_some_and(|widget| {
            let widget_ptr = widget as *const DesktopWidget as *mut DesktopWidget;
            self.widget_data_for_container(target_container)
                .is_some_and(|data| std::ptr::eq(data, widget_ptr))
        }) && target_slot.is_some()
            && {
                let popup_slot = self
                    .popup_drag_target_slot
                    .as_ref()
                    .map(|slot| slot.as_ref() as *const Slot as *mut Slot);
                target_slot == popup_slot
            };
        if popup_drag_rules::resolve_drop_preview_layer(popup_target)
            != if popup_layer {
                DropPreviewLayer::Popup
            } else {
                DropPreviewLayer::Background
            }
        {
            return;
        }

        let target_widget_data = self.widget_data_for_container(target_container);
        let target_widget_type = target_widget_data.map(|data| {
            // SAFETY: widget data lives in the app-owned model.
            unsafe { (*data).widget_type }
        });
        let target_instance =
            target_widget_data.and_then(|data| self.widget_instance_for_container_data(data));
        let source_list = self.drag_session.source_list();
        let group_entry_target = target_widget_type.is_some_and(|widget_type| {
            (source_list.has_collection_group_entries
                && widget_type == DesktopWidgetType::CollectionGroup)
                || (source_list.uses_file_group_source_insertion()
                    && widget_type == DesktopWidgetType::FileGroup)
        });

        let mut clip_viewport = RECT::default();
        let mut popup_target_rect = RECT::default();
        if popup_target {
            if let Some(open_widget) = self.get_open_popup_widget() {
                let popup = self.get_collection_popup_rect(open_widget);
                popup_target_rect = popup;
                clip_viewport = popup_drag_rules::expand_insertion_clip_horizontally(
                    Self::get_collection_popup_content_rect(popup),
                    popup,
                    COLLECTION_POPUP_GAP_X / 2 + 2,
                );
            }
        } else if let Some(instance_index) = target_instance {
            if !group_entry_target {
                let body_rect = self.widget_instances[instance_index]
                    .widget_container_ref()
                    .map(crate::widgets::widget_base::WidgetContainer::body_rect)
                    .unwrap_or_default();
                if target_widget_type == Some(DesktopWidgetType::Collection)
                    && !target_widget_data.is_some_and(|data| {
                        // SAFETY: widget data lives in the app-owned model.
                        unsafe { (*data).scroll_container_mode }
                    })
                {
                    // Collection widgets keep the default empty clip viewport.
                } else {
                    let mut viewport = self.widget_content_viewport(instance_index);
                    viewport.left = body_rect.left;
                    viewport.right = body_rect.right;
                    clip_viewport = viewport;
                }
            }
        }

        let previous_transform = if popup_target {
            self.begin_popup_animation_transform(context, popup_target_rect)
        } else {
            None
        };
        let clipped = !is_rect_empty(&clip_viewport);
        if clipped {
            let clip = D2D_RECT_F {
                left: clip_viewport.left as f32,
                top: clip_viewport.top as f32,
                right: clip_viewport.right as f32,
                bottom: clip_viewport.bottom as f32,
            };
            // SAFETY: paired with `PopAxisAlignedClip` below.
            unsafe { context.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        }

        let render_target = windows::core::Interface::cast::<ID2D1RenderTarget>(context).ok();
        if let Some(slot) = target_slot {
            if target_region == HitRegion::Handoff {
                // SAFETY: the session target slot lives in the runtime tree.
                let bounds = unsafe { (*slot).bounds() };
                if let Some(render_target) = render_target.as_ref() {
                    self.draw_d2d_rounded_rectangle_stroke_impl(
                        render_target,
                        bounds,
                        6.0,
                        color(0.20, 0.80, 0.40, 0.15),
                        color(0.20, 0.80, 0.40, 0.60),
                        2.0,
                    );
                }
            } else if popup_target
                && matches!(target_region, HitRegion::SortBefore | HitRegion::SortAfter)
            {
                // SAFETY: the popup-owned slot lives while the popup is open.
                unsafe {
                    (*slot).draw_drop_indicator(
                        context,
                        target_region,
                        COLLECTION_POPUP_GAP_X as f32 * 0.5,
                    );
                }
            } else {
                // SAFETY: the target container lives in the runtime tree.
                unsafe {
                    (*target_container).draw_drop_preview(context, slot, target_region);
                }
            }
        } else {
            // SAFETY: the target container lives in the runtime tree.
            unsafe {
                (*target_container).draw_drop_preview(context, std::ptr::null_mut(), target_region);
            }
        }

        if clipped {
            // SAFETY: paired with the push above.
            unsafe { context.PopAxisAlignedClip() };
        }
        if let Some(previous) = previous_transform {
            // SAFETY: restores the transform captured above.
            unsafe { context.SetTransform(&previous) };
        }
    }

    /// Widget drag/resize preview and the below-popup drop preview layer.
    ///
    /// # Safety
    /// `context` must be the frame's live D2D device context.
    pub(crate) unsafe fn draw_dynamic_preview_layers(
        &mut self,
        context: &ID2D1DeviceContext,
        hidden_mode: bool,
    ) {
        let Ok(render_target) = windows::core::Interface::cast::<ID2D1RenderTarget>(context) else {
            return;
        };

        if matches!(
            self.widget_action,
            WidgetAction::Move | WidgetAction::Resize
        ) && self.mouse_down_widget_index < self.widgets.len()
        {
            let target_index = self.widget_collection_group_target_index;
            if self.widget_action == WidgetAction::Move
                && target_index < self.widgets.len()
                && matches!(
                    self.widgets[target_index].widget_type,
                    DesktopWidgetType::CollectionGroup | DesktopWidgetType::FileGroup
                )
            {
                let mut target = self.widgets[target_index].bounds;
                if let Some(instance_index) = self.widget_instance_index_for_data(target_index) {
                    if let Some(container) =
                        self.widget_instances[instance_index].widget_container_ref()
                    {
                        target = container.frame_rect();
                    }
                }
                let cell_scale = self.widgets[target_index].cell_scale;
                let padding = crate::utils::scale_widget_cu(3.0, cell_scale);
                target.left -= padding;
                target.top -= padding;
                target.right += padding;
                target.bottom += padding;
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    &render_target,
                    target,
                    crate::utils::scale_widget_cu(10.0, cell_scale) as f32,
                    color(1.0, 0.72, 0.12, 0.14),
                    color(1.0, 0.72, 0.12, 0.92),
                    crate::utils::scale_widget_cu(2.5, cell_scale) as f32,
                );
            } else if self.widget_dock_target {
                if self.widget_dock_target_container < self.dock_container_ptrs.len() {
                    let dock = self.dock_container_ptrs[self.widget_dock_target_container]
                        as *mut crate::core::dock::DockContainer;
                    // SAFETY: dock containers live in the runtime tree.
                    unsafe {
                        (*dock).draw_insertion_preview(context, self.widget_dock_insert_index);
                    }
                }
            } else {
                let cell = self.widget_preview_cell.clone();
                let span = self.widget_preview_span;
                let preview_bounds = if self.compact_item_grid_active() {
                    crate::app::grid_geometry::get_compact_widget_grid_rect(
                        &self.grid_pages,
                        &cell,
                        span,
                        1.0,
                    )
                } else {
                    crate::app::grid_geometry::get_grid_rect(&self.grid_pages, &cell, span)
                };

                let mut widget_conflict = false;
                for (index, widget) in self.widgets.iter().enumerate() {
                    if index == self.mouse_down_widget_index {
                        continue;
                    }
                    if !crate::widgets::collection_group_rules::should_occupy_desktop_grid(
                        self.is_grouped_widget(widget),
                    ) {
                        continue;
                    }
                    if widget.grid_cell.page_id != cell.page_id {
                        continue;
                    }
                    if cell.column + span.columns <= widget.grid_cell.column {
                        continue;
                    }
                    if widget.grid_cell.column + widget.grid_span.columns <= cell.column {
                        continue;
                    }
                    if cell.row + span.rows <= widget.grid_cell.row {
                        continue;
                    }
                    if widget.grid_cell.row + widget.grid_span.rows <= cell.row {
                        continue;
                    }
                    widget_conflict = true;
                    break;
                }

                let ok = !widget_conflict && !cell.page_id.is_empty();
                let (fill, border) = if ok {
                    (color(0.39, 0.66, 1.0, 0.15), color(0.39, 0.66, 1.0, 0.75))
                } else {
                    (color(1.0, 0.30, 0.30, 0.18), color(1.0, 0.25, 0.25, 0.85))
                };
                self.draw_d2d_rounded_rectangle_stroke_impl(
                    &render_target,
                    preview_bounds,
                    8.0,
                    fill,
                    border,
                    2.0,
                );
            }
        }

        // SAFETY: forwarding the frame's live context.
        unsafe { self.draw_drop_preview_layer(context, hidden_mode, false) };
    }

    /// Draws the popup-layer drop preview after the popup itself.
    ///
    /// # Safety
    /// `context` must be the frame's live D2D device context.
    pub(crate) unsafe fn draw_popup_drop_preview_layer(
        &mut self,
        context: &ID2D1DeviceContext,
        hidden_mode: bool,
    ) {
        // SAFETY: forwarding the frame's live context.
        unsafe { self.draw_drop_preview_layer(context, hidden_mode, true) };
    }

    /// Draws the open popup when it belongs to the surface being rendered.
    ///
    /// # Safety
    /// `context` must be the frame's live D2D device context.
    pub(crate) unsafe fn draw_popup_overlay_if_on_surface(
        &mut self,
        context: &ID2D1DeviceContext,
        hidden_mode: bool,
    ) {
        let popup_belongs_to_current_surface = if self.rendering_floating_dock {
            self.popup_anchored_to_dock && self.floating_dock_visible
        } else {
            !(self.popup_anchored_to_dock && self.floating_dock_desktop_copy_suppressed)
        };
        if popup_belongs_to_current_surface
            && (!hidden_mode || self.is_open_popup_retained())
            && self.get_open_popup_widget().is_some()
        {
            let suppress_popup_hover = self.suppress_desktop_widget_drag_targets();
            let saved_mouse_point = self.last_mouse_point;
            if suppress_popup_hover {
                self.last_mouse_point = POINT {
                    x: i32::MIN,
                    y: i32::MIN,
                };
            }
            // SAFETY: drawing onto the frame's live D2D context.
            unsafe { self.draw_collection_popup(context, true) };
            if suppress_popup_hover {
                self.last_mouse_point = saved_mouse_point;
            }
        }
    }

    pub(crate) unsafe fn draw_dynamic_overlays(
        &mut self,
        context: &ID2D1DeviceContext,
        hidden_mode: bool,
    ) {
        // Dragged items at offset.
        if self.drag_session.is_active() && !self.drag_session.items().is_empty() {
            let current = self.drag_session.current_point();
            let drag_items: Vec<*mut dyn Item> = self.drag_session.items().to_vec();
            for (item_index, item) in drag_items.into_iter().enumerate() {
                if item.is_null() {
                    continue;
                }
                // SAFETY: drag items point into the live runtime tree.
                let item_ref = unsafe { &mut *item };
                let bounds = item_ref.bounds();
                if is_rect_empty(&bounds) {
                    continue;
                }
                let dragged_bounds = self
                    .drag_session
                    .resolve_dragged_bounds(item_index, bounds, current);
                item_ref.draw(context, dragged_bounds, 3);
            }
        }

        if self.marquee_active {
            if !self.marquee_dock_folder_popup && self.marquee_widget_index >= self.widgets.len() {
                for item in &mut self.items_oo {
                    if item.kind() != ItemKind::DesktopIcon {
                        continue;
                    }
                    let Some(icon) = (item.as_mut() as *mut dyn Item
                        as *mut crate::core::item::DesktopIcon)
                        .as_mut()
                    else {
                        continue;
                    };
                    let desktop_item = icon.desktop_item();
                    if desktop_item.is_null() {
                        continue;
                    }
                    // SAFETY: desktop items live in the app-owned model.
                    let data = unsafe { &*desktop_item };
                    if !data.selected || is_rect_empty(&data.bounds) {
                        continue;
                    }
                    // SAFETY: drawing into the frame's device context.
                    icon.draw(context, data.bounds, 2);
                }
            }
            let marquee_rect = self.marquee_rect;
            let fill = color(0.39, 0.66, 1.0, 0.20);
            let stroke = color(0.25, 0.55, 0.95, 0.75);
            if self.marquee_dock_folder_popup || self.marquee_widget_index < self.widgets.len() {
                let viewport = self.get_marquee_viewport_rect();
                let popup_marquee = self.marquee_dock_folder_popup
                    || (self.popup_widget_index < self.widgets.len()
                        && self.marquee_widget_index == self.popup_widget_index);
                let previous_transform = if popup_marquee {
                    self.begin_popup_animation_transform(context, self.popup_rect)
                } else {
                    None
                };
                let clip = D2D_RECT_F {
                    left: viewport.left as f32,
                    top: viewport.top as f32,
                    right: viewport.right as f32,
                    bottom: viewport.bottom as f32,
                };
                // SAFETY: paired with `PopAxisAlignedClip` below.
                unsafe { context.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
                if marquee_rect.right > marquee_rect.left && marquee_rect.bottom > marquee_rect.top
                {
                    self.draw_d2d_rounded_rectangle_impl(context, marquee_rect, 0.0, fill, stroke);
                }
                // SAFETY: matches the push above.
                unsafe { context.PopAxisAlignedClip() };
                if let Some(previous) = previous_transform {
                    // SAFETY: restores the transform captured above.
                    unsafe { context.SetTransform(&previous) };
                }
            } else if marquee_rect.right > marquee_rect.left
                && marquee_rect.bottom > marquee_rect.top
            {
                self.draw_d2d_rounded_rectangle_impl(context, marquee_rect, 0.0, fill, stroke);
            }
            let _ = D2D1_ANTIALIAS_MODE_PER_PRIMITIVE;
        }

        if !hidden_mode && !self.rendering_floating_dock {
            self.draw_widget_drop_settle_overlays(context, hidden_mode);
            unsafe { self.draw_page_nav_buttons(context) };
            unsafe { self.draw_page_notify(context, true) };
        }
    }
}
