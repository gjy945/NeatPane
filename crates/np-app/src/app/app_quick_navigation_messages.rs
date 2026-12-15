//! Port of the legacy `src/app/app_quick_navigation_messages.cpp`.
//!
//! Quick-navigation window and search-edit message dispatch.

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetStockObject, OffsetRect, ScreenToClient, SetBkColor, SetBkMode,
    SetDCBrushColor, SetTextColor, DC_BRUSH, OPAQUE,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Shell::DefSubclassProc;
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
    SetWindowLongPtrW, CREATESTRUCTW, EN_CHANGE, GWLP_USERDATA, GW_OWNER, HTTRANSPARENT,
    WA_INACTIVE, WM_ACTIVATE, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU, WM_CTLCOLOREDIT, WM_DESTROY,
    WM_ERASEBKGND, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_NCHITTEST, WM_PAINT,
    WM_RBUTTONUP,
};

use crate::app::desktop_app::{DesktopApp, QuickNavigationPointerTarget};
use crate::constants::{QUICK_NAVIGATION_CELL_HEIGHT, QUICK_NAVIGATION_ITEM_ROW_GAP};
use crate::quick_navigation_rules::{should_accept_pointer_hit, should_close_on_deactivate};
use crate::utils::make_rect;

fn point_x(lparam: LPARAM) -> i32 {
    (lparam.0 & 0xFFFF) as u16 as i16 as i32
}

fn point_y(lparam: LPARAM) -> i32 {
    ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32
}

fn loword(value: usize) -> u16 {
    value as u32 as u16
}

fn hiword(value: usize) -> u16 {
    (value as u32 >> 16) as u16
}

fn is_current_process_window(candidate: HWND) -> bool {
    if candidate.0.is_null() {
        return false;
    }
    let mut process_id = 0u32;
    // SAFETY: plain window/thread query with a writable output.
    unsafe {
        GetWindowThreadProcessId(candidate, Some(&mut process_id));
        process_id == GetCurrentProcessId()
    }
}

fn is_window_owned_by(candidate: HWND, expected_owner: HWND) -> bool {
    if candidate.0.is_null() || expected_owner.0.is_null() {
        return false;
    }

    let mut current = candidate;
    while !current.0.is_null() {
        if current == expected_owner {
            return true;
        }
        // SAFETY: plain owner query.
        let Ok(owner) = (unsafe { GetWindow(current, GW_OWNER) }) else {
            break;
        };
        if owner.0.is_null() || owner == current {
            break;
        }
        current = owner;
    }
    false
}

impl DesktopApp {
    /// Legacy static quick-navigation window procedure.
    pub(crate) unsafe extern "system" fn quick_navigation_wnd_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let app = if message == WM_NCCREATE {
            let create = lparam.0 as *const CREATESTRUCTW;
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
            return unsafe { app.handle_quick_navigation_message(hwnd, message, wparam, lparam) };
        }
        // SAFETY: default handling before the app pointer exists.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    /// Legacy `HandleQuickNavigationMessage` (the native-menu flush scope is
    /// applied here, matching the C++ destructor).
    pub(crate) unsafe fn handle_quick_navigation_message(
        &mut self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let result = unsafe { self.handle_quick_navigation_message_inner(hwnd, message, wparam, lparam) };
        self.flush_native_menu_presentation();
        result
    }

