//! Port of the legacy `src/app/app_scene_render.cpp`.
//!
//! Static desktop scene composition and the dynamic overlay pass. Popup and
//! Lua-panel layers land together with their subsystems; the layers ported so
//! far are desktop icons, widgets, the dock, dragged items and the marquee.

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
};

use crate::app::app_host::rect_intersects;
use crate::app::desktop_app::{DesktopApp, WidgetAction};
use crate::core::item::{Item, ItemKind};
use crate::widget_visibility_rules::should_render_widget;
use crate::types::DesktopWidget;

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
            if matches!(self.widget_action, WidgetAction::Move | WidgetAction::Resize)
                && self.mouse_down_widget_index == index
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
                false,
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
        for instance in &mut self.widget_instances {
            if instance.widget_data() != Some(data_ptr) {
                continue;
            }
            if let Some(container_ptr) = instance.container_ptr() {
                // SAFETY: the instance lives in `widget_instances` for the
                // whole rebuild generation.
                let container = unsafe { &mut *container_ptr };
                container.draw_chrome(context, mouse_point);
                container.draw_contents(context);
            } else {
                // SAFETY: drawing into the frame's device context.
                Item::draw(&mut **instance, context, bounds, state);
            }
            return;
        }
    }

    /// Legacy `IsPointOverWidgetChrome` for the ported widget chrome.
    fn is_point_over_widget_chrome(&self, pt: POINT) -> bool {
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
            if !self.marquee_dock_folder_popup && self.marquee_widget_index >= self.widgets.len()
            {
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
            if marquee_rect.right > marquee_rect.left && marquee_rect.bottom > marquee_rect.top {
                self.draw_d2d_rounded_rectangle_impl(
                    context,
                    marquee_rect,
                    0.0,
                    fill,
                    stroke,
                );
            }
            let _ = D2D1_ANTIALIAS_MODE_PER_PRIMITIVE;
        }

        if !hidden_mode && !self.rendering_floating_dock {
            unsafe { self.draw_page_nav_buttons(context) };
            unsafe { self.draw_page_notify(context) };
        }
    }
}
