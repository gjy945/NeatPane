//! Port of the legacy `src/app/app_scroll_interaction.cpp`.

use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::Graphics::Gdi::ScreenToClient;

use crate::app::desktop_app::DesktopApp;
use crate::core::drop_model::DropAction;
use crate::types::DesktopWidgetType;
use crate::utils::is_rect_empty_rect;
use crate::widgets::widget_base::WidgetInstance;

fn point_inside_rect(rect: &windows::Win32::Foundation::RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

/// Legacy `GET_WHEEL_DELTA_WPARAM`.
fn wheel_delta(wparam: usize) -> i32 {
    ((wparam >> 16) & 0xFFFF) as u16 as i16 as i32
}

fn point_from_lparam(lparam: isize) -> POINT {
    let x = (lparam as u32 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lparam as u32 >> 16) & 0xFFFF) as u16 as i16 as i32;
    POINT { x, y }
}

impl DesktopApp {
    fn invalidate_scroll_window(&self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the app-owned overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn widget_max_scroll_offset(&mut self, widget_index: usize) -> i32 {
        let Some(instance_index) = self.widget_instance_index_for_data(widget_index) else {
            return 0;
        };
        match &mut *self.widget_instances[instance_index] {
            WidgetInstance::Collection(widget) => widget.scroll_max_offset(),
            WidgetInstance::CollectionGroup(widget) => widget.max_scroll_offset(),
            WidgetInstance::FileGroup(widget) => widget.max_scroll_offset(),
            WidgetInstance::FileCategories(widget) => widget.max_scroll_offset(),
            WidgetInstance::FolderMapping(widget) => widget.max_scroll_offset(),
            WidgetInstance::LuaScript(_) | WidgetInstance::Guide(_) => 0,
        }
    }

    fn widget_try_scroll_tabs(&mut self, widget_index: usize, point: POINT, delta: i32) -> bool {
        let Some(instance_index) = self.widget_instance_index_for_data(widget_index) else {
            return false;
        };
        match &mut *self.widget_instances[instance_index] {
            WidgetInstance::CollectionGroup(widget) => widget.try_scroll_tabs(point, delta),
            WidgetInstance::FileGroup(widget) => widget.try_scroll_tabs(point, delta),
            WidgetInstance::FileCategories(widget) => widget.try_scroll_tabs(point, delta),
            WidgetInstance::FolderMapping(widget) => widget.try_scroll_tabs(point, delta),
            WidgetInstance::Collection(_)
            | WidgetInstance::LuaScript(_)
            | WidgetInstance::Guide(_) => false,
        }
    }

    fn widget_invalidate_scroll(&mut self, widget_index: usize) {
        let Some(instance_index) = self.widget_instance_index_for_data(widget_index) else {
            return;
        };
        match &mut *self.widget_instances[instance_index] {
            WidgetInstance::FileGroup(widget) => widget.invalidate_hosted_view(),
            WidgetInstance::CollectionGroup(widget) => widget.scrolling.container.invalidate_slots(),
            WidgetInstance::FileCategories(widget) => widget.scrolling.container.invalidate_slots(),
            WidgetInstance::FolderMapping(widget) => widget.scrolling.container.invalidate_slots(),
            WidgetInstance::Collection(widget) => widget.scrolling.container.invalidate_slots(),
            WidgetInstance::LuaScript(_) | WidgetInstance::Guide(_) => {}
        }
    }

    /// Refreshes the drag target after a scroll (legacy `refreshDragAfterScroll`).
    pub(crate) fn refresh_drag_after_scroll(&mut self, point: POINT, mods: i32) {
        if !self.drag_session.is_active() {
            return;
        }
        self.refresh_drag_target_at(point, mods);
        self.invalidate_drag_static_scene();
    }

    /// Legacy `OnMouseWheel`.
    pub(crate) unsafe fn on_mouse_wheel(&mut self, wparam: usize, lparam: isize) {
        // `renameController_.BlocksScrolling()` returns once the rename suite
        // wires the controller into the app.

        let mut point = point_from_lparam(lparam);
        // SAFETY: the overlay window is owned by this thread.
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut point);
        }
        let mut mods = 0;
        // SAFETY: plain key-state queries.
        unsafe {
            if (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 {
                mods |= 0x0008;
            }
            if (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 {
                mods |= 0x0020;
            }
            if (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 {
                mods |= 0x0004;
            }
        }
        if self.drag_session.is_active() {
            let default_action = if self.drag_drop_controller.is_external_drag_active() {
                DropAction::Copy
            } else {
                DropAction::Move
            };
            self.drag_session
                .update_action_from_mods(mods, default_action);
        }

        let delta = wheel_delta(wparam);

        if !self.lua_widget_panel_request.widget_id.is_empty()
            && self.lua_widget_panel_animation.is_interactive()
        {
            let content = self.get_lua_widget_panel_content_rect();
            if point_inside_rect(&content, point) {
                let widget_id = self.lua_widget_panel_request.widget_id.clone();
                let local_x = point.x - content.left;
                let local_y = point.y - content.top;
                if let Some(engine) = self.widget_engine.as_mut() {
                    let handled =
                        engine.handle_host_ui_pointer(&widget_id, local_x, local_y, delta, true);
                    if !handled {
                        engine.invoke_mouse_event(
                            &widget_id,
                            "onPanelWheel",
                            local_x,
                            local_y,
                            0,
                            delta,
                        );
                    }
                }
                // SAFETY: parks the IME at the host input position.
                unsafe { self.update_host_input_ime_position() };
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the overlay window.
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(self.hwnd),
                            None,
                            false,
                        );
                    }
                }
            }
            return;
        }

