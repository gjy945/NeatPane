//! Port of the legacy `app_animation_scheduler.cpp` module. Only the popup
//! track exists so far; the Lua panel, quick-navigation, Dock bounce, page
//! notify and pointer-recovery tracks land with their own modules.

use windows::Win32::Graphics::Gdi::InvalidateRect;

use crate::app::desktop_app::DesktopApp;
use crate::ui_animation_scheduler::UiAnimationSurface;

impl DesktopApp {
    /// Legacy `EnsureUiAnimationFrame`.
    pub(crate) fn ensure_ui_animation_frame(&mut self) {
        self.ensure_popup_animation_frame();
        self.ensure_lua_widget_panel_animation_frame();
        self.ensure_quick_navigation_animation_frame();
        self.ensure_pointer_recovery_frame();
        self.ensure_dock_bounce_animation_frame();
        self.ensure_page_notify_animation_frame();
    }

    /// Lua widget panel track of legacy `EnsureUiAnimationFrame`.
    fn ensure_lua_widget_panel_animation_frame(&mut self) {
        if self.lua_widget_panel_animation_frame_token != 0
            || !self.lua_widget_panel_animation.is_animating()
            || self.lua_widget_panel_animation_compositor_driven
        {
            return;
        }
        let app_ptr = self.self_ptr.get();
        if app_ptr.is_null() {
            return;
        }
        let token = self.scheduler.start_animation(
            UiAnimationSurface::Popup,
            Some(Box::new(move |now_milliseconds| {
                // SAFETY: `self_ptr` is set once after boxing and never moves.
                let app = unsafe { &mut *app_ptr };
                let tick = if now_milliseconds > 0.0 {
                    now_milliseconds.floor() as u64
                } else {
                    0
                };
                app.lua_widget_panel_animation.advance(tick);
                if !app.lua_widget_panel_animation.is_animating()
                    && app.lua_widget_panel_animation.is_hidden()
                {
                    app.finalize_close_lua_widget_panel();
                } else if !app.hwnd.0.is_null()
                    && unsafe {
                        windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(app.hwnd)).as_bool()
                    }
                {
                    if !app.lua_widget_panel_animation.is_animating() {
                        let dirty = app.lua_widget_panel_animation_cache_rect;
                        if DesktopApp::prepare_composition_animation_overlay_retirement(
                            &mut app.lua_widget_panel_animation_overlay,
                            dirty,
                        ) {
                            app.clear_desktop_behind_composition_animation(dirty);
                        }
                        app.reset_lua_widget_panel_animation_cache();
                        // SAFETY: plain invalidation of the overlay window.
                        let _ = unsafe { InvalidateRect(Some(app.hwnd), Some(&dirty), false) };
                    } else if app.update_lua_widget_panel_composition_animation(false) {
                        let _ = app.commit_composition_animation_frame();
                    } else {
                        let mut dirty = app.get_lua_widget_panel_rect();
                        crate::app::app_rename_editor::inflate_rect(&mut dirty, 3, 3);
                        // SAFETY: plain invalidation of the overlay window.
                        let _ = unsafe { InvalidateRect(Some(app.hwnd), Some(&dirty), false) };
                    }
                }

                let keep = app.lua_widget_panel_animation.is_animating()
                    && !app.lua_widget_panel_animation_compositor_driven;
                if !keep {
                    app.lua_widget_panel_animation_frame_token = 0;
                }
                keep
            })),
        );
        self.lua_widget_panel_animation_frame_token = token;
    }

    /// Page-notify fade track of legacy `EnsureUiAnimationFrame`.
    fn ensure_page_notify_animation_frame(&mut self) {
        if self.page_notify_animation_frame_token != 0 {
            return;
        }
        // SAFETY: reads the system tick counter.
        let elapsed = if self.page_notify_active {
            unsafe { windows::Win32::System::SystemInformation::GetTickCount() }
                .wrapping_sub(self.page_notify_start_tick)
        } else {
            0
        };
        let fade_window = crate::constants::PAGE_NOTIFY_FADE_MS
            ..crate::constants::PAGE_NOTIFY_VISIBLE_MS - crate::constants::PAGE_NOTIFY_FADE_MS;
        let fade_active = self.page_notify_active
            && !self.page_notify_compositor_driven
            && !fade_window.contains(&elapsed);
        if !fade_active {
            return;
        }
        let app_ptr = self.self_ptr.get();
        if app_ptr.is_null() {
            return;
        }
        let token = self.scheduler.start_animation(
            UiAnimationSurface::Desktop,
            Some(Box::new(move |_now_milliseconds| {
                // SAFETY: `self_ptr` is set once after boxing and never moves.
                let app = unsafe { &mut *app_ptr };
                if !app.page_notify_active || app.page_notify_compositor_driven {
                    app.page_notify_animation_frame_token = 0;
                    return false;
                }

                // SAFETY: reads the system tick counter.
                let elapsed = unsafe { windows::Win32::System::SystemInformation::GetTickCount() }
                    .wrapping_sub(app.page_notify_start_tick);
                let dirty = app.get_page_notify_bounds();
                if elapsed >= crate::constants::PAGE_NOTIFY_VISIBLE_MS {
                    app.page_notify_active = false;
                    app.page_notify_text.clear();
                    app.reset_page_notify_text_cache();
                    if !app.hwnd.0.is_null()
                        && unsafe {
                            windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(app.hwnd))
                                .as_bool()
                        }
                    {
                        let rect = if crate::utils::is_rect_empty_rect(&dirty) {
                            None
                        } else {
                            Some(&dirty as *const windows::Win32::Foundation::RECT)
                        };
                        // SAFETY: plain invalidation of the overlay window.
                        let _ = unsafe {
                            InvalidateRect(Some(app.hwnd), rect, false)
                        };
                    }
                } else if !app.hwnd.0.is_null() {
                    let fade_ms = crate::constants::PAGE_NOTIFY_FADE_MS;
                    let opacity = if elapsed < fade_ms {
                        elapsed as f32 / fade_ms as f32
                    } else if elapsed >= crate::constants::PAGE_NOTIFY_VISIBLE_MS - fade_ms {
                        (crate::constants::PAGE_NOTIFY_VISIBLE_MS - elapsed) as f32 / fade_ms as f32
                    } else {
                        1.0
                    };
                    if app.update_page_notify_composition_animation(opacity, false) {
                        let _ = app.commit_composition_animation_frame();
                    } else {
                        let rect = if crate::utils::is_rect_empty_rect(&dirty) {
                            None
                        } else {
                            Some(&dirty as *const windows::Win32::Foundation::RECT)
                        };
                        // SAFETY: plain invalidation of the overlay window.
                        let _ = unsafe {
                            InvalidateRect(Some(app.hwnd), rect, false)
                        };
                    }
                }

                // SAFETY: reads the system tick counter.
                let current_elapsed = if app.page_notify_active {
                    unsafe { windows::Win32::System::SystemInformation::GetTickCount() }
                        .wrapping_sub(app.page_notify_start_tick)
                } else {
                    0
                };
                let fade_window = crate::constants::PAGE_NOTIFY_FADE_MS
                    ..crate::constants::PAGE_NOTIFY_VISIBLE_MS
                        - crate::constants::PAGE_NOTIFY_FADE_MS;
                let keep = app.page_notify_active
                    && !app.page_notify_compositor_driven
                    && !fade_window.contains(&current_elapsed);
                if !keep {
                    app.page_notify_animation_frame_token = 0;
                }
                keep
            })),
        );
        self.page_notify_animation_frame_token = token;
    }

    /// Quick-navigation open/close track of legacy `EnsureUiAnimationFrame`.
    fn ensure_quick_navigation_animation_frame(&mut self) {
        if self.quick_navigation_animation_frame_token != 0
            || !self.quick_navigation_animation.is_animating()
        {
            return;
        }
        let app_ptr = self.self_ptr.get();
        if app_ptr.is_null() {
            return;
        }
        let token = self.scheduler.start_animation(
            UiAnimationSurface::QuickNavigation,
            Some(Box::new(move |now_milliseconds| {
                // SAFETY: `self_ptr` is set once after boxing and never moves.
                let app = unsafe { &mut *app_ptr };
                let tick = if now_milliseconds > 0.0 {
                    now_milliseconds.floor() as u64
                } else {
                    0
                };
                app.quick_navigation_animation.advance(tick);
                app.apply_quick_navigation_animation_frame();
                if !app.quick_navigation_animation.is_animating()
                    && app.quick_navigation_animation.is_hidden()
                {
                    app.finalize_close_quick_navigation();
                }
                let keep = app.quick_navigation_animation.is_animating();
                if !keep {
                    app.quick_navigation_animation_frame_token = 0;
                }
                keep
            })),
        );
        self.quick_navigation_animation_frame_token = token;
    }

    /// Dock launch-bounce track of legacy `EnsureUiAnimationFrame`.
    fn ensure_dock_bounce_animation_frame(&mut self) {
        if self.dock_bounce_animation_frame_token != 0 || self.dock_launch_bounces.is_empty() {
            return;
        }
        let app_ptr = self.self_ptr.get();
        if app_ptr.is_null() {
            return;
        }
        let token = self.scheduler.start_animation(
            UiAnimationSurface::FloatingDock,
            Some(Box::new(move |_now_milliseconds| {
                // SAFETY: `self_ptr` is set once after boxing and never moves.
                let app = unsafe { &mut *app_ptr };
                app.on_dock_launch_bounce_timer();
                let keep = !app.dock_launch_bounces.is_empty();
                if !keep {
                    app.dock_bounce_animation_frame_token = 0;
                }
                keep
            })),
        );
        self.dock_bounce_animation_frame_token = token;
    }

    fn ensure_popup_animation_frame(&mut self) {
        if self.popup_animation_frame_token != 0 || !self.popup_animation.is_animating() {
            return;
        }
        let app_ptr = self.self_ptr.get();
        if app_ptr.is_null() {
            return;
        }
        let token = self.scheduler.start_animation(
            UiAnimationSurface::Popup,
            Some(Box::new(move |now_milliseconds| {
                // SAFETY: `self_ptr` is set once after boxing and never moves.
                let app = unsafe { &mut *app_ptr };
                let tick = if now_milliseconds > 0.0 {
                    now_milliseconds.floor() as u64
                } else {
                    0
                };
                app.popup_animation.advance(tick);
                if !app.popup_animation.is_animating() && app.popup_animation.is_hidden() {
                    app.finalize_close_collection_popup();
                } else if !app.popup_animation.is_animating() {
                    let dirty = app.popup_animation_cache_rect;
                    if DesktopApp::prepare_composition_animation_overlay_retirement(
                        &mut app.popup_animation_overlay,
                        dirty,
                    ) {
                        app.clear_desktop_behind_composition_animation(dirty);
                    }
                    app.reset_collection_popup_animation_cache();
                    if !app.hwnd.0.is_null() {
                        // SAFETY: plain invalidation of the overlay window.
                        let _ = unsafe {
                            InvalidateRect(Some(app.hwnd), Some(&dirty), false)
                        };
                    }
                } else if app.update_collection_popup_composition_animation(false) {
                    let _ = app.commit_composition_animation_frame();
                } else {
                    app.invalidate_collection_popup_animation(true);
                }

                let keep = app.popup_animation.is_animating();
                if !keep {
                    app.popup_animation_frame_token = 0;
                }
                keep
            })),
        );
        self.popup_animation_frame_token = token;
    }

    /// Pointer-recovery track of legacy `EnsureUiAnimationFrame`.
    fn ensure_pointer_recovery_frame(&mut self) {
        if self.pointer_recovery_frame_token != 0
            || (!self.desktop_pointer_present_pending
                && !self.floating_dock_pointer_present_pending)
        {
            return;
        }
        let app_ptr = self.self_ptr.get();
        if app_ptr.is_null() {
            return;
        }
        let token = self.scheduler.start_animation(
            UiAnimationSurface::FloatingDock,
            Some(Box::new(move |_now_milliseconds| {
                use windows::Win32::Foundation::RECT;
                use windows::Win32::Graphics::Gdi::{GetUpdateRect, ValidateRect};
                use windows::Win32::UI::WindowsAndMessaging::IsWindow;

                // SAFETY: `self_ptr` is set once after boxing and never moves.
                let app = unsafe { &mut *app_ptr };
                if app.desktop_pointer_present_pending
                    && (app.hwnd.0.is_null()
                        || !unsafe { IsWindow(Some(app.hwnd)) }.as_bool())
                {
                    app.desktop_pointer_present_pending = false;
                }
                if app.desktop_pointer_present_pending
                    && !app.composition_paint_in_progress
                    && !app.hwnd.0.is_null()
                {
                    app.desktop_pointer_present_pending = false;
                    let mut update = RECT::default();
                    // SAFETY: plain update-region query and repaint.
                    if unsafe { GetUpdateRect(app.hwnd, Some(&mut update), false) }.as_bool() {
                        let _ = unsafe { ValidateRect(Some(app.hwnd), Some(&update)) };
                        unsafe { app.on_paint(Some(&update)) };
                    }
                }

                if app.floating_dock_pointer_present_pending
                    && (!app.floating_dock_visible
                        || app.floating_dock_hwnd.0.is_null()
                        || !unsafe { IsWindow(Some(app.floating_dock_hwnd)) }.as_bool())
                {
                    app.floating_dock_pointer_present_pending = false;
                }
                if app.floating_dock_pointer_present_pending
                    && app.floating_dock_visible
                    && !app.floating_dock_hwnd.0.is_null()
                    && unsafe { IsWindow(Some(app.floating_dock_hwnd)) }.as_bool()
                    && !app.floating_dock_composition_paint_in_progress
                {
                    app.floating_dock_pointer_present_pending = false;
                    let mut update = RECT::default();
                    // SAFETY: plain update-region query and repaint.
                    if unsafe {
                        GetUpdateRect(app.floating_dock_hwnd, Some(&mut update), false)
                    }
                    .as_bool()
                    {
                        let _ = unsafe { ValidateRect(Some(app.floating_dock_hwnd), Some(&update)) };
                        if !unsafe { app.render_floating_dock_composition_frame() } {
                            // SAFETY: plain invalidation of the floating host.
                            let _ = unsafe {
                                windows::Win32::Graphics::Gdi::InvalidateRect(
                                    Some(app.floating_dock_hwnd),
                                    None,
                                    false,
                                )
                            };
                            app.floating_dock_pointer_present_pending = true;
                        }
                    }
                }

                let keep = app.desktop_pointer_present_pending
                    || app.floating_dock_pointer_present_pending;
                if !keep {
                    app.pointer_recovery_frame_token = 0;
                }
                keep
            })),
        );
        self.pointer_recovery_frame_token = token;
    }

    /// Legacy `CancelUiAnimationFrame`.
    pub(crate) fn cancel_ui_animation_frame(&mut self) {
        if self.popup_animation_frame_token != 0 {
            self.scheduler.cancel(self.popup_animation_frame_token);
            self.popup_animation_frame_token = 0;
        }
        if self.pointer_recovery_frame_token != 0 {
            self.scheduler.cancel(self.pointer_recovery_frame_token);
            self.pointer_recovery_frame_token = 0;
        }
        if self.dock_bounce_animation_frame_token != 0 {
            self.scheduler.cancel(self.dock_bounce_animation_frame_token);
            self.dock_bounce_animation_frame_token = 0;
        }
        if self.quick_navigation_animation_frame_token != 0 {
            self.scheduler.cancel(self.quick_navigation_animation_frame_token);
            self.quick_navigation_animation_frame_token = 0;
        }
        if self.page_notify_animation_frame_token != 0 {
            self.scheduler.cancel(self.page_notify_animation_frame_token);
            self.page_notify_animation_frame_token = 0;
        }
    }
}
