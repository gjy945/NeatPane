//! Port of legacy `src/app/app_composition_animation_overlay.cpp`.
//!
//! Independent DComp layers for static popup snapshots. The desktop surface is
//! cleared once at animation start; subsequent frames change only visual
//! properties and never invoke the popup/Lua renderers. The Lua panel and the
//! isolated Quick Navigation device land with their own suites.

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_UNIT_MODE_PIXELS,
};
use windows::Win32::Graphics::DirectComposition::{
    IDCompositionAnimation, IDCompositionDesktopDevice, IDCompositionVisual,
    IDCompositionVisual2,
};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
};
use windows_numerics::Vector2;

use crate::app::desktop_app::{DesktopApp, UiCompositionAnimationOverlay};
use crate::app::drag_render_cache::DragRenderCache;
use crate::ui_animation_scheduler::UiAnimationScheduler;

fn create_smooth_step_animation(
    device: &IDCompositionDesktopDevice,
    from: f32,
    to: f32,
    duration_milliseconds: u32,
) -> Option<IDCompositionAnimation> {
    if duration_milliseconds == 0 {
        return None;
    }
    // SAFETY: plain DComp animation creation.
    let animation = unsafe { device.CreateAnimation() }.ok()?;
    let duration = f64::from(duration_milliseconds) / 1000.0;
    let delta = f64::from(to - from);
    // SAFETY: the animation is live and the cubic coefficients mirror legacy.
    unsafe {
        animation
            .AddCubic(
                0.0,
                from,
                0.0,
                (3.0 * delta / (duration * duration)) as f32,
                (-2.0 * delta / (duration * duration * duration)) as f32,
            )
            .ok()?;
        animation.End(duration, to).ok()?;
    }
    Some(animation)
}

impl DesktopApp {
    /// Legacy `ResetCompositionAnimationOverlay`.
    pub(crate) fn reset_composition_animation_overlay(
        overlay: &mut UiCompositionAnimationOverlay,
    ) {
        if let Some(effect) = &overlay.effect {
            // SAFETY: the effect group is live.
            let _ = unsafe { effect.SetOpacity2(0.0) };
        }
        if let Some(visual) = &overlay.visual {
            // SAFETY: clearing the composed content.
            let _ = unsafe {
                let no_content: Option<&windows::core::IUnknown> = None;
                visual.SetContent(no_content)
            };
        }
        if let Some(scale_transform) = &overlay.scale_transform {
            // SAFETY: resetting the scale transform.
            unsafe {
                let _ = scale_transform.SetScaleX2(1.0);
                let _ = scale_transform.SetScaleY2(1.0);
                let _ = scale_transform.SetCenterX2(0.0);
                let _ = scale_transform.SetCenterY2(0.0);
            }
        }
        overlay.surface = None;
        overlay.bounds = RECT::default();
        overlay.active = false;
    }

