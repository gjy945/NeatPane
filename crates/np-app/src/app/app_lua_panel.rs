//! Port of the legacy `src/app/app_lua_panel.cpp`.
//!
//! Lua widget panel lifecycle: open/close transitions, animation cache and
//! engine notifications.

use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;

use crate::app::desktop_app::DesktopApp;
use crate::ui_animation_scheduler::UiAnimationScheduler;
use crate::widget_engine::LuaWidgetPanelRequest;

fn animation_now_milliseconds() -> u64 {
    UiAnimationScheduler::monotonic_milliseconds().max(0.0) as u64
}

fn pt_in_rect(rect: &windows::Win32::Foundation::RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

impl DesktopApp {
    /// Legacy `OpenLuaWidgetPanel`.
    pub(crate) fn open_lua_widget_panel(&mut self, request: &LuaWidgetPanelRequest) {
        if request.widget_id.is_empty() {
            return;
        }
        if !self.lua_widget_panel_request.widget_id.is_empty() {
            if self.lua_widget_panel_request.widget_id == request.widget_id
                && self.lua_widget_panel_animation.is_closing()
            {
                self.lua_widget_panel_request = request.clone();
                if crate::dock_launch_animation::system_animations_enabled() {
                    self.lua_widget_panel_animation
                        .open(animation_now_milliseconds());
                    if !self.start_lua_widget_panel_composition_animation() {
                        let _ = self.update_lua_widget_panel_composition_animation(false);
                        self.ensure_ui_animation_frame();
                    }
                } else {
                    self.lua_widget_panel_animation.show_immediately();
                    self.reset_lua_widget_panel_animation_cache();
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
            self.finalize_close_lua_widget_panel();
        }
        self.lua_widget_panel_request = request.clone();
        self.lua_widget_panel_anchor_point = self.last_mouse_point;
        if let Some(source) = self
            .widgets
            .iter()
            .find(|widget| widget.id == request.widget_id)
        {
            let source_rect = self.get_standalone_widget_frame_rect(source);
            if !pt_in_rect(&source_rect, self.lua_widget_panel_anchor_point) {
                self.lua_widget_panel_anchor_point = POINT {
                    x: (source_rect.left + source_rect.right) / 2,
                    y: (source_rect.top + source_rect.bottom) / 2,
                };
            }
        }
        self.lua_widget_panel_snap.borrow_mut().reset();
        self.lua_widget_panel_rect = self.get_lua_widget_panel_rect();
        self.lua_widget_panel_mouse_down = false;
        self.lua_widget_panel_animation.reset_hidden();
        let animate = crate::dock_launch_animation::system_animations_enabled();
        if animate {
            self.lua_widget_panel_animation
                .open(animation_now_milliseconds());
        } else {
            self.lua_widget_panel_animation.show_immediately();
        }
        if let Some(engine) = self.widget_engine.as_mut() {
            engine.invoke_mouse_event(&request.widget_id, "onPanelOpened", 0, 0, 0, 0);
        }
        self.prepare_lua_widget_panel_animation_cache();
        if animate {
            if !self.start_lua_widget_panel_composition_animation() {
                let _ = self.update_lua_widget_panel_composition_animation(false);
                self.ensure_ui_animation_frame();
            }
        } else {
            self.reset_lua_widget_panel_animation_cache();
        }
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    /// Legacy `FinalizeCloseLuaWidgetPanel`.
    pub(crate) fn finalize_close_lua_widget_panel(&mut self) {
        let closing_id = self.lua_widget_panel_request.widget_id.clone();
        if !closing_id.is_empty() {
            if let Some(engine) = self.widget_engine.as_mut() {
                engine.invoke_mouse_event(&closing_id, "onPanelClosed", 0, 0, 0, 0);
            }
        }
        self.lua_widget_panel_animation.reset_hidden();
        self.reset_lua_widget_panel_animation_cache();
        self.lua_widget_panel_request = LuaWidgetPanelRequest::default();
        self.lua_widget_panel_rect = windows::Win32::Foundation::RECT::default();
        self.lua_widget_panel_snap.borrow_mut().reset();
        self.lua_widget_panel_anchor_point = POINT::default();
        self.lua_widget_panel_mouse_down = false;
        // SAFETY: releases any mouse capture held by the panel drag.
        unsafe {
            let _ = ReleaseCapture();
        }
        // SAFETY: parks the IME at the host input position.
        unsafe { self.update_host_input_ime_position() };
        if !self.hwnd.0.is_null()
            && unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool()
            }
        {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    /// Legacy `CloseLuaWidgetPanel`.
    pub(crate) fn close_lua_widget_panel(&mut self, widget_id: &str, _reason: &str) {
        if self.lua_widget_panel_request.widget_id.is_empty()
            || (!widget_id.is_empty() && widget_id != self.lua_widget_panel_request.widget_id)
        {
            return;
        }
        if self.lua_widget_panel_animation.is_closing() {
            return;
        }
        if let Some(engine) = self.widget_engine.as_mut() {
            engine.blur_host_input(false);
        }
        self.lua_widget_panel_mouse_down = false;
        // SAFETY: releases any mouse capture held by the panel drag.
        unsafe {
            let _ = ReleaseCapture();
        }
        // SAFETY: parks the IME at the host input position.
        unsafe { self.update_host_input_ime_position() };
        self.prepare_lua_widget_panel_animation_cache();
        if !crate::dock_launch_animation::system_animations_enabled() {
            self.finalize_close_lua_widget_panel();
            return;
        }
        if self.lua_widget_panel_animation_overlay.active {
            self.clear_desktop_behind_composition_animation(
                self.lua_widget_panel_animation_cache_rect,
            );
        }
        self.lua_widget_panel_animation
            .close(animation_now_milliseconds());
        if self.lua_widget_panel_animation.is_hidden() {
            self.finalize_close_lua_widget_panel();
            return;
        }
        if !self.start_lua_widget_panel_composition_animation() {
            let _ = self.update_lua_widget_panel_composition_animation(false);
            self.ensure_ui_animation_frame();
        }
        if !self.hwnd.0.is_null() {
            // SAFETY: plain invalidation of the overlay window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }
}