        if self.quick_navigation_open {
            let overlay = self.quick_navigation_rect;
            if point_inside_rect(&overlay, point) {
                if self.quick_navigation_initial_jump_open {
                    self.invalidate_quick_navigation_window(true);
                    return;
                }
                let tabs = self.get_quick_navigation_tabs_rect(overlay);
                if self.get_quick_navigation_effective_search_text().is_empty()
                    && point_inside_rect(&tabs, point)
                {
                    if point.x >= self.get_quick_navigation_tabs_start(overlay) {
                        let max_tab_scroll =
                            self.get_quick_navigation_max_tab_scroll_offset(overlay);
                        self.quick_navigation_tab_scroll_offset =
                            (self.quick_navigation_tab_scroll_offset - delta / 2)
                                .clamp(0, max_tab_scroll);
                    }
                } else {
                    let max_scroll = self.get_quick_navigation_max_scroll_offset(overlay);
                    self.quick_navigation_scroll_offset =
                        (self.quick_navigation_scroll_offset - delta / 2).clamp(0, max_scroll);
                }
                self.invalidate_quick_navigation_window(true);
                return;
            }
        }

        // Lua widget wheel: host scroll controls first, then `onWheel`.
        if let Some(widget_index) = self.hit_test_standalone_widget_index(point) {
            if self.widgets[widget_index].widget_type == crate::types::DesktopWidgetType::LuaScript
                && self.hit_test_standalone_widget(widget_index, point)
                    == crate::widgets::widget_base::WidgetHit::Content
            {
                let widget = self.widgets[widget_index].clone();
                let frame = self.get_standalone_widget_frame_rect(&widget);
                let local_x = point.x - frame.left;
                let local_y = point.y - frame.top;
                if let Some(engine) = self.widget_engine.as_mut() {
                    engine.ensure_widget_loaded(&widget.id, &widget.package_id);
                }
                let handled = self.widget_engine.as_mut().is_some_and(|engine| {
                    engine.handle_host_ui_pointer(&widget.id, local_x, local_y, delta, true)
                });
                if handled {
                    // SAFETY: parks the IME at the host input position.
                    unsafe { self.update_host_input_ime_position() };
                } else if let Some(engine) = self.widget_engine.as_mut() {
                    engine.invoke_mouse_event(
                        &widget.id,
                        "onWheel",
                        local_x,
                        local_y,
                        0,
                        delta,
                    );
                }
                if !self.hwnd.0.is_null() {
                    // SAFETY: plain invalidation of the overlay window.
                    unsafe {
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(self.hwnd),
                            None,
                            false,
                        );
                    }
                }
                return;
            }
        }

        // Dock wheel scrolling.
        let dock = self.get_dock_container_at_point(point);
        if let Some(dock) = dock {
            if !dock.is_null() {
                // SAFETY: dock containers live in the app-owned runtime tree.
                let dock_ref = unsafe { &mut *dock };
                if dock_ref.scroll_by_wheel_delta(point, delta) {
                    self.refresh_drag_after_scroll(point, mods);
                    self.invalidate_scroll_window();
                    return;
                }
            }
        }

        // Open collection popup wheel scrolling.
        if let Some(popup_widget) = self.get_open_popup_widget().cloned() {
            if self.is_collection_popup_interactive()
                && (!self.desktop_icons_hidden || self.is_open_popup_retained())
            {
                let popup = self.get_collection_popup_rect(&popup_widget);
                if point_inside_rect(&popup, point) {
                    let max_scroll =
                        self.get_collection_popup_max_scroll_offset(&popup_widget, popup);
                    self.popup_scroll_offset =
                        (self.popup_scroll_offset - delta / 2).clamp(0, max_scroll);
                    if self.marquee_active
                        && self.popup_widget_index < self.widgets.len()
                        && self.marquee_widget_index == self.popup_widget_index
                    {
                        self.update_marquee_selection(point);
                    }
                    self.refresh_drag_after_scroll(point, mods);
                    self.invalidate_scroll_window();
                    return;
                }
            }
        }

        // Scroll widgets with overflow content.
        let container_count = self.widget_container_ptrs.len();
        for index in 0..container_count {
            let container_ptr = self.widget_container_ptrs[index];
            if container_ptr.is_null() {
                continue;
            }
            let Some(widget_data) = self
                .container_widget_data
                .get(&((container_ptr as *mut ()) as usize))
                .copied()
            else {
                continue;
            };
            if widget_data.is_null() {
                continue;
            }
            let Some(widget_index) = self
                .widgets
                .iter()
                .position(|widget| std::ptr::eq(widget, widget_data))
            else {
                continue;
            };
            if self.desktop_icons_hidden && !self.widgets[widget_index].keep_when_desktop_hidden {
                continue;
            }
            let Some(instance_index) = self.widget_instance_index_for_data(widget_index) else {
                continue;
            };
            let frame = self.widget_instances[instance_index]
                .widget_container_ref()
                .map_or(windows::Win32::Foundation::RECT::default(), crate::widgets::widget_base::WidgetContainer::frame_rect);
            if is_rect_empty_rect(&frame) || !point_inside_rect(&frame, point) {
                continue;
            }

            let widget_type = self.widgets[widget_index].widget_type;
            if matches!(
                widget_type,
                DesktopWidgetType::FileCategories
                    | DesktopWidgetType::FolderMapping
                    | DesktopWidgetType::CollectionGroup
                    | DesktopWidgetType::FileGroup
            ) && self.widget_try_scroll_tabs(widget_index, point, delta)
            {
                self.refresh_drag_after_scroll(point, mods);
                self.save_layout_slots();
                self.invalidate_scroll_window();
                return;
            }

            let max_scroll = self.widget_max_scroll_offset(widget_index);
            if max_scroll <= 0 {
                continue;
            }
            self.widgets[widget_index].scroll_offset =
                (self.widgets[widget_index].scroll_offset - delta / 2).clamp(0, max_scroll);
            self.widget_invalidate_scroll(widget_index);
            if self.marquee_active && self.marquee_widget_index == widget_index {
                self.update_marquee_selection(point);
            }
            if self
                .mouse_down_hit_container
                .is_some_and(|hit| std::ptr::addr_eq(hit, container_ptr))
            {
                self.mouse_down_hit_container = None;
            }
            self.refresh_drag_after_scroll(point, mods);
            self.save_layout_slots();
            self.invalidate_scroll_window();
            return;
        }
    }
}
