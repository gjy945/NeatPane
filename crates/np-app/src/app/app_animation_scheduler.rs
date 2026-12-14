//! Port of the legacy `app_animation_scheduler.cpp` module. Only the popup
//! track exists so far; the Lua panel, quick-navigation, Dock bounce, page
//! notify and pointer-recovery tracks land with their own modules.

use windows::Win32::Graphics::Gdi::InvalidateRect;

use crate::app::desktop_app::DesktopApp;
use crate::ui_animation_scheduler::UiAnimationSurface;

impl DesktopApp {
    /// Legacy `EnsureUiAnimationFrame`.
    pub(crate) fn ensure_ui_animation_frame(&mut self) {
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
                    app.reset_collection_popup_animation_cache();
                    if !app.hwnd.0.is_null() {
                        let mut dirty = app.popup_rect;
                        if !crate::utils::is_rect_empty_rect(&dirty) {
                            crate::app::app_rename_editor::inflate_rect(&mut dirty, 4, 4);
                            // SAFETY: plain invalidation of the overlay window.
                            let _ = unsafe {
                                InvalidateRect(Some(app.hwnd), Some(&dirty), false)
                            };
                        }
                    }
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

    /// Legacy `CancelUiAnimationFrame`.
    pub(crate) fn cancel_ui_animation_frame(&mut self) {
        if self.popup_animation_frame_token != 0 {
            self.scheduler.cancel(self.popup_animation_frame_token);
            self.popup_animation_frame_token = 0;
        }
    }
}
