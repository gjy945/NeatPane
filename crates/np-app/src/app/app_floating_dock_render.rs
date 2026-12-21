//! Port of the legacy `src/app/app_floating_dock_render.cpp`.
//!
//! Floating-Dock paint and window-message dispatch.

use windows::core::Interface;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_UNIT_MODE_PIXELS,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, ScreenToClient, PAINTSTRUCT,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetCursorPos, GetWindowLongPtrW, IsWindow, SetWindowLongPtrW, GWLP_USERDATA,
    HTCLIENT, HTTRANSPARENT, MA_NOACTIVATE, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_ERASEBKGND, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDBLCLK,
    WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE,
    WM_NCHITTEST, WM_PAINT, WM_RBUTTONUP,
};
use windows_numerics::Matrix3x2;

use crate::app::desktop_app::DesktopApp;
use crate::core::container::Container;
use crate::floating_dock_rules::{is_point_in_visible_layer, should_render_floating_dock_frame};

fn point_from_lparam(lp: LPARAM) -> POINT {
    POINT {
        x: (lp.0 & 0xFFFF) as i16 as i32,
        y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
    }
}

fn packed_point(point: POINT) -> LPARAM {
    LPARAM((i64::from(point.x & 0xFFFF) | (i64::from(point.y & 0xFFFF) << 16)) as isize)
}