    unsafe fn handle_quick_navigation_message_inner(
        &mut self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // Shell context menus send owner-draw and submenu messages to the
        // TrackPopupMenu owner; Quick Navigation owns menus opened from its
        // entries so it can stay active while the menu is visible.
        if let Some(result) = self.handle_shell_context_menu_message(message, wparam, lparam) {
            return result;
        }

        match message {
            WM_NCHITTEST => {
                if !self.quick_navigation_open {
                    return LRESULT(HTTRANSPARENT as isize);
                }
                let point = POINT {
                    x: point_x(lparam) - self.virtual_left,
                    y: point_y(lparam) - self.virtual_top,
                };
                let visual = self.quick_navigation_animation.get_visual();
                let scale = visual.scale;
                let scaled = |value: i32, anchor: i32| -> i32 {
                    (f64::from(anchor)
                        + f64::from(value - anchor) * f64::from(scale))
                    .round() as i32
                };
                let visible = RECT {
                    left: scaled(
                        self.quick_navigation_rect.left,
                        self.quick_navigation_animation_anchor_point.x,
                    ),
                    top: scaled(
                        self.quick_navigation_rect.top,
                        self.quick_navigation_animation_anchor_point.y,
                    ),
                    right: scaled(
                        self.quick_navigation_rect.right,
                        self.quick_navigation_animation_anchor_point.x,
                    ),
                    bottom: scaled(
                        self.quick_navigation_rect.bottom,
                        self.quick_navigation_animation_anchor_point.y,
                    ),
                };
                if !should_accept_pointer_hit(
                    self.quick_navigation_open,
                    point,
                    &self.quick_navigation_rect,
                    &visible,
                ) {
                    return LRESULT(HTTRANSPARENT as isize);
                }
            }
            WM_PAINT => {
                unsafe { self.paint_quick_navigation_window(hwnd) };
                return LRESULT(0);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_CTLCOLOREDIT => {
                if HWND(lparam.0 as *mut core::ffi::c_void) == self.quick_navigation_search_edit {
                    let dc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut core::ffi::c_void);
                    // SAFETY: GDI state updates on the edit's paint DC.
                    unsafe {
                        SetBkMode(dc, OPAQUE);
                        SetTextColor(dc, COLORREF(28 | (34 << 8) | (44 << 16)));
                        SetBkColor(dc, COLORREF(255 | (255 << 8) | (255 << 16)));
                        SetDCBrushColor(dc, COLORREF(255 | (255 << 8) | (255 << 16)));
                        let brush = GetStockObject(DC_BRUSH);
                        return LRESULT(brush.0 as isize);
                    }
                }
            }
            WM_LBUTTONDOWN => {
                self.reset_quick_navigation_keyboard_target();
                let point = POINT {
                    x: point_x(lparam),
                    y: point_y(lparam),
                };
                let app_point = POINT {
                    x: point.x + self.quick_navigation_host_rect.left,
                    y: point.y + self.quick_navigation_host_rect.top,
                };

                {
                    let content =
                        self.get_quick_navigation_content_rect(self.quick_navigation_rect);
                    let track_w = self.quick_nav_scale(5);
                    let scroll_column = make_rect(
                        content.right - track_w - self.quick_nav_scale(4),
                        content.top,
                        content.right,
                        content.bottom,
                    );
                    if !self.quick_navigation_initial_jump_open
                        && rect_contains(&scroll_column, app_point)
                    {
                        if self.rename_controller.blocks_scrolling() {
                            return LRESULT(0);
                        }

                        if let Some((track, thumb, max_scroll, _content_height)) =
                            self.get_quick_navigation_scrollbar_geometry(self.quick_navigation_rect)
                        {
                            if rect_contains(&thumb, app_point) {
                                self.quick_nav_scrollbar_dragging = true;
                                self.quick_nav_scrollbar_drag_start_y = app_point.y;
                                self.quick_nav_scrollbar_drag_thumb_top = thumb.top;
                                self.quick_nav_scrollbar_drag_start_offset =
                                    self.quick_navigation_scroll_offset;
                                // SAFETY: capture is released on WM_LBUTTONUP.
                                unsafe {
                                    let _ = SetCapture(hwnd);
                                }
                                return LRESULT(0);
                            }
                            if rect_contains(&track, app_point) {
                                let page_size = self
                                    .quick_nav_scale(
                                        QUICK_NAVIGATION_CELL_HEIGHT + QUICK_NAVIGATION_ITEM_ROW_GAP,
                                    )
                                    .max(
                                        (content.bottom - content.top)
                                            - self.quick_nav_scale(28),
                                    );
                                if app_point.y < thumb.top {
                                    self.quick_navigation_scroll_offset =
                                        (self.quick_navigation_scroll_offset - page_size).max(0);
                                } else {
                                    self.quick_navigation_scroll_offset =
                                        (self.quick_navigation_scroll_offset + page_size)
                                            .min(max_scroll);
                                }
                                self.invalidate_quick_navigation_window(false);
                                return LRESULT(0);
                            }
                        }
                        return LRESULT(0);
                    }
                }

                if self.get_quick_navigation_effective_search_text().is_empty() {
                    let overlay = self.quick_navigation_rect;
                    let collection_indices = self.get_quick_navigation_collection_indices();
                    let tabs = self.get_quick_navigation_tabs_rect(overlay);
                    let gap = self.quick_nav_scale(8);
                    let sep_gap = self.quick_nav_scale(6);
                    let fixed_width = if self.quick_nav_tab_widths.len() >= 2 {
                        self.quick_nav_tab_widths[0] + gap + self.quick_nav_tab_widths[1]
                    } else {
                        0
                    };
                    let scroll_pad = sep_gap + self.quick_nav_scale(1) + gap;
                    let tabs_start = self.get_quick_navigation_tabs_start(overlay);
                    let scroll_hit_bounds = make_rect(
                        tabs_start + fixed_width + scroll_pad,
                        tabs.top,
                        tabs.right,
                        tabs.bottom,
                    );
                    for tab in 2..collection_indices.len() + 2 {
                        let tab_rect = self.get_quick_navigation_tab_rect(overlay, tab);
                        if let Some(visible) =
                            intersect_rect(&tab_rect, &scroll_hit_bounds)
                        {
                            if rect_contains(&visible, app_point) {
                                self.quick_nav_tab_drag_index = tab;
                                self.quick_nav_tab_drag_start_point = app_point;
                                self.quick_nav_tab_drag_delta_x = 0;
                                self.quick_nav_tab_dragging = false;
                                // SAFETY: capture is released on WM_LBUTTONUP.
                                unsafe {
                                    let _ = SetCapture(hwnd);
                                }
                                return LRESULT(0);
                            }
                        }
                    }
                }

                self.handle_quick_navigation_click(app_point);
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let point = POINT {
                    x: point_x(lparam),
                    y: point_y(lparam),
                };
                let app_point = POINT {
                    x: point.x + self.quick_navigation_host_rect.left,
                    y: point.y + self.quick_navigation_host_rect.top,
                };
                let mut screen_point = point;
                // SAFETY: plain client-to-screen mapping.
                unsafe {
                    let _ = ClientToScreen(hwnd, &mut screen_point);
                }
                if self.handle_quick_navigation_right_click(app_point, screen_point) {
                    return LRESULT(0);
                }
            }
            WM_CONTEXTMENU => {
                if HWND(wparam.0 as *mut core::ffi::c_void) != hwnd {
                    // Fall through to default handling below.
                } else {
                    let mut screen_point = POINT {
                        x: point_x(lparam),
                        y: point_y(lparam),
                    };
                    let mut client_point = screen_point;
                    if screen_point.x == -1 && screen_point.y == -1 {
                        client_point = self.quick_navigation_last_mouse_point;
                        screen_point = client_point;
                        screen_point.x -= self.quick_navigation_host_rect.left;
                        screen_point.y -= self.quick_navigation_host_rect.top;
                        // SAFETY: plain client-to-screen mapping.
                        unsafe {
                            let _ = ClientToScreen(hwnd, &mut screen_point);
                        }
                    } else {
                        // SAFETY: plain screen-to-client mapping.
                        unsafe {
                            let _ = ScreenToClient(hwnd, &mut client_point);
                        }
                        client_point.x += self.quick_navigation_host_rect.left;
                        client_point.y += self.quick_navigation_host_rect.top;
                    }
                    if self.handle_quick_navigation_right_click(client_point, screen_point) {
                        return LRESULT(0);
                    }
                }
            }
            WM_MOUSEMOVE => {
                let point = POINT {
                    x: point_x(lparam),
                    y: point_y(lparam),
                };
                let app_point = POINT {
                    x: point.x + self.quick_navigation_host_rect.left,
                    y: point.y + self.quick_navigation_host_rect.top,
                };
                let previous_mouse = self.quick_navigation_last_mouse_point;
                self.quick_navigation_last_mouse_point = app_point;
                let keyboard_hover_cleared = (previous_mouse.x != app_point.x
                    || previous_mouse.y != app_point.y)
                    && self.quick_navigation_keyboard_target_kind
                        != crate::app::desktop_app::QuickNavigationKeyboardTargetKind::None;
                if keyboard_hover_cleared {
                    self.reset_quick_navigation_keyboard_target();
                }
                let mut mouse_track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: registers a leave notification.
                unsafe {
                    let _ = TrackMouseEvent(&mut mouse_track);
                }

                if self.quick_nav_scrollbar_dragging {
                    if let Some((track, thumb, max_scroll, _content_height)) =
                        self.get_quick_navigation_scrollbar_geometry(self.quick_navigation_rect)
                    {
                        let track_h = (track.bottom - track.top).max(1);
                        let thumb_h = (thumb.bottom - thumb.top).max(1);
                        let mut new_thumb_top =
                            app_point.y - (self.quick_nav_scrollbar_drag_start_y
                                - self.quick_nav_scrollbar_drag_thumb_top);
                        new_thumb_top = new_thumb_top.clamp(track.top, track.bottom - thumb_h);
                        let range_h = (track_h - thumb_h).max(1);
                        self.quick_navigation_scroll_offset =
                            (new_thumb_top - track.top) * max_scroll / range_h;
                        self.quick_navigation_scroll_offset =
                            self.quick_navigation_scroll_offset.clamp(0, max_scroll);
                        self.invalidate_quick_navigation_window(true);
                    }
                    return LRESULT(0);
                }

                if self.quick_nav_tab_drag_index != usize::MAX {
                    let dx = app_point.x - self.quick_nav_tab_drag_start_point.x;
                    if !self.quick_nav_tab_dragging && dx.abs() > 4 {
                        self.quick_nav_tab_dragging = true;
                    }
                    if self.quick_nav_tab_dragging {
                        self.quick_nav_tab_drag_delta_x = dx;
                    }
                    self.invalidate_quick_navigation_window(true);
                    return LRESULT(0);
                }

                let was_hovered = self.quick_nav_scrollbar_hovered;
                self.quick_nav_scrollbar_hovered = false;
                {
                    let content =
                        self.get_quick_navigation_content_rect(self.quick_navigation_rect);
                    let track_w = self.quick_nav_scale(5);
                    let scroll_column = make_rect(
                        content.right - track_w - self.quick_nav_scale(4),
                        content.top,
                        content.right,
                        content.bottom,
                    );
                    if !self.quick_navigation_initial_jump_open
                        && rect_contains(&scroll_column, app_point)
                        && self.get_quick_navigation_content_height(self.quick_navigation_rect)
                            > (content.bottom - content.top)
                    {
                        if let Some((_track, thumb, _max_scroll, _content_height)) = self
                            .get_quick_navigation_scrollbar_geometry(self.quick_navigation_rect)
                        {
                            if rect_contains(&thumb, app_point) {
                                self.quick_nav_scrollbar_hovered = true;
                            }
                        }
                    }
                }
                let pointer_target = self.hit_test_quick_navigation_pointer_target(app_point);
                let hover_changed = pointer_target != self.quick_navigation_pointer_target;
                let hover_map_missing = self.quick_navigation_hover_regions.is_empty();
                self.quick_navigation_pointer_target = pointer_target;
                if was_hovered != self.quick_nav_scrollbar_hovered
                    || hover_changed
                    || keyboard_hover_cleared
                    || hover_map_missing
                {
                    self.invalidate_quick_navigation_window(true);
                }
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                self.quick_navigation_last_mouse_point = POINT {
                    x: i32::MIN,
                    y: i32::MIN,
                };
                self.quick_nav_scrollbar_hovered = false;
                self.quick_navigation_pointer_target = QuickNavigationPointerTarget::default();
                self.invalidate_quick_navigation_window(true);
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                if self.quick_nav_scrollbar_dragging {
                    // SAFETY: releases the capture taken on WM_LBUTTONDOWN.
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    self.quick_nav_scrollbar_dragging = false;
                    self.invalidate_quick_navigation_window(false);
                    return LRESULT(0);
                }

                if self.quick_nav_tab_drag_index != usize::MAX {
                    // SAFETY: releases the capture taken on WM_LBUTTONDOWN.
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    let drag_tab = self.quick_nav_tab_drag_index;

                    if self.quick_nav_tab_dragging {
                        let collection_indices = self.get_quick_navigation_collection_indices();
                        let target_tab = self.get_quick_nav_tab_drag_target(
                            drag_tab,
                            self.quick_nav_tab_drag_delta_x,
                        );

                        if target_tab != drag_tab as i32
                            && target_tab >= 2
                            && ((target_tab - 2) as usize) < collection_indices.len()
                        {
                            let source_index = drag_tab - 2;
                            let destination_index = (target_tab - 2) as usize;
                            self.ensure_nav_tab_order();

                            if source_index < self.nav_tab_order.len()
                                && destination_index < self.nav_tab_order.len()
                            {
                                let id = self.nav_tab_order.remove(source_index);
                                self.nav_tab_order.insert(destination_index, id);
                                self.quick_navigation_active_widget_index =
                                    collection_indices[source_index];
                                self.quick_navigation_scroll_offset = 0;
                                self.quick_navigation_initial_jump_open = false;
                                self.save_layout_slots();
                            }
                        }
                    } else {
                        let collection_indices = self.get_quick_navigation_collection_indices();
                        if drag_tab >= 2 && drag_tab - 2 < collection_indices.len() {
                            self.quick_navigation_active_widget_index =
                                collection_indices[drag_tab - 2];
                            self.quick_navigation_scroll_offset = 0;
                            self.quick_navigation_initial_jump_open = false;
                        }
                    }

                    self.quick_nav_tab_drag_index = usize::MAX;
                    self.quick_nav_tab_drag_delta_x = 0;
                    self.quick_nav_tab_dragging = false;
                    self.invalidate_quick_navigation_window(false);
                    return LRESULT(0);
                }
            }
            WM_MOUSEWHEEL => {
                // SAFETY: forwards to the desktop wheel handler with raw args.
                unsafe { self.on_mouse_wheel(wparam.0, lparam.0) };
                return LRESULT(0);
            }
            WM_COMMAND => {
                if HWND(lparam.0 as *mut core::ffi::c_void) == self.quick_navigation_search_edit
                    && hiword(wparam.0) as u32 == EN_CHANGE
                {
                    self.refresh_quick_navigation_search_text();
                    self.quick_navigation_scroll_offset = 0;
                    self.invalidate_quick_navigation_window(false);
                    return LRESULT(0);
                }
            }
            WM_KEYDOWN => {
                if self.handle_quick_navigation_keyboard_input(wparam) {
                    return LRESULT(0);
                }
                if wparam.0 as u32 == VK_ESCAPE.0 as u32 {
                    if self.quick_nav_scrollbar_dragging {
                        // SAFETY: releases the drag capture.
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        self.quick_nav_scrollbar_dragging = false;
                        self.quick_navigation_scroll_offset =
                            self.quick_nav_scrollbar_drag_start_offset;
                        self.invalidate_quick_navigation_window(false);
                        return LRESULT(0);
                    }
                    if self.quick_nav_tab_drag_index != usize::MAX {
                        // SAFETY: releases the drag capture.
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        self.quick_nav_tab_drag_index = usize::MAX;
                        self.quick_nav_tab_drag_delta_x = 0;
                        self.quick_nav_tab_dragging = false;
                        self.invalidate_quick_navigation_window(false);
                        return LRESULT(0);
                    }
                    self.close_quick_navigation();
                    return LRESULT(0);
                }
            }
            WM_ACTIVATE => {
                if loword(wparam.0) as u32 == WA_INACTIVE {
                    let activated_window = HWND(lparam.0 as *mut core::ffi::c_void);
                    let retained_interaction = activated_window != HWND::default()
                        && (activated_window == self.quick_navigation_search_edit
                            || (self.rename_controller.is_quick_navigation_presentation()
                                && activated_window == self.rename_edit)
                            || self
                                .quick_nav_backdrop_compositor
                                .is_backdrop_window(activated_window)
                            || is_window_owned_by(
                                activated_window,
                                self.quick_navigation_hwnd,
                            )
                            || is_current_process_window(activated_window));
                    if !should_close_on_deactivate(retained_interaction) {
                        return LRESULT(0);
                    }
                    if self.quick_nav_tab_drag_index != usize::MAX {
                        // SAFETY: releases the drag capture.
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        self.quick_nav_tab_drag_index = usize::MAX;
                        self.quick_nav_tab_drag_delta_x = 0;
                        self.quick_nav_tab_dragging = false;
                    }
                    self.close_quick_navigation();
                    return LRESULT(0);
                }
            }
            WM_CLOSE => {
                self.close_quick_navigation();
                return LRESULT(0);
            }
            WM_DESTROY => {
                if self.quick_navigation_hwnd == hwnd {
                    self.quick_navigation_hwnd = HWND::default();
                }
                return LRESULT(0);
            }
            _ => {}
        }
        // SAFETY: default handling for unhandled messages.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    /// Legacy `QuickNavigationSearchSubclassProc`.
    pub(crate) unsafe extern "system" fn quick_navigation_search_subclass_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _subclass_id: usize,
        ref_data: usize,
    ) -> LRESULT {
        let app = ref_data as *mut DesktopApp;
        if app.is_null() {
            // SAFETY: forwarded with the caller's arguments.
            return unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
        }
        // SAFETY: the subclass data is the app owned for the window lifetime.
        let app = unsafe { &mut *app };

        if message == WM_NCHITTEST {
            if app.quick_navigation_animation.is_animating() {
                return LRESULT(HTTRANSPARENT as isize);
            }
            let desktop_point = POINT {
                x: point_x(lparam) - app.virtual_left,
                y: point_y(lparam) - app.virtual_top,
            };
            let search = app.get_quick_navigation_search_rect(app.quick_navigation_rect);
            let target_edit = RECT {
                left: search.left + app.quick_nav_scale(4),
                top: search.top + app.quick_nav_scale(6),
                right: search.right - app.quick_nav_scale(4),
                bottom: search.bottom - app.quick_nav_scale(4),
            };
            let mut animated_edit = RECT::default();
            // SAFETY: plain window-rect query and offset.
            unsafe {
                let _ = GetWindowRect(hwnd, &mut animated_edit);
                let _ = OffsetRect(
                    &mut animated_edit,
                    -app.virtual_left,
                    -app.virtual_top,
                );
            }
            if !should_accept_pointer_hit(
                app.quick_navigation_open,
                desktop_point,
                &target_edit,
                &animated_edit,
            ) {
                return LRESULT(HTTRANSPARENT as isize);
            }
        }

        if message == WM_ACTIVATE && loword(wparam.0) as u32 == WA_INACTIVE {
            let activated_window = HWND(lparam.0 as *mut core::ffi::c_void);
            let retained_interaction = activated_window != HWND::default()
                && (activated_window == app.quick_navigation_hwnd
                    || app
                        .quick_nav_backdrop_compositor
                        .is_backdrop_window(activated_window)
                    || is_window_owned_by(activated_window, app.quick_navigation_hwnd)
                    || is_current_process_window(activated_window));
            if should_close_on_deactivate(retained_interaction) {
                app.close_quick_navigation();
                return LRESULT(0);
            }
        }

        if message == WM_KEYDOWN && wparam.0 as u32 == VK_ESCAPE.0 as u32 {
            if app.handle_quick_navigation_initial_jump_keyboard_input(wparam) {
                return LRESULT(0);
            }
            app.close_quick_navigation();
            return LRESULT(0);
        }
        if message == WM_KEYDOWN
            && app.quick_navigation_search_composition_text.is_empty()
            && app.handle_quick_navigation_keyboard_input(wparam)
        {
            return LRESULT(0);
        }
        if message == WM_MOUSEWHEEL {
            // SAFETY: forwards to the desktop wheel handler with raw args.
            unsafe { app.on_mouse_wheel(wparam.0, lparam.0) };
            return LRESULT(0);
        }
        if message == WM_IME_STARTCOMPOSITION {
            app.clear_quick_navigation_search_composition_text();
        }
        if message == WM_IME_COMPOSITION {
            app.refresh_quick_navigation_search_composition_text(hwnd, lparam);
        }
        if message == WM_IME_ENDCOMPOSITION {
            app.clear_quick_navigation_search_composition_text();
        }

        // SAFETY: forwarded with the caller's arguments.
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }
}

fn rect_contains(rect: &RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

fn intersect_rect(a: &RECT, b: &RECT) -> Option<RECT> {
    let result = RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    if result.right > result.left && result.bottom > result.top {
        Some(result)
    } else {
        None
    }
}
