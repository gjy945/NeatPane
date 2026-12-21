//! Port of the legacy `src/app/app_floating_dock_interaction.cpp`.
//!
//! Floating-Dock visibility, pointer mapping and interaction state.

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::DirectComposition::IDCompositionSurface;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
};
use windows::Win32::Graphics::Gdi::{
    InvalidateRect, MapWindowPoints, MonitorFromPoint, ValidateRect, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, IsWindow, IsWindowVisible, SetWindowPos, ShowWindow, WindowFromPoint,
    HWND_NOTOPMOST, HWND_TOPMOST, MB_ICONWARNING, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SW_HIDE,
};

use crate::app::desktop_app::{
    DesktopApp, FloatingDockCloseFocusPolicy, FloatingDockPostCloseAction,
};
use crate::constants::FLOATING_DOCK_BACKDROP_COMMIT_MESSAGE;
use crate::floating_dock_rules::{
    floating_visibility_changes_static_scene, should_floating_dock_be_topmost,
    should_render_floating_dock_frame, should_retire_desktop_dock_copy,
    window_point_to_desktop_point,
};

fn point_in_rect(rect: &RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

fn rect_has_area(rect: &RECT) -> bool {
    rect.right > rect.left && rect.bottom > rect.top
}

impl DesktopApp {
    /// Legacy `ShowFloatingDock`.
    pub(crate) unsafe fn show_floating_dock(&mut self) {
        crate::utils::write_diagnostic_log_entry(
            "Floating Dock shortcut received",
            crate::utils::DiagnosticLogLevel::Info,
        );
        if !self.general_settings.dock_enabled {
            crate::utils::write_diagnostic_log_entry(
                "Floating Dock shortcut ignored: feature disabled",
                crate::utils::DiagnosticLogLevel::Info,
            );
            return;
        }
        if !unsafe { self.create_floating_dock_window() } {
            crate::utils::write_diagnostic_log_entry(
                "Floating Dock CreateWindowEx failed",
                crate::utils::DiagnosticLogLevel::Error,
            );
            // SAFETY: plain system beep.
            let _ = unsafe { MessageBeep(MB_ICONWARNING) };
            return;
        }
        self.hide_dock_window_preview();

        // Layout rebuilding may replace every runtime DockContainer. Resolve the
        // pointer at the last possible moment and never retain it while hidden.
        self.floating_dock_container = self.select_floating_dock_container_at_cursor();
        if self.floating_dock_container.is_null() {
            crate::utils::write_diagnostic_log_entry(
                "Floating Dock shortcut ignored: no Dock container",
                crate::utils::DiagnosticLogLevel::Info,
            );
            // SAFETY: plain system beep.
            let _ = unsafe { MessageBeep(MB_ICONWARNING) };
            return;
        }
        // A completion notification from the previous close must not retire the
        // targets being reused by this reveal.
        self.floating_dock_backdrop_commit_token =
            self.floating_dock_backdrop_commit_token.wrapping_add(1);
        self.floating_dock_backdrop_cleanup_pending = false;
        self.floating_dock_reveal_commit_pending = false;
        self.floating_dock_desktop_commit_pending = false;
        self.floating_dock_close_pending = false;
        self.floating_dock_close_desktop_rect = RECT::default();
        self.floating_dock_hover_handoff_pending = false;
        self.floating_dock_hover_handoff_rect = RECT::default();
        // SAFETY: the floating container points into the runtime tree.
        let selected_dock_bounds = unsafe { (*self.floating_dock_container).get_bounds() };
        let selected_dock_center_screen = POINT {
            x: (selected_dock_bounds.left + selected_dock_bounds.right) / 2 + self.virtual_left,
            y: (selected_dock_bounds.top + selected_dock_bounds.bottom) / 2 + self.virtual_top,
        };
        // SAFETY: plain monitor query.
        self.floating_dock_monitor =
            unsafe { MonitorFromPoint(selected_dock_center_screen, MONITOR_DEFAULTTONEAREST) }.0
                as isize;
        // SAFETY: the floating container points into the runtime tree.
        let desktop_dock_rect = unsafe { (*self.floating_dock_container).get_interactive_bounds() };
        // SAFETY: the floating container points into the runtime tree.
        let desktop_dock_panel_rect = unsafe {
            (*self.floating_dock_container).get_visual_panel_bounds(self.last_mouse_point)
        };
        self.floating_dock_personalization =
            crate::personalization::PersonalizationSettings::dark_preset();
        if let Some(window) = self.settings_window.as_ref() {
            self.floating_dock_personalization = window.personalization_.clone();
        } else {
            crate::personalization::load_personalization(
                &crate::personalization::get_personalization_path(),
                &mut self.floating_dock_personalization,
                None,
            );
        }
        self.floating_dock_visible = true;
        self.floating_dock_desktop_copy_suppressed = false;
        self.floating_dock_last_pointer_present_tick = 0;
        self.floating_dock_reveal_pending = true;
        unsafe { self.update_floating_dock_window_bounds(false) };
        if !self.floating_dock_visible || self.floating_dock_container.is_null() {
            return;
        }

        // Render the replacement while the desktop copy is still owned by the
        // desktop surface. Commit() only queues DirectComposition work, so a
        // successfully returned paint is necessary but not yet sufficient to
        // retire that source copy.
        let first_frame_rendered = unsafe { self.render_floating_dock_composition_frame() };
        if !first_frame_rendered || !self.floating_dock_frame_ready {
            crate::utils::write_diagnostic_log_entry(
                "Floating Dock first frame unavailable; desktop copy retained",
                crate::utils::DiagnosticLogLevel::Error,
            );
            unsafe { self.close_floating_dock(true, Default::default()) };
            // SAFETY: plain system beep.
            let _ = unsafe { MessageBeep(MB_ICONWARNING) };
            return;
        }
        // UpdateFloatingDockWindowBounds invalidated the hidden HWND while sizing
        // it. The frame was submitted directly because hidden windows do not
        // reliably receive synchronous WM_PAINT; consume that stale update now.
        // SAFETY: plain validation of the floating host.
        unsafe {
            let _ = ValidateRect(Some(self.floating_dock_hwnd), None);
        }

        // Attach an already-rendered but fully transparent visual to the DWM
        // scene first. The next desktop paint can then remove the desktop copy
        // and reveal this visual in one DirectComposition transaction instead of
        // displaying either an overlap frame or a wallpaper frame.
        let mut stage_error: Option<windows::core::HRESULT> = None;
        match self.floating_dock_dcomp_effect.as_ref() {
            Some(effect) => {
                // SAFETY: the effect group is live.
                if let Err(error) = unsafe { effect.SetOpacity2(0.0) } {
                    stage_error = Some(error.code());
                }
            }
            None => stage_error = Some(windows::Win32::Foundation::E_UNEXPECTED),
        }
        if stage_error.is_none() {
            match self.floating_dock_desktop_cache_effect.as_ref() {
                Some(effect) => {
                    // SAFETY: the effect group is live.
                    if let Err(error) = unsafe { effect.SetOpacity2(0.0) } {
                        stage_error = Some(error.code());
                    }
                }
                None => stage_error = Some(windows::Win32::Foundation::E_UNEXPECTED),
            }
        }
        if stage_error.is_none() {
            let _ = unsafe { self.commit_composition_frame() };
            if !self.flush_pending_composition_commit() {
                stage_error = Some(windows::Win32::Foundation::E_FAIL);
            }
        }
        if stage_error.is_none() && self.floating_dock_backdrop_compositor.is_available() {
            if !self
                .floating_dock_backdrop_compositor
                .set_visual_opacity(0.0)
            {
                stage_error = Some(windows::Win32::Foundation::E_FAIL);
            } else {
                self.floating_dock_backdrop_compositor
                    .commit_visual_changes();
            }
        }
        if let Some(hr) = stage_error {
            crate::utils::write_diagnostic_log_entry(
                &format!(
                    "Floating Dock transparent staging FAILED hr=0x{:08X}",
                    hr.0 as u32
                ),
                crate::utils::DiagnosticLogLevel::Error,
            );
            unsafe { self.close_floating_dock(true, Default::default()) };
            // SAFETY: plain system beep.
            let _ = unsafe { MessageBeep(MB_ICONWARNING) };
            return;
        }
        let layer_topmost =
            should_floating_dock_be_topmost(true, self.shell_popup_menu_layer_depth);
        // SAFETY: shows the staged floating host without activating it.
        let _ = unsafe {
            SetWindowPos(
                self.floating_dock_hwnd,
                Some(if layer_topmost {
                    HWND_TOPMOST
                } else {
                    HWND_NOTOPMOST
                }),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
        self.floating_dock_backdrop_compositor
            .reattach(self.floating_dock_hwnd);
        self.floating_dock_reveal_pending = false;
        self.floating_dock_last_pointer_present_tick = 0;

        // Showing the HWND and submitting its DComp surface live in different
        // timing domains. This barrier only installs the transparent target; the
        // currently visible desktop Dock remains the sole rendered copy.
        let presentation_completed =
            self.wait_for_composition_presentation("Floating Dock transparent staging");
        let retire_desktop_copy =
            should_retire_desktop_dock_copy(self.floating_dock_frame_ready, presentation_completed);
        if !retire_desktop_copy {
            crate::utils::write_diagnostic_log_entry(
                "Floating Dock transparent staging did not complete; desktop copy retained",
                crate::utils::DiagnosticLogLevel::Error,
            );
            unsafe { self.close_floating_dock(true, Default::default()) };
            // SAFETY: plain system beep.
            let _ = unsafe { MessageBeep(MB_ICONWARNING) };
            return;
        }

        let was_desktop_copy_suppressed = self.floating_dock_desktop_copy_suppressed;
        self.floating_dock_desktop_backdrop_handoff_rect = desktop_dock_panel_rect;
        let cache_error = match self.floating_dock_desktop_cache_effect.as_ref() {
            Some(effect) => {
                // SAFETY: the effect group is live.
                unsafe { effect.SetOpacity2(1.0) }.err()
            }
            None => Some(windows::core::Error::from(
                windows::Win32::Foundation::E_UNEXPECTED,
            )),
        };
        if let Some(error) = cache_error {
            crate::utils::write_diagnostic_log_entry(
                &format!(
                    "Floating Dock desktop cache staging FAILED hr=0x{:08X}",
                    error.code().0 as u32
                ),
                crate::utils::DiagnosticLogLevel::Error,
            );
            unsafe { self.close_floating_dock(true, Default::default()) };
            // SAFETY: plain system beep.
            let _ = unsafe { MessageBeep(MB_ICONWARNING) };
            return;
        }
        self.floating_dock_desktop_copy_suppressed = true;
        if floating_visibility_changes_static_scene(
            was_desktop_copy_suppressed,
            self.floating_dock_desktop_copy_suppressed,
        ) {
            // A drag frame caches the desktop Dock as part of its static layer.
            self.invalidate_drag_static_scene();
        }
        if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            // SAFETY: invalidates and presents the desktop Dock region.
            unsafe {
                let rect_ptr = (&raw const desktop_dock_rect).cast();
                let _ = InvalidateRect(Some(self.hwnd), Some(rect_ptr), true);
                let _ = windows::Win32::Graphics::Gdi::UpdateWindow(self.hwnd);
            }
        }
        // The popup backdrop target is already staged at zero opacity. It can be
        // inserted now without sampling the retained desktop glass twice.
        self.floating_dock_backdrop_compositor.set_visible(true);
        self.floating_dock_backdrop_compositor
            .reattach(self.floating_dock_hwnd);
        // The desktop main surface no longer owns the Dock, but the exact surface
        // rendered for the floating host is now visible through the desktop cache
        // child. Exchange those two identical copies without asking either HWND
        // to repaint during the ownership switch.
        let mut reveal_error: Option<windows::core::HRESULT> = None;
        match self.floating_dock_dcomp_effect.as_ref() {
            Some(effect) => {
                // SAFETY: the effect group is live.
                if let Err(error) = unsafe { effect.SetOpacity2(1.0) } {
                    reveal_error = Some(error.code());
                }
            }
            None => reveal_error = Some(windows::Win32::Foundation::E_UNEXPECTED),
        }
        if reveal_error.is_none() {
            match self.floating_dock_desktop_cache_effect.as_ref() {
                Some(effect) => {
                    // SAFETY: the effect group is live.
                    if let Err(error) = unsafe { effect.SetOpacity2(0.0) } {
                        reveal_error = Some(error.code());
                    }
                }
                None => reveal_error = Some(windows::Win32::Foundation::E_UNEXPECTED),
            }
        }
        if reveal_error.is_none() {
            // Submit the content exchange, but do not wait for it in isolation.
            // The retained desktop glass is still the source underneath this
            // frame; queue the shared WinComp glass exchange immediately below
            // so DWM can present both ownership changes in one cycle.
            let _ = unsafe { self.commit_composition_frame() };
            if !self.flush_pending_composition_commit() {
                reveal_error = Some(windows::Win32::Foundation::E_FAIL);
            }
        }
        if let Some(hr) = reveal_error {
            crate::utils::write_diagnostic_log_entry(
                &format!(
                    "Floating Dock atomic reveal FAILED hr=0x{:08X}",
                    hr.0 as u32
                ),
                crate::utils::DiagnosticLogLevel::Error,
            );
            self.floating_dock_desktop_copy_suppressed = false;
            self.invalidate_drag_static_scene();
            unsafe { self.close_floating_dock(true, Default::default()) };
            // SAFETY: plain system beep.
            let _ = unsafe { MessageBeep(MB_ICONWARNING) };
            return;
        }
        // Both backdrop targets share one Windows Composition compositor. Queue
        // their opacity exchange as one transaction and observe its asynchronous
        // completion; the retained desktop panel remains the compatibility source
        // until both composition queues settle.
        let floating_glass_ready = !self.floating_dock_backdrop_compositor.is_available()
            || self
                .floating_dock_backdrop_compositor
                .set_visual_opacity(1.0);
        if floating_glass_ready {
            self.desktop_backdrop_compositor
                .borrow_mut()
                .set_panel_opacity(desktop_dock_panel_rect, 0.0);
            let notify_window = if !self.control_hwnd.0.is_null()
                && unsafe { IsWindow(Some(self.control_hwnd)) }.as_bool()
            {
                self.control_hwnd
            } else {
                self.hwnd
            };
            self.floating_dock_backdrop_commit_token =
                self.floating_dock_backdrop_commit_token.wrapping_add(1);
            let commit_token = self.floating_dock_backdrop_commit_token;
            self.floating_dock_reveal_commit_pending = self
                .floating_dock_backdrop_compositor
                .commit_visual_changes_and_notify(
                    notify_window,
                    FLOATING_DOCK_BACKDROP_COMMIT_MESSAGE,
                    windows::Win32::Foundation::WPARAM(commit_token as usize),
                );
            if !self.floating_dock_reveal_commit_pending {
                // Older Windows Composition implementations do not expose a
                // completion callback. Preserve one compatibility barrier only
                // on that path.
                self.floating_dock_backdrop_compositor
                    .commit_visual_changes();
                // SAFETY: DWM presentation barrier.
                unsafe {
                    let _ = DwmFlush();
                }
            }
        }
        // Keep the now-transparent desktop panel alive while floating. This is a
        // deliberate standby source for the reverse transaction and prevents a
        // later desktop repaint from retiring it before the asynchronous shared
        // compositor commit has landed.
        unsafe { self.begin_floating_dock_keyboard_session() };
    }

    /// Legacy `CloseFloatingDock`.
    pub(crate) unsafe fn close_floating_dock(
        &mut self,
        close_dock_popup: bool,
        focus_policy: FloatingDockCloseFocusPolicy,
    ) {
        if self.floating_dock_hover_tail_token != 0 {
            self.scheduler.cancel(self.floating_dock_hover_tail_token);
            self.floating_dock_hover_tail_token = 0;
        }
        self.floating_dock_hover_target_owner = std::ptr::null_mut();
        self.floating_dock_hover_target_index = 0;
        self.floating_dock_hover_target_kind = 0;
        if self.floating_dock_keyboard_session_active {
            unsafe { self.end_floating_dock_keyboard_session(focus_policy) };
        }
        if self.floating_dock_close_pending {
            return;
        }
        if !self.floating_dock_visible
            && (!unsafe { IsWindow(Some(self.floating_dock_hwnd)).as_bool() }
                || !unsafe { IsWindowVisible(self.floating_dock_hwnd) }.as_bool())
        {
            return;
        }
        if self.floating_dock_reveal_commit_pending {
            self.floating_dock_backdrop_commit_token =
                self.floating_dock_backdrop_commit_token.wrapping_add(1);
            self.floating_dock_reveal_commit_pending = false;
        }
        // A preview that has already completed its hover dwell must not be armed
        // again merely because input ownership moves from the floating HWND back
        // to the desktop HWND. Suppress that same target until the real pointer
        // leaves it.
        self.dismiss_dock_window_preview_until_leave();
        if close_dock_popup && self.popup_anchored_to_dock && self.get_open_popup_widget().is_some()
        {
            // Clear the popup state directly through the shared close path, while
            // keeping this host marked visible until that path has rebuilt any
            // grouped runtime container.
            self.close_collection_popup(true);
            // The floating host is hidden in this same call, so it cannot present
            // the remaining close frames. Finalize here instead of letting those
            // frames leak onto the desktop-hosted Dock copy.
            self.finalize_close_collection_popup();
        }
        let desktop_dock_rect = if !self.floating_dock_container.is_null() {
            // SAFETY: the floating container points into the runtime tree.
            unsafe { (*self.floating_dock_container).get_interactive_bounds() }
        } else {
            self.floating_dock_rect
        };
        let desktop_dock_panel_rect = if !self.floating_dock_container.is_null() {
            // SAFETY: the floating container points into the runtime tree.
            unsafe {
                (*self.floating_dock_container).get_visual_panel_bounds(self.last_mouse_point)
            }
        } else {
            self.floating_dock_rect
        };
        self.floating_dock_close_desktop_rect = desktop_dock_rect;

        let mut handoff_pointer = POINT::default();
        self.floating_dock_hover_handoff_pending = self
            .try_get_desktop_hover_point_from_cursor(&mut handoff_pointer)
            && point_in_rect(&desktop_dock_rect, handoff_pointer);
        self.floating_dock_hover_handoff_rect = if self.floating_dock_hover_handoff_pending {
            desktop_dock_rect
        } else {
            RECT::default()
        };
        if self.floating_dock_hover_handoff_pending {
            self.last_mouse_point = handoff_pointer;
        }

        // Freeze the hand-off cache from the final floating state after popup
        // teardown and pointer reconciliation. Both HWND targets will reference
        // this same surface until the desktop main surface has caught up.
        if !unsafe { self.render_floating_dock_composition_frame() } {
            crate::utils::write_diagnostic_log_entry(
                "Floating Dock close cache refresh unavailable",
                crate::utils::DiagnosticLogLevel::Info,
            );
        }
        // The frame above is now the immutable hand-off cache. Consume any stale
        // WM_PAINT queued by the pointer press so it cannot redraw the shared
        // surface after the close transaction becomes pending.
        if !self.floating_dock_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.floating_dock_hwnd)) }.as_bool()
        {
            // SAFETY: plain validation of the floating host.
            unsafe {
                let _ = ValidateRect(Some(self.floating_dock_hwnd), None);
            }
        }

        // Stage an invisible desktop glass panel, then exchange its opacity with
        // the floating root in the shared Windows Composition transaction. The
        // floating D2D content remains the only content copy during this glass
        // hand-off and sees one continuous backdrop underneath it.
        let glass_settings = self.floating_dock_personalization.clone();
        let desktop_panel_radius = if self.dock_settings.edge_attached {
            0.0
        } else {
            glass_settings.corner_radius
        };
        let can_transfer_glass = glass_settings.glass_enabled
            && self.desktop_backdrop_compositor.borrow().is_available()
            && self.floating_dock_backdrop_compositor.is_available();
        let mut defer_backdrop_handoff = false;
        if can_transfer_glass {
            self.desktop_backdrop_compositor
                .borrow_mut()
                .begin_frame(false);
            let staged_desktop_glass = self.desktop_backdrop_compositor.borrow_mut().add_panel(
                desktop_dock_panel_rect,
                desktop_panel_radius,
                glass_settings.glass_blur_radius,
            ) && self
                .desktop_backdrop_compositor
                .borrow_mut()
                .set_panel_opacity(desktop_dock_panel_rect, 0.0);
            // This is only the invisible target staging step. Do not submit its
            // zero opacity on its own; the desktop/floating opacity exchange below
            // is the single shared-compositor commit for this hand-off.
            self.desktop_backdrop_compositor
                .borrow_mut()
                .end_frame(false);
            if staged_desktop_glass {
                // Do not present the zero-opacity staging panel on its own. Queue
                // the glass ownership exchange now, then let the desktop D2D
                // paint below commit both hand-offs before the single final DWM
                // barrier. Separate barriers here made close visibly happen in
                // three steps: glass changed first, content followed later.
                self.desktop_backdrop_compositor
                    .borrow_mut()
                    .set_panel_opacity(desktop_dock_panel_rect, 1.0);
                self.floating_dock_backdrop_compositor
                    .set_visual_opacity(0.0);
                let notify_window = if !self.control_hwnd.0.is_null()
                    && unsafe { IsWindow(Some(self.control_hwnd)) }.as_bool()
                {
                    self.control_hwnd
                } else {
                    self.hwnd
                };
                self.floating_dock_backdrop_commit_token =
                    self.floating_dock_backdrop_commit_token.wrapping_add(1);
                let commit_token = self.floating_dock_backdrop_commit_token;
                defer_backdrop_handoff = self
                    .floating_dock_backdrop_compositor
                    .commit_visual_changes_and_notify(
                        notify_window,
                        FLOATING_DOCK_BACKDROP_COMMIT_MESSAGE,
                        windows::Win32::Foundation::WPARAM(commit_token as usize),
                    );
                self.floating_dock_backdrop_cleanup_pending = defer_backdrop_handoff;
                if !defer_backdrop_handoff {
                    // Older compositors do not expose a completion callback. Use
                    // the DWM barrier before beginning the DComp content hand-off
                    // so this compatibility path still cannot skip the glass
                    // ownership frame.
                    self.floating_dock_backdrop_compositor
                        .commit_visual_changes();
                    // SAFETY: DWM presentation barrier.
                    unsafe {
                        let _ = DwmFlush();
                    }
                }
            } else {
                self.floating_dock_backdrop_compositor.set_visible(false);
            }
        } else {
            self.floating_dock_backdrop_compositor.set_visible(false);
        }

        self.floating_dock_reveal_pending = false;
        self.floating_dock_last_pointer_present_tick = 0;
        if defer_backdrop_handoff {
            // Keep the floating content and its old glass paired until WinComp
            // confirms that the desktop glass target is live. The completion
            // message performs the DComp content exchange on the UI thread.
            self.floating_dock_close_pending = true;
            return;
        }
        unsafe { self.complete_floating_dock_close_handoff() };
    }

    /// Legacy `CompleteFloatingDockCloseHandoff`.
    pub(crate) unsafe fn complete_floating_dock_close_handoff(&mut self) {
        let desktop_dock_rect = self.floating_dock_close_desktop_rect;

        // First move the exact floating surface to the desktop child visual. If
        // DWM presents the two HWND targets on adjacent frames, both copies are
        // pixel-identical (including the current hover state), so no second Dock
        // or empty panel can be perceived.
        let mut conceal_error: Option<windows::core::HRESULT> = None;
        match self.floating_dock_desktop_cache_effect.as_ref() {
            Some(effect) => {
                // SAFETY: the effect group is live.
                if let Err(error) = unsafe { effect.SetOpacity2(1.0) } {
                    conceal_error = Some(error.code());
                }
            }
            None => conceal_error = Some(windows::Win32::Foundation::E_UNEXPECTED),
        }
        if conceal_error.is_none() {
            match self.floating_dock_dcomp_effect.as_ref() {
                Some(effect) => {
                    // SAFETY: the effect group is live.
                    if let Err(error) = unsafe { effect.SetOpacity2(0.0) } {
                        conceal_error = Some(error.code());
                    }
                }
                None => conceal_error = Some(windows::Win32::Foundation::E_UNEXPECTED),
            }
        }
        if conceal_error.is_none() {
            let _ = unsafe { self.commit_composition_frame() };
            if !self.wait_for_composition_presentation("Floating Dock cached conceal") {
                conceal_error = Some(windows::Win32::Foundation::E_FAIL);
            }
        }
        if let Some(hr) = conceal_error {
            crate::utils::write_diagnostic_log_entry(
                &format!(
                    "Floating Dock cached conceal FAILED hr=0x{:08X}",
                    hr.0 as u32
                ),
                crate::utils::DiagnosticLogLevel::Error,
            );
        }

        self.floating_dock_visible = false;
        self.floating_dock_pointer_present_pending = false;
        if !self.floating_dock_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.floating_dock_hwnd)) }.as_bool()
        {
            // SAFETY: hides the floating host.
            unsafe {
                let _ = ShowWindow(self.floating_dock_hwnd, SW_HIDE);
            }
        }
        self.floating_dock_desktop_backdrop_handoff_rect = RECT::default();

        // Mirror the reveal transaction on the same desktop target: retire the
        // cache property before painting the ordinary Dock, then let OnPaint's
        // single DComp commit publish both changes together. Presenting the main
        // Dock while the cache was still at opacity 1 guaranteed one darkened
        // overlap frame because both surfaces contain translucent pixels.
        if let Some(effect) = self.floating_dock_desktop_cache_effect.as_ref() {
            // SAFETY: the effect group is live.
            if let Err(error) = unsafe { effect.SetOpacity2(0.0) } {
                crate::utils::write_diagnostic_log_entry(
                    &format!(
                        "Floating Dock desktop cache retire FAILED hr=0x{:08X}",
                        error.code().0 as u32
                    ),
                    crate::utils::DiagnosticLogLevel::Error,
                );
            }
        }
        let was_desktop_copy_suppressed = self.floating_dock_desktop_copy_suppressed;
        self.floating_dock_desktop_copy_suppressed = false;
        if floating_visibility_changes_static_scene(
            was_desktop_copy_suppressed,
            self.floating_dock_desktop_copy_suppressed,
        ) {
            self.invalidate_drag_static_scene();
        }
        let mut desktop_frame_submitted = false;
        if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            // SAFETY: invalidates the desktop Dock region and presents it.
            unsafe {
                let rect_ptr = if rect_has_area(&desktop_dock_rect) {
                    Some((&raw const desktop_dock_rect).cast())
                } else {
                    None
                };
                let _ = InvalidateRect(Some(self.hwnd), rect_ptr, true);
                if !self.composition_paint_in_progress {
                    let _ = windows::Win32::Graphics::Gdi::UpdateWindow(self.hwnd);
                    desktop_frame_submitted = true;
                }
            }
        }
        if desktop_frame_submitted {
            self.wait_for_composition_presentation("Desktop Dock handoff");
        }

        // OnPaint submits the ordinary desktop Dock content through DComp and
        // its matching glass panel through Windows Composition. The DComp wait
        // above cannot fence that second queue. Keep the close transaction
        // pending until WinComp confirms the desktop glass frame, otherwise an
        // immediately following SetForegroundWindow/ShowWindow can reorder the
        // scene while the Dock still has no presented backdrop.
        if self.desktop_backdrop_compositor.borrow().is_available() {
            let notify_window = if !self.control_hwnd.0.is_null()
                && unsafe { IsWindow(Some(self.control_hwnd)) }.as_bool()
            {
                self.control_hwnd
            } else {
                self.hwnd
            };
            self.floating_dock_backdrop_commit_token =
                self.floating_dock_backdrop_commit_token.wrapping_add(1);
            let commit_token = self.floating_dock_backdrop_commit_token;
            self.floating_dock_close_pending = true;
            self.floating_dock_desktop_commit_pending = self
                .desktop_backdrop_compositor
                .borrow()
                .commit_visual_changes_and_notify(
                    notify_window,
                    FLOATING_DOCK_BACKDROP_COMMIT_MESSAGE,
                    windows::Win32::Foundation::WPARAM(commit_token as usize),
                );
            if self.floating_dock_desktop_commit_pending {
                return;
            }

            // Compatibility path for systems without an asynchronous commit
            // completion. Do not run the queued application command before the
            // shared backdrop transaction has crossed a DWM presentation fence.
            self.desktop_backdrop_compositor
                .borrow()
                .commit_visual_changes();
            // SAFETY: DWM presentation barrier.
            unsafe {
                let _ = DwmFlush();
            }
        }
        unsafe { self.finish_floating_dock_close_handoff() };
    }

    /// Legacy `FinishFloatingDockCloseHandoff`.
    pub(crate) unsafe fn finish_floating_dock_close_handoff(&mut self) {
        self.floating_dock_desktop_commit_pending = false;
        self.floating_dock_close_pending = false;
        unsafe { self.finalize_floating_dock_backdrop_cleanup(0) };
        self.floating_dock_container = std::ptr::null_mut();
        self.floating_dock_monitor = 0;
        self.floating_dock_source_rect = RECT::default();
        self.floating_dock_rect = RECT::default();
        self.floating_dock_popup_rect = RECT::default();
        self.floating_dock_tooltip_rect = RECT::default();
        self.floating_dock_desktop_backdrop_handoff_rect = RECT::default();
        self.floating_dock_close_desktop_rect = RECT::default();
        let action: Option<FloatingDockPostCloseAction> =
            self.floating_dock_post_close_action.take();
        if let Some(mut action) = action {
            action(self);
        }
    }

    /// Legacy `ToggleFloatingDock`.
    pub(crate) unsafe fn toggle_floating_dock(&mut self) {
        if self.floating_dock_visible {
            // A toggle changes only the Dock host. Keep an anchored popup
            // alive so the reverse hand-off mirrors ShowFloatingDock instead of
            // turning a surface transition into a popup-close command.
            unsafe { self.close_floating_dock(false, FloatingDockCloseFocusPolicy::default()) };
        } else {
            unsafe { self.show_floating_dock() };
        }
    }

    /// Legacy `InvalidateFloatingDockWindow`.
    pub(crate) fn invalidate_floating_dock_window(&mut self, immediate: bool) {
        if should_render_floating_dock_frame(
            self.floating_dock_visible,
            self.floating_dock_close_pending,
        ) && !self.floating_dock_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.floating_dock_hwnd)) }.as_bool()
        {
            // SAFETY: plain invalidation of the floating host.
            unsafe {
                let _ = InvalidateRect(Some(self.floating_dock_hwnd), None, false);
            }
            // WM_MOUSEMOVE 和 OLE DragOver 会持续占满输入队列，只 InvalidateRect
            // 会让放大/插入预览等队列空闲才绘制，快速扫过时明显落后指针。
            // immediate 必须同步 UpdateWindow。历史回归：f29a882 曾改成
            // floatingDockPointerPresentPending_ + EnsureUiAnimationFrame()，
            // 导致浮动 Dock hover 和拖放反馈晚一帧；仅当合成绘制重入时才允许兜底。
            if immediate {
                if !self.floating_dock_composition_paint_in_progress {
                    // SAFETY: synchronous presentation of the floating host.
                    unsafe {
                        let _ =
                            windows::Win32::Graphics::Gdi::UpdateWindow(self.floating_dock_hwnd);
                    }
                } else {
                    self.floating_dock_pointer_present_pending = true;
                    self.ensure_ui_animation_frame();
                }
            }
        }
    }

    /// Legacy `FloatingDockClientToDesktop`.
    #[must_use]
    pub(crate) fn floating_dock_client_to_desktop(&self, mut point: POINT) -> POINT {
        if !self.floating_dock_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.floating_dock_hwnd)) }.as_bool()
            && !self.hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.hwnd)) }.as_bool()
        {
            // SAFETY: both windows are live.
            unsafe {
                MapWindowPoints(
                    Some(self.floating_dock_hwnd),
                    Some(self.hwnd),
                    std::slice::from_mut(&mut point),
                );
            }
            return point;
        }
        window_point_to_desktop_point(point, &self.floating_dock_source_rect)
    }

    /// Legacy `CreateOrResizeFloatingDockCompositionSurface`.
    pub(crate) unsafe fn create_or_resize_floating_dock_composition_surface(
        &mut self,
    ) -> windows::core::Result<()> {
        let Some(device) = self.dcomp_device.clone() else {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_UNEXPECTED,
            ));
        };
        if self.floating_dock_hwnd.0.is_null()
            || !unsafe { IsWindow(Some(self.floating_dock_hwnd)) }.as_bool()
        {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_UNEXPECTED,
            ));
        }
        let mut client = RECT::default();
        // SAFETY: the client rect output is writable.
        unsafe { GetClientRect(self.floating_dock_hwnd, &mut client) }?;
        let width = client.right.max(1) as u32;
        let height = client.bottom.max(1) as u32;

        if self.floating_dock_dcomp_target.is_none() {
            // SAFETY: creates the composition target for the floating host.
            let target = unsafe { device.CreateTargetForHwnd(self.floating_dock_hwnd, false) }?;
            self.floating_dock_dcomp_target = Some(target);
        }
        if self.floating_dock_dcomp_visual.is_none() {
            // SAFETY: creates the root visual.
            let visual = unsafe { device.CreateVisual() }?;
            let target = self
                .floating_dock_dcomp_target
                .as_ref()
                .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
            unsafe { target.SetRoot(&visual) }?;
            self.floating_dock_dcomp_visual = Some(visual);
        }
        if self.floating_dock_dcomp_effect.is_none() {
            // SAFETY: creates the root opacity effect.
            let effect = unsafe { device.CreateEffectGroup() }?;
            let visual = self
                .floating_dock_dcomp_visual
                .as_ref()
                .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
            if let Err(error) = unsafe { visual.SetEffect(&effect) } {
                self.floating_dock_dcomp_effect = None;
                return Err(error);
            }
            self.floating_dock_dcomp_effect = Some(effect);
        }
        self.ensure_floating_dock_desktop_cache_visual()?;
        if self.floating_dock_dcomp_surface.is_some()
            && self.floating_dock_comp_width == width
            && self.floating_dock_comp_height == height
        {
            return Ok(());
        }

        // SAFETY: creates the premultiplied composition surface.
        let surface: IDCompositionSurface = unsafe {
            device.CreateSurface(
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )
        }?;
        let visual = self
            .floating_dock_dcomp_visual
            .as_ref()
            .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        unsafe { visual.SetContent(&surface) }?;
        let cache_visual = self
            .floating_dock_desktop_cache_visual
            .as_ref()
            .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        unsafe { cache_visual.SetContent(&surface) }?;
        let _ = unsafe { self.commit_composition_frame() };
        if !self.flush_pending_composition_commit() {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_FAIL,
            ));
        }
        self.floating_dock_dcomp_surface = Some(surface);
        self.floating_dock_comp_width = width;
        self.floating_dock_comp_height = height;
        Ok(())
    }

    /// Legacy `RecoverFloatingDockCompositionFailure`.
    pub(crate) unsafe fn recover_floating_dock_composition_failure(
        &mut self,
        stage: &str,
        hr: i32,
    ) {
        crate::utils::write_diagnostic_log_entry(
            &format!(
                "FloatingDock {} FAILED hr=0x{:08X}; resetting composition surface",
                stage, hr as u32
            ),
            crate::utils::DiagnosticLogLevel::Error,
        );
        self.reset_floating_dock_composition_resources();
        if !self.floating_dock_composition_render_recovery_pending
            && !self.floating_dock_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.floating_dock_hwnd)) }.as_bool()
        {
            self.floating_dock_composition_render_recovery_pending = true;
            // SAFETY: plain invalidation of the floating host.
            unsafe {
                let _ = InvalidateRect(Some(self.floating_dock_hwnd), None, false);
            }
        }
    }

    /// Legacy `TryActivateDockPopupFromMenuPointerPress`.
    ///
    /// Handles both collection entries and Dock folder popup entries.
    pub(crate) unsafe fn try_activate_dock_popup_from_menu_pointer_press(
        &mut self,
        desktop_point: POINT,
        screen_point: POINT,
        suppress_pointer_release: bool,
    ) -> bool {
        if !self.has_active_context_menu_session() {
            return false;
        }
        if self.floating_dock_hwnd.0.is_null()
            || !unsafe { IsWindow(Some(self.floating_dock_hwnd)) }.as_bool()
            || unsafe { WindowFromPoint(screen_point) } != self.floating_dock_hwnd
        {
            return false;
        }

        let dock = self.get_dock_container_at_point(desktop_point);
        let Some(dock) = dock else {
            return false;
        };
        // SAFETY: the dock lives in the runtime tree.
        let dock_ref = unsafe { &mut *dock };
        if !dock_ref.contains_interactive_point(desktop_point) {
            return false;
        }
        let Some(item) = dock_ref.entry_at_point(desktop_point) else {
            return false;
        };
        // SAFETY: the pressed entry lives in the Dock container.
        let entry_index = unsafe { (*item).entry_index() };
        if entry_index >= self.dock_entries.len() {
            return false;
        }
        let entry = &self.dock_entries[entry_index];
        let collection_entry = entry.entry_type == crate::types::DockEntryType::Collection;
        let folder_entry = self.is_folder_dock_entry(entry);
        if !collection_entry && !folder_entry {
            return false;
        }
        if collection_entry {
            let Some(collection_widget_index) = self.find_widget_index_by_id(&entry.reference)
            else {
                return false;
            };
            if collection_widget_index >= self.widgets.len() {
                return false;
            }
            self.dismiss_active_context_menu_for_popup_transition();
            if suppress_pointer_release {
                self.dock_suppress_click_release_entry = entry_index;
            }
            if self.is_collection_popup_interactive()
                && self.popup_widget_index == collection_widget_index
            {
                self.close_collection_popup(true);
            } else {
                self.open_collection_popup_at(collection_widget_index, desktop_point);
            }
            return true;
        }

        let source_id = format!(
            "{}:{}",
            entry.entry_type as i32,
            crate::utils::to_upper_invariant(&entry.reference)
        );
        self.dismiss_active_context_menu_for_popup_transition();
        if suppress_pointer_release {
            self.dock_suppress_click_release_entry = entry_index;
        }
        if self.is_collection_popup_interactive()
            && self.dock_folder_popup_open
            && self.dock_folder_popup_source_id == source_id
        {
            self.close_collection_popup(true);
        } else {
            self.open_dock_folder_popup_at(entry_index, desktop_point);
        }
        true
    }
}