impl DesktopApp {
    /// Legacy static floating-Dock window procedure.
    pub(crate) unsafe extern "system" fn floating_dock_wnd_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let app = if message == WM_NCCREATE {
            let create = lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW;
            let app = if let Some(create) = create.as_ref() {
                create.lpCreateParams as *mut Self
            } else {
                std::ptr::null_mut()
            };
            // SAFETY: the create structure carries the app pointer.
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, app as isize) };
            app
        } else {
            // SAFETY: plain user-data lookup.
            unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Self }
        };
        if let Some(app) = unsafe { app.as_mut() } {
            let result = unsafe { app.handle_floating_dock_message(hwnd, message, wparam, lparam) };
            app.flush_native_menu_presentation();
            return result;
        }
        // SAFETY: default handling before the app pointer exists.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    /// Legacy `RenderFloatingDockCompositionFrame`.
    pub(crate) unsafe fn render_floating_dock_composition_frame(&mut self) -> bool {
        if self.floating_dock_composition_paint_in_progress {
            return false;
        }
        self.floating_dock_composition_paint_in_progress = true;
        let result = unsafe { self.render_floating_dock_composition_frame_inner() };
        self.floating_dock_composition_paint_in_progress = false;
        result
    }

    unsafe fn render_floating_dock_composition_frame_inner(&mut self) -> bool {
        if let Err(error) = unsafe { self.create_or_resize_floating_dock_composition_surface() } {
            unsafe {
                self.recover_floating_dock_composition_failure("CreateOrResize", error.code().0)
            };
            return false;
        }

        let Some(surface) = self.floating_dock_dcomp_surface.clone() else {
            return false;
        };
        let mut update_offset = POINT::default();
        // IDCompositionSurface rejects partial BeginDraw rectangles on this
        // HWND-backed path with E_INVALIDARG. The surface allocation is stable
        // for the lifetime of the visible floating Dock, so redraw the existing
        // compact surface without recreating it.
        // SAFETY: draws into the live composition surface.
        let context: ID2D1DeviceContext =
            match unsafe { surface.BeginDraw(None, &mut update_offset) } {
                Ok(context) => context,
                Err(error) => {
                    unsafe {
                        self.recover_floating_dock_composition_failure("BeginDraw", error.code().0)
                    };
                    return false;
                }
            };
        let result = {
            unsafe {
                context.SetDpi(96.0, 96.0);
                context.SetUnitMode(D2D1_UNIT_MODE_PIXELS);
                let transform = Matrix3x2::translation(
                    (update_offset.x - self.floating_dock_source_rect.left) as f32,
                    (update_offset.y - self.floating_dock_source_rect.top) as f32,
                );
                context.SetTransform(&transform);
                context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                context.Clear(Some(
                    &windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 0.0,
                    },
                ));

                self.brush_cache.borrow_mut().clear();
                self.brush_cache_context.set(context.as_raw() as usize);
                self.rendering_floating_dock = true;
                self.floating_dock_backdrop_compositor.begin_frame(true);
                if !self.floating_dock_container.is_null() {
                    // SAFETY: the floating container points into the runtime tree.
                    let dock = &mut *self.floating_dock_container;
                    dock.draw_chrome(&context, self.last_mouse_point);
                    dock.draw_contents(&context);
                }
                self.draw_dynamic_preview_layers(&context, false);
                self.draw_popup_overlay_if_on_surface(&context, false);
                self.draw_popup_drop_preview_layer(&context, false);
                self.draw_dynamic_overlays(&context, false);
                self.floating_dock_backdrop_compositor.end_frame(true);
                self.rendering_floating_dock = false;

                let identity = Matrix3x2::identity();
                context.SetTransform(&identity);
            }
            windows::core::Result::<()>::Ok(())
        };
        self.brush_cache.borrow_mut().clear();
        self.brush_cache_context.set(0);
        if let Err(error) = result {
            unsafe { self.recover_floating_dock_composition_failure("Render", error.code().0) };
            return false;
        }

        if let Err(error) = unsafe { surface.EndDraw() } {
            unsafe { self.recover_floating_dock_composition_failure("EndDraw", error.code().0) };
            return false;
        }
        if unsafe { self.commit_composition_frame() }.is_err() {
            unsafe {
                self.recover_floating_dock_composition_failure(
                    "Queue Commit",
                    windows::Win32::Foundation::E_FAIL.0,
                )
            };
            return false;
        }
        self.floating_dock_frame_ready = true;
        self.floating_dock_composition_render_recovery_pending = false;
        true
    }

    /// Legacy `PaintFloatingDockWindow`.
    pub(crate) unsafe fn paint_floating_dock_window(&mut self, hwnd: HWND) {
        let mut paint = PAINTSTRUCT::default();
        // SAFETY: begins and ends the paint cycle for the floating host.
        let dc = unsafe { BeginPaint(hwnd, &mut paint) };
        if dc.0.is_null() {
            return;
        }
        let may_render = should_render_floating_dock_frame(
            self.floating_dock_visible,
            self.floating_dock_close_pending,
        );
        let rendered = may_render && unsafe { self.render_floating_dock_composition_frame() };
        // SAFETY: balances `BeginPaint`.
        let _ = unsafe { EndPaint(hwnd, &paint) };
        if may_render && !rendered {
            // SAFETY: plain invalidation of the floating host.
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }

    /// Legacy `HandleFloatingDockMessage`.
    pub(crate) unsafe fn handle_floating_dock_message(
        &mut self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let desktop_lparam = |app: &Self| {
            let point = app.floating_dock_client_to_desktop(point_from_lparam(lparam));
            packed_point(point)
        };
        let latest_desktop_pointer_lparam = |app: &Self| {
            let mut point = POINT::default();
            // SAFETY: plain cursor/window queries.
            unsafe {
                if GetCursorPos(&mut point).is_ok()
                    && !app.hwnd.0.is_null()
                    && IsWindow(Some(app.hwnd)).as_bool()
                {
                    let _ = ScreenToClient(app.hwnd, &mut point);
                    return packed_point(point);
                }
            }
            packed_point(app.floating_dock_client_to_desktop(point_from_lparam(lparam)))
        };

        match message {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_NCHITTEST => {
                return LRESULT(
                    if self.floating_dock_visible && !self.floating_dock_close_pending {
                        HTCLIENT as isize
                    } else {
                        HTTRANSPARENT as isize
                    },
                )
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                unsafe { self.paint_floating_dock_window(hwnd) };
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                self.floating_dock_hover_handoff_pending = false;
                self.floating_dock_hover_handoff_rect = RECT::default();
                let mut tracking = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: registers a leave notification for the floating host.
                unsafe {
                    let _ = TrackMouseEvent(&mut tracking);
                }
                self.handling_floating_dock_input = true;
                let desktop = latest_desktop_pointer_lparam(self);
                unsafe { self.on_mouse_move(wparam, desktop) };
                self.handling_floating_dock_input = false;
                // Passive hover is presented once below. Updating the title/input
                // region must not synchronously redraw the same large DComp surface.
                self.update_floating_dock_window_bounds(false);
                self.present_pointer_interaction_frame();
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                // Hiding the floating HWND generates a synthetic leave before the
                // desktop HWND receives its hand-off move. Preserve the already-hot
                // Dock item across that window boundary instead of clearing and then
                // replaying the same hover transition.
                if self.floating_dock_hover_handoff_pending && !self.floating_dock_visible {
                    self.floating_dock_hover_handoff_pending = false;
                    self.floating_dock_hover_handoff_rect = RECT::default();
                    return LRESULT(0);
                }
                if self.floating_dock_hover_handoff_pending {
                    self.floating_dock_hover_handoff_pending = false;
                    self.floating_dock_hover_handoff_rect = RECT::default();
                }
                let mut cursor = POINT::default();
                // SAFETY: plain cursor/window queries.
                unsafe {
                    if GetCursorPos(&mut cursor).is_ok() {
                        let _ = ScreenToClient(hwnd, &mut cursor);
                        cursor = self.floating_dock_client_to_desktop(cursor);
                        if is_point_in_visible_layer(
                            cursor,
                            &self.floating_dock_rect,
                            &self.floating_dock_popup_rect,
                            &self.floating_dock_tooltip_rect,
                        ) {
                            return LRESULT(0);
                        }
                    }
                }
                unsafe { self.on_mouse_leave() };
                self.invalidate_floating_dock_window(true);
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                self.handling_floating_dock_input = true;
                let desktop = desktop_lparam(self);
                unsafe { self.on_left_button_down(wparam, desktop) };
                self.handling_floating_dock_input = false;
                self.invalidate_floating_dock_window(true);
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                self.handling_floating_dock_input = true;
                let desktop = desktop_lparam(self);
                unsafe { self.on_left_button_up(wparam, desktop) };
                self.handling_floating_dock_input = false;
                unsafe { self.update_floating_dock_window_bounds(true) };
                self.invalidate_floating_dock_window(true);
                return LRESULT(0);
            }
            WM_LBUTTONDBLCLK => {
                let desktop = desktop_lparam(self);
                return unsafe { self.handle_message(self.hwnd, message, wparam, desktop) };
            }
            WM_MBUTTONDOWN | WM_MBUTTONDBLCLK => {
                let desktop = desktop_lparam(self);
                unsafe { self.on_middle_button_down(wparam, desktop) };
                return LRESULT(0);
            }
            WM_MBUTTONUP => {
                let desktop = desktop_lparam(self);
                unsafe { self.on_middle_button_up(wparam, desktop) };
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let desktop = desktop_lparam(self);
                self.on_right_button_up(desktop.0);
                self.invalidate_floating_dock_window(true);
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                self.handling_floating_dock_input = true;
                unsafe { self.on_mouse_wheel(wparam.0, lparam.0) };
                self.handling_floating_dock_input = false;
                unsafe { self.update_floating_dock_window_bounds(true) };
                self.invalidate_floating_dock_window(true);
                return LRESULT(0);
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                unsafe { self.close_floating_dock(true, Default::default()) };
                return LRESULT(0);
            }
            WM_CLOSE => {
                unsafe { self.close_floating_dock(true, Default::default()) };
                return LRESULT(0);
            }
            WM_DESTROY => {
                if self.floating_dock_hwnd == hwnd {
                    self.floating_dock_hwnd = HWND::default();
                }
                return LRESULT(0);
            }
            _ => {}
        }
        // SAFETY: default handling for unhandled messages.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }
}