    /// Legacy `PrepareCompositionAnimationOverlay`.
    pub(crate) fn prepare_composition_animation_overlay(
        overlay: &mut UiCompositionAnimationOverlay,
        device: Option<&IDCompositionDesktopDevice>,
        root_visual: Option<&IDCompositionVisual2>,
        cache: &DragRenderCache,
        bounds: RECT,
    ) -> bool {
        Self::reset_composition_animation_overlay(overlay);
        let (Some(device), Some(root_visual)) = (device, root_visual) else {
            return false;
        };
        if bounds.right <= bounds.left || bounds.bottom <= bounds.top {
            return false;
        }
        let width = (bounds.right - bounds.left).max(1) as u32;
        let height = (bounds.bottom - bounds.top).max(1) as u32;
        if overlay.visual.is_none() {
            // SAFETY: plain DComp object creation.
            let Ok(visual) = (unsafe { device.CreateVisual() }) else {
                return false;
            };
            // SAFETY: plain DComp object creation.
            let Ok(effect) = (unsafe { device.CreateEffectGroup() }) else {
                return false;
            };
            // SAFETY: plain DComp object creation.
            let Ok(scale_transform) = (unsafe { device.CreateScaleTransform() }) else {
                return false;
            };
            // SAFETY: configuring the fresh DComp objects.
            let setup = unsafe {
                effect.SetOpacity2(0.0).and_then(|()| visual.SetEffect(&effect))
                    .and_then(|()| visual.SetTransform(&scale_transform))
                    .and_then(|()| root_visual.AddVisual(&visual, true, None::<&IDCompositionVisual>))
            };
            if setup.is_err() {
                return false;
            }
            overlay.visual = Some(visual);
            overlay.effect = Some(effect);
            overlay.scale_transform = Some(scale_transform);
        }

        // SAFETY: plain DComp surface creation.
        let Ok(surface) = (unsafe {
            device.CreateSurface(
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )
        }) else {
            return false;
        };
        let mut update_offset = POINT::default();
        // SAFETY: begins the snapshot draw on the fresh surface.
        let Ok(context) = (unsafe {
            surface.BeginDraw::<ID2D1DeviceContext>(None, &mut update_offset)
        }) else {
            return false;
        };
        let drawn = {
            // SAFETY: drawing on the surface-owned context.
            unsafe {
                context.SetDpi(96.0, 96.0);
                context.SetUnitMode(D2D1_UNIT_MODE_PIXELS);
                context.SetTransform(&windows_numerics::Matrix3x2::identity());
                context.Clear(Some(&windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));
            }
            cache.draw_at(
                Some(&context),
                Vector2 {
                    X: update_offset.x as f32,
                    Y: update_offset.y as f32,
                },
                D2D1_INTERPOLATION_MODE_LINEAR,
            )
        };
        drop(context);
        // SAFETY: closes the snapshot draw batch.
        let end_draw = unsafe { surface.EndDraw() };
        if !drawn || end_draw.is_err() {
            return false;
        }

        let (Some(visual), Some(effect), Some(scale_transform)) = (
            overlay.visual.as_ref(),
            overlay.effect.as_ref(),
            overlay.scale_transform.as_ref(),
        ) else {
            return false;
        };
        // SAFETY: configuring the live overlay objects.
        let configured = unsafe {
            visual
                .SetContent(&surface)
                .and_then(|()| visual.SetOffsetX2(bounds.left as f32))
                .and_then(|()| visual.SetOffsetY2(bounds.top as f32))
                .and_then(|()| scale_transform.SetScaleX2(1.0))
                .and_then(|()| scale_transform.SetScaleY2(1.0))
                .and_then(|()| scale_transform.SetCenterX2(0.0))
                .and_then(|()| scale_transform.SetCenterY2(0.0))
                .and_then(|()| effect.SetOpacity2(0.0))
        };
        if configured.is_err() {
            return false;
        }
        overlay.bounds = bounds;
        overlay.surface = Some(surface);
        overlay.active = true;
        true
    }

    /// Legacy `UpdateCompositionAnimationOverlay` property writes.
    pub(crate) fn update_composition_animation_overlay(
        overlay: &mut UiCompositionAnimationOverlay,
        scale: f32,
        anchor: POINT,
        opacity: f32,
        commit: bool,
    ) -> bool {
        if !overlay.active {
            return false;
        }
        let (Some(visual), Some(effect), Some(scale_transform)) = (
            overlay.visual.as_ref(),
            overlay.effect.as_ref(),
            overlay.scale_transform.as_ref(),
        ) else {
            return false;
        };
        let _ = visual;
        let local_anchor_x = (anchor.x - overlay.bounds.left) as f32;
        let local_anchor_y = (anchor.y - overlay.bounds.top) as f32;
        // SAFETY: updating the live overlay objects.
        let updated = unsafe {
            scale_transform
                .SetCenterX2(local_anchor_x)
                .and_then(|()| scale_transform.SetCenterY2(local_anchor_y))
                .and_then(|()| scale_transform.SetScaleX2(scale))
                .and_then(|()| scale_transform.SetScaleY2(scale))
                .and_then(|()| effect.SetOpacity2(opacity.clamp(0.0, 1.0)))
        };
        if updated.is_err() {
            return false;
        }
        let _ = commit;
        true
    }

