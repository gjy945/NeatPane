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
        self.ensure_pointer_recovery_frame();
        self.ensure_dock_bounce_animation_frame();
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
        if self.pointer_recovery_frame_token != 0 || !self.desktop_pointer_present_pending {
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

                let keep = app.desktop_pointer_present_pending;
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
    }
}