    /// Legacy `AnimateCompositionAnimationOverlay`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn animate_composition_animation_overlay(
        overlay: &mut UiCompositionAnimationOverlay,
        device: Option<&IDCompositionDesktopDevice>,
        from_scale: f32,
        to_scale: f32,
        anchor: POINT,
        from_opacity: f32,
        to_opacity: f32,
        duration_milliseconds: u32,
    ) -> bool {
        if !overlay.active || duration_milliseconds == 0 {
            return false;
        }
        let (Some(device), Some(scale_transform), Some(effect)) =
            (device, overlay.scale_transform.as_ref(), overlay.effect.as_ref())
        else {
            return false;
        };
        let Some(scale_animation) = create_smooth_step_animation(
            device,
            from_scale,
            to_scale,
            duration_milliseconds,
        ) else {
            return false;
        };
        let Some(opacity_animation) = create_smooth_step_animation(
            device,
            from_opacity,
            to_opacity,
            duration_milliseconds,
        ) else {
            return false;
        };
        let local_anchor_x = (anchor.x - overlay.bounds.left) as f32;
        let local_anchor_y = (anchor.y - overlay.bounds.top) as f32;
        // SAFETY: binding the animations to the live overlay objects.
        let animated = unsafe {
            scale_transform
                .SetCenterX2(local_anchor_x)
                .and_then(|()| scale_transform.SetCenterY2(local_anchor_y))
                .and_then(|()| scale_transform.SetScaleX(&scale_animation))
                .and_then(|()| scale_transform.SetScaleY(&scale_animation))
                .and_then(|()| effect.SetOpacity(&opacity_animation))
        };
        animated.is_ok()
    }

    /// Legacy `CommitCompositionAnimationFrame`.
    pub(crate) fn commit_composition_animation_frame(&mut self) -> bool {
        if self.dcomp_device.is_none() {
            return false;
        }
        self.composition_commit_pending = true;
        true
    }

    /// Legacy `FlushPendingCompositionCommit`.
    pub(crate) fn flush_pending_composition_commit(&mut self) -> bool {
        if !self.composition_commit_pending {
            return true;
        }
        let Some(device) = self.dcomp_device.clone() else {
            self.composition_commit_pending = false;
            return false;
        };
        let commit_start = UiAnimationScheduler::monotonic_milliseconds();
        // SAFETY: commits the live DComp device.
        let result = unsafe { device.Commit() };
        self.scheduler
            .record_commit_duration(UiAnimationScheduler::monotonic_milliseconds() - commit_start);
        if result.is_ok() {
            self.composition_commit_pending = false;
            return true;
        }
        // This device contains the desktop and floating-Dock trees. Recover
        // those surfaces without touching Quick Navigation's separate device.
        self.composition_commit_pending = false;
        if let Err(error) = &result {
            // SAFETY: resets the composition surface after a failed commit.
            unsafe { self.recover_composition_render_failure("Batched DComp Commit", error.clone()) };
        }
        if self.floating_dock_visible {
            if let Err(error) = &result {
                unsafe {
                    self.recover_floating_dock_composition_failure(
                        "Batched DComp Commit",
                        error.code().0,
                    )
                };
            }
        }
        self.ensure_ui_animation_frame();
        false
    }

    /// Legacy `WaitForCompositionPresentation`.
    pub(crate) fn wait_for_composition_presentation(&mut self, diagnostic_context: &str) -> bool {
        if !self.flush_pending_composition_commit() {
            return false;
        }
        let wait_start = UiAnimationScheduler::monotonic_milliseconds();
        let completion = if let Some(device) = self.dcomp_device.as_ref() {
            // SAFETY: plain presentation wait on the live device.
            unsafe { device.WaitForCommitCompletion() }
        } else {
            Err(windows::core::Error::from(
                windows::Win32::Foundation::E_UNEXPECTED,
            ))
        };
        let completion: windows::core::Result<()> = match completion {
            Ok(()) => Ok(()),
            Err(_) => {
                // SAFETY: DWM flush fallback when the device wait fails.
                unsafe { DwmFlush() }
            }
        };
        self.scheduler
            .record_commit_duration(UiAnimationScheduler::monotonic_milliseconds() - wait_start);
        match completion {
            Ok(()) => true,
            Err(error) => {
                crate::utils::write_diagnostic_log_entry(
                    &format!(
                        "{diagnostic_context} composition completion FAILED hr=0x{:08X}",
                        error.code().0
                    ),
                    crate::utils::DiagnosticLogLevel::Error,
                );
                false
            }
        }
    }

    /// Legacy `FlushNativeMenuPresentation`.
    pub(crate) fn flush_native_menu_presentation(&mut self) {
        if !crate::app::native_menu_presentation_rules::should_flush_after_owner_message(
            self.shell_popup_menu_layer_depth > 0,
            self.composition_paint_in_progress,
            self.quick_nav_composition_paint_in_progress,
            self.floating_dock_composition_paint_in_progress,
        ) {
            return;
        }
        let _ = self.flush_pending_composition_commit();
        let _ = self.flush_pending_quick_navigation_composition_commit();
    }

    /// Legacy `CommitQuickNavigationCompositionFrame`.
    pub(crate) fn commit_quick_navigation_composition_frame(&mut self) -> bool {
        if self.quick_nav_dcomp_device.is_none() {
            return false;
        }
        self.quick_nav_composition_commit_pending = true;
        true
    }

    /// Legacy `FlushPendingQuickNavigationCompositionCommit`.
    pub(crate) fn flush_pending_quick_navigation_composition_commit(&mut self) -> bool {
        if !self.quick_nav_composition_commit_pending {
            return true;
        }
        let Some(device) = self.quick_nav_dcomp_device.as_ref() else {
            self.quick_nav_composition_commit_pending = false;
            return false;
        };

        let commit_start = UiAnimationScheduler::monotonic_milliseconds();
        // SAFETY: the isolated composition device is live.
        let result = unsafe { device.Commit() };
        self.quick_nav_composition_commit_pending = false;
        self.scheduler
            .record_commit_duration(UiAnimationScheduler::monotonic_milliseconds() - commit_start);
        result.is_ok()
    }

    /// Legacy `ClearDesktopBehindCompositionAnimation`.
    pub(crate) fn clear_desktop_behind_composition_animation(&mut self, bounds: RECT) {
        if self.hwnd.0.is_null()
            || !unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool()
            }
            || self.composition_paint_in_progress
            || bounds.right <= bounds.left
            || bounds.bottom <= bounds.top
        {
            return;
        }
        // SAFETY: plain invalidation and synchronous repaint of the overlay.
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(
                Some(self.hwnd),
                Some(&bounds),
                false,
            );
            let mut update = RECT::default();
            if !windows::Win32::Graphics::Gdi::GetUpdateRect(
                self.hwnd,
                Some(&mut update),
                false,
            )
            .as_bool()
            {
                return;
            }
            let _ = windows::Win32::Graphics::Gdi::ValidateRect(Some(self.hwnd), Some(&update));
            self.on_paint(Some(&update));
        }
    }

    /// Legacy `PrepareCompositionAnimationOverlayRetirement`.
    ///
    /// Returns whether the overlay was active so the caller can repaint the
    /// desktop after the logical suppression is released.
    pub(crate) fn prepare_composition_animation_overlay_retirement(
        overlay: &mut UiCompositionAnimationOverlay,
        _bounds: RECT,
    ) -> bool {
        if !overlay.active {
            return false;
        }
        // Release only the logical suppression first, then paint the final
        // static frame while the snapshot is still attached to the DComp tree.
        overlay.active = false;
        true
    }

    /// Legacy `UpdateCollectionPopupCompositionAnimation`.
    pub(crate) fn update_collection_popup_composition_animation(&mut self, commit: bool) -> bool {
        if !self.popup_animation_overlay.active {
            return false;
        }
        let visual = self.popup_animation.get_visual();
        let mut anchor = POINT {
            x: (self.popup_rect.left + self.popup_rect.right) / 2,
            y: (self.popup_rect.top + self.popup_rect.bottom) / 2,
        };
        if self.popup_has_anchor {
            anchor.x = self
                .popup_anchor_point
                .x
                .clamp(self.popup_rect.left, self.popup_rect.right);
            anchor.y = self
                .popup_anchor_point
                .y
                .clamp(self.popup_rect.top, self.popup_rect.bottom);
        }
        if !Self::update_composition_animation_overlay(
            &mut self.popup_animation_overlay,
            visual.scale,
            anchor,
            if visual.visible { 1.0 } else { 0.0 },
            false,
        ) {
            return false;
        }
        !commit || self.commit_composition_animation_frame()
    }

    /// Legacy `StartCollectionPopupCompositionAnimation`.
    pub(crate) fn start_collection_popup_composition_animation(&mut self) -> bool {
        if !self.popup_animation_overlay.active || !self.popup_animation.is_animating() {
            return false;
        }
        if self.popup_animation_completion_token != 0 {
            self.scheduler.cancel(self.popup_animation_completion_token);
        }
        self.popup_animation_completion_token = 0;

        let visual = self.popup_animation.get_visual();
        let opening = self.popup_animation.is_interactive();
        let remaining = if opening {
            1.0 - visual.progress
        } else {
            visual.progress
        };
        let duration = (remaining
            * if opening {
                crate::popup_animation_rules::OPEN_DURATION_MS as f32
            } else {
                crate::popup_animation_rules::CLOSE_DURATION_MS as f32
            })
        .round()
        .max(1.0) as u32;
        let mut anchor = POINT {
            x: (self.popup_rect.left + self.popup_rect.right) / 2,
            y: (self.popup_rect.top + self.popup_rect.bottom) / 2,
        };
        if self.popup_has_anchor {
            anchor.x = self
                .popup_anchor_point
                .x
                .clamp(self.popup_rect.left, self.popup_rect.right);
            anchor.y = self
                .popup_anchor_point
                .y
                .clamp(self.popup_rect.top, self.popup_rect.bottom);
        }
        let device = self.dcomp_device.clone();
        if !Self::animate_composition_animation_overlay(
            &mut self.popup_animation_overlay,
            device.as_ref(),
            visual.scale,
            if opening {
                1.0
            } else {
                crate::popup_animation_rules::MINIMUM_SCALE
            },
            anchor,
            1.0,
            1.0,
            duration,
        ) || !self.commit_composition_animation_frame()
        {
            return false;
        }

        let app_ptr = self.self_ptr.get();
        if app_ptr.is_null() {
            return false;
        }
        let token = self.scheduler.schedule_once(
            duration.saturating_add(2),
            Some(Box::new(move |token| {
                // SAFETY: `self_ptr` is set once after boxing and never moves.
                let app = unsafe { &mut *app_ptr };
                if app.popup_animation_completion_token != token {
                    return;
                }
                app.popup_animation_completion_token = 0;
                app.popup_animation_compositor_driven = false;
                app.popup_animation.advance(
                    UiAnimationScheduler::monotonic_milliseconds().max(0.0) as u64,
                );
                if app.popup_animation.is_animating() {
                    if app.start_collection_popup_composition_animation() {
                        return;
                    }
                    app.ensure_ui_animation_frame();
                    return;
                }
                if app.popup_animation.is_hidden() {
                    app.finalize_close_collection_popup();
                    return;
                }
                let dirty = app.popup_animation_cache_rect;
                if DesktopApp::prepare_composition_animation_overlay_retirement(
                    &mut app.popup_animation_overlay,
                    dirty,
                ) {
                    app.clear_desktop_behind_composition_animation(dirty);
                }
                app.reset_collection_popup_animation_cache();
                if !app.hwnd.0.is_null()
                    && unsafe {
                        windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(app.hwnd)).as_bool()
                    }
                {
                    // SAFETY: plain invalidation of the overlay window.
                    let _ = unsafe {
                        windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(app.hwnd),
                            Some(&dirty),
                            false,
                        )
                    };
                }
            })),
        );
        if token == 0 {
            self.popup_animation_compositor_driven = false;
            return false;
        }
        self.popup_animation_compositor_driven = true;
        self.popup_animation_completion_token = token;
        true
    }

    /// Legacy `UpdateLuaWidgetPanelCompositionAnimation`.
    pub(crate) fn update_lua_widget_panel_composition_animation(&mut self, commit: bool) -> bool {
        if !self.lua_widget_panel_animation_overlay.active {
            return false;
        }
        let visual = self.lua_widget_panel_animation.get_visual();
        let panel = self.get_lua_widget_panel_rect();
        let anchor = POINT {
            x: self
                .lua_widget_panel_anchor_point
                .x
                .clamp(panel.left, panel.right),
            y: self
                .lua_widget_panel_anchor_point
                .y
                .clamp(panel.top, panel.bottom),
        };
        if !Self::update_composition_animation_overlay(
            &mut self.lua_widget_panel_animation_overlay,
            visual.scale,
            anchor,
            if visual.visible { 1.0 } else { 0.0 },
            false,
        ) {
            return false;
        }
        !commit || self.commit_composition_animation_frame()
    }

    /// Legacy `StartLuaWidgetPanelCompositionAnimation`.
    pub(crate) fn start_lua_widget_panel_composition_animation(&mut self) -> bool {
        if !self.lua_widget_panel_animation_overlay.active
            || !self.lua_widget_panel_animation.is_animating()
        {
            return false;
        }
        if self.lua_widget_panel_animation_completion_token != 0 {
            self.scheduler
                .cancel(self.lua_widget_panel_animation_completion_token);
        }
        self.lua_widget_panel_animation_completion_token = 0;

        let visual = self.lua_widget_panel_animation.get_visual();
        let opening = self.lua_widget_panel_animation.is_interactive();
        let remaining = if opening {
            1.0 - visual.progress
        } else {
            visual.progress
        };
        let duration = (remaining
            * if opening {
                crate::popup_animation_rules::OPEN_DURATION_MS as f32
            } else {
                crate::popup_animation_rules::CLOSE_DURATION_MS as f32
            })
        .round()
        .max(1.0) as u32;
        let panel = self.get_lua_widget_panel_rect();
        let anchor = POINT {
            x: self
                .lua_widget_panel_anchor_point
                .x
                .clamp(panel.left, panel.right),
            y: self
                .lua_widget_panel_anchor_point
                .y
                .clamp(panel.top, panel.bottom),
        };
        let device = self.dcomp_device.clone();
        if !Self::animate_composition_animation_overlay(
            &mut self.lua_widget_panel_animation_overlay,
            device.as_ref(),
            visual.scale,
            if opening {
                1.0
            } else {
                crate::popup_animation_rules::MINIMUM_SCALE
            },
            anchor,
            1.0,
            1.0,
            duration,
        ) || !self.commit_composition_animation_frame()
        {
            return false;
        }

        let app_ptr = self.self_ptr.get();
        if app_ptr.is_null() {
            return false;
        }
        let token = self.scheduler.schedule_once(
            duration.saturating_add(2),
            Some(Box::new(move |token| {
                // SAFETY: `self_ptr` is set once after boxing and never moves.
                let app = unsafe { &mut *app_ptr };
                if app.lua_widget_panel_animation_completion_token != token {
                    return;
                }
                app.lua_widget_panel_animation_completion_token = 0;
                app.lua_widget_panel_animation_compositor_driven = false;
                app.lua_widget_panel_animation.advance(
                    UiAnimationScheduler::monotonic_milliseconds().max(0.0) as u64,
                );
                if app.lua_widget_panel_animation.is_animating() {
                    if app.start_lua_widget_panel_composition_animation() {
                        return;
                    }
                    app.ensure_ui_animation_frame();
                    return;
                }
                if app.lua_widget_panel_animation.is_hidden() {
                    app.finalize_close_lua_widget_panel();
                    return;
                }
                let dirty = app.lua_widget_panel_animation_cache_rect;
                if DesktopApp::prepare_composition_animation_overlay_retirement(
                    &mut app.lua_widget_panel_animation_overlay,
                    dirty,
                ) {
                    app.clear_desktop_behind_composition_animation(dirty);
                }
                app.reset_lua_widget_panel_animation_cache();
                if !app.hwnd.0.is_null()
                    && unsafe {
                        windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(app.hwnd)).as_bool()
                    }
                {
                    // SAFETY: plain invalidation of the overlay window.
                    let _ = unsafe {
                        windows::Win32::Graphics::Gdi::InvalidateRect(
                            Some(app.hwnd),
                            Some(&dirty),
                            false,
                        )
                    };
                }
            })),
        );
        if token == 0 {
            self.lua_widget_panel_animation_compositor_driven = false;
            return false;
        }
        self.lua_widget_panel_animation_compositor_driven = true;
        self.lua_widget_panel_animation_completion_token = token;
        true
    }
}
