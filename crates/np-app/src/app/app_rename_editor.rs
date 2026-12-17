//! Port of the legacy `app_rename_editor.cpp` module: native rename editor
//! creation, dock-anchored placement and the edit subclass.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, GetMonitorInfoW, GetStockObject, MapWindowPoints,
    MonitorFromPoint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_GUI_FONT,
    DEFAULT_PITCH, FF_DONTCARE, FW_NORMAL, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    OUT_DEFAULT_PRECIS,
};
use windows::Win32::UI::Controls::{EM_SETMARGINS, EM_SETSEL};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, PostMessageW, SendMessageW, SetWindowPos, EC_LEFTMARGIN, EC_RIGHTMARGIN,
    ES_AUTOHSCROLL, ES_AUTOVSCROLL,
    ES_CENTER, ES_LEFT, ES_MULTILINE, ES_WANTRETURN, HWND_TOPMOST, SWP_SHOWWINDOW, WM_KEYDOWN,
    WM_KILLFOCUS, WM_MOUSEWHEEL, WS_EX_CLIENTEDGE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use crate::app::desktop_app::{pcwstr, wide_z, DesktopApp};
use crate::app::rename_controller::rename_initial_selection_end;
use crate::constants::COMMIT_RENAME_MESSAGE;
use crate::types::DesktopWidgetType;
use crate::utils::{is_rect_empty_rect, make_rect};

/// Converts a client rect into screen coordinates through the overlay window.
fn client_rect_to_screen(hwnd: HWND, rect: RECT) -> RECT {
    if hwnd.is_invalid() {
        return rect;
    }
    let mut points = [
        POINT {
            x: rect.left,
            y: rect.top,
        },
        POINT {
            x: rect.right,
            y: rect.bottom,
        },
    ];
    // SAFETY: plain coordinate mapping of two stack points.
    unsafe {
        MapWindowPoints(Some(hwnd), None, &mut points);
    }
    make_rect(points[0].x, points[0].y, points[1].x, points[1].y)
}

/// Inflates a rectangle in place, matching `InflateRect`.
pub(crate) fn inflate_rect(rect: &mut RECT, dx: i32, dy: i32) {
    rect.left -= dx;
    rect.top -= dy;
    rect.right += dx;
    rect.bottom += dy;
}

impl DesktopApp {
    /// Shares the create/font/margin/subclass tail of the rename editors.
    pub(crate) fn create_rename_edit(
        &mut self,
        rect: RECT,
        text: &str,
        style: u32,
        font_px: i32,
        margin_px: i32,
        selection_end: i32,
    ) -> bool {
        let screen_rect = client_rect_to_screen(self.hwnd, rect);
        let class_name = wide_z("EDIT");
        let window_text = wide_z(text);
        // SAFETY: plain native EDIT window creation owned by the overlay.
        let created = unsafe {
            CreateWindowExW(
                WS_EX_CLIENTEDGE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                pcwstr(&class_name),
                pcwstr(&window_text),
                windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(style),
                screen_rect.left,
                screen_rect.top,
                screen_rect.right - screen_rect.left,
                screen_rect.bottom - screen_rect.top,
                Some(self.hwnd),
                None,
                Some(self.instance),
                None,
            )
        };
        let Ok(edit) = created else {
            self.rename_controller.reset();
            return false;
        };
        self.rename_edit = edit;

        if !self.rename_font.is_invalid() {
            // SAFETY: the font is owned by this app.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.rename_font.0));
            }
        }
        let face = wide_z("Segoe UI");
        // SAFETY: plain GDI font creation.
        self.rename_font = unsafe {
            CreateFontW(
                -font_px.max(1),
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 as u32) | (FF_DONTCARE.0 as u32),
                PCWSTR(face.as_ptr()),
            )
        };
        let font_handle = if self.rename_font.is_invalid() {
            // SAFETY: stock fonts are process-wide.
            HGDIOBJ(unsafe { GetStockObject(DEFAULT_GUI_FONT) }.0)
        } else {
            HGDIOBJ(self.rename_font.0)
        };
        let margin = (margin_px.max(1) & 0xFFFF) as u32;
        let margins = (margin & 0xFFFF) | (margin << 16);
        // SAFETY: messages to the freshly created EDIT window.
        unsafe {
            let _ = SendMessageW(
                edit,
                windows::Win32::UI::WindowsAndMessaging::WM_SETFONT,
                Some(WPARAM(font_handle.0 as usize)),
                Some(LPARAM(1)),
            );
            let _ = SendMessageW(
                edit,
                EM_SETMARGINS,
                Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)),
                Some(LPARAM(margins as isize)),
            );
            let _ = SetWindowSubclass(
                edit,
                Some(DesktopApp::rename_edit_subclass_proc),
                1,
                self as *mut Self as usize,
            );
            let _ = SetWindowPos(
                edit,
                Some(HWND_TOPMOST),
                screen_rect.left,
                screen_rect.top,
                screen_rect.right - screen_rect.left,
                screen_rect.bottom - screen_rect.top,
                SWP_SHOWWINDOW,
            );
            let _ = SendMessageW(
                edit,
                EM_SETSEL,
                Some(WPARAM(0)),
                Some(LPARAM(selection_end as isize)),
            );
            let _ = SetFocus(Some(edit));
        }
        true
    }

    /// Legacy `BeginRenameFolderEntry`.
    pub(crate) fn begin_rename_folder_entry(&mut self, widget_index: usize, member_index: usize) {
        if !self.rename_edit.is_invalid()
            || widget_index >= self.widgets.len()
            || self.widgets[widget_index].widget_type != DesktopWidgetType::FolderMapping
            || member_index >= self.widgets[widget_index].folder_entries.len()
        {
            return;
        }

        self.clear_selection();
        self.widgets[widget_index].folder_entries[member_index].selected = true;
        self.rename_commit_pending = false;
        self.rename_controller
            .begin_folder_entry(widget_index, member_index);

        let mut rect = self.get_folder_entry_rename_rect(widget_index, member_index);
        if is_rect_empty_rect(&rect) {
            self.rename_controller.reset();
            return;
        }
        inflate_rect(&mut rect, 2, 2);

        let list_mode = self.widgets[widget_index].list_mode;
        let style = WS_POPUP.0
            | WS_VISIBLE.0
            | ES_AUTOVSCROLL as u32
            | if list_mode {
                ES_LEFT as u32
            } else {
                (ES_MULTILINE | ES_CENTER | ES_WANTRETURN) as u32
            };
        let rename_scale = self.get_item_layout_scale(rect);
        let font_px = (self.item_font_size * rename_scale).round() as i32;
        let margin_px = (6.0 * rename_scale).round() as i32;
        let entry = &self.widgets[widget_index].folder_entries[member_index];
        let text = entry.name.clone();
        let selection_end = rename_initial_selection_end(&entry.name, entry.is_directory);
        if !self.create_rename_edit(rect, &text, style, font_px, margin_px, selection_end) {
            return;
        }

        let visibility_widget_index =
            self.resolve_rename_visibility_widget_index(widget_index);
        if visibility_widget_index < self.widgets.len() {
            self.interaction_pinned_widget_id = self.widgets[visibility_widget_index].id.clone();
            if !self.hwnd.0.is_null() {
                // SAFETY: plain invalidation of the app-owned overlay window.
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
                }
            }
        }
    }

    /// Legacy `BeginRenameDockFolderPopupEntry`.
    pub(crate) fn begin_rename_dock_folder_popup_entry(&mut self, member_index: usize) {
        if !self.rename_edit.is_invalid()
            || !self.dock_folder_popup_open
            || member_index >= self.dock_folder_popup_widget.folder_entries.len()
        {
            return;
        }

        self.clear_selection();
        for entry in &mut self.dock_folder_popup_widget.folder_entries {
            entry.selected = false;
        }
        self.dock_folder_popup_widget.folder_entries[member_index].selected = true;
        self.rename_commit_pending = false;
        self.rename_controller.begin_dock_folder_entry(member_index);

        let popup = self.get_collection_popup_rect(&self.dock_folder_popup_widget);
        let item_rect = self.get_collection_popup_item_rect(popup, member_index);
        let mut rect = self.get_item_text_rect(item_rect, true);
        if is_rect_empty_rect(&rect) {
            self.rename_controller.reset();
            return;
        }
        inflate_rect(&mut rect, 2, 2);

        let style = WS_POPUP.0
            | WS_VISIBLE.0
            | ES_AUTOVSCROLL as u32
            | (ES_MULTILINE | ES_CENTER | ES_WANTRETURN) as u32;
        let rename_scale = self.get_item_layout_scale(item_rect);
        let font_px = (self.item_font_size * rename_scale).round() as i32;
        let margin_px = (6.0 * rename_scale).round() as i32;
        let entry = &self.dock_folder_popup_widget.folder_entries[member_index];
        let text = entry.name.clone();
        let selection_end = rename_initial_selection_end(&entry.name, entry.is_directory);
        if !self.create_rename_edit(rect, &text, style, font_px, margin_px, selection_end) {
            return;
        }
    }

    /// Legacy `BeginDockAnchoredRename`.
    pub(crate) fn begin_dock_anchored_rename(
        &mut self,
        text: &str,
        anchor_client: RECT,
        selection_end: i32,
    ) -> bool {
        let anchor_screen = client_rect_to_screen(self.hwnd, anchor_client);
        let anchor_center = POINT {
            x: (anchor_screen.left + anchor_screen.right) / 2,
            y: (anchor_screen.top + anchor_screen.bottom) / 2,
        };
        // SAFETY: plain monitor queries.
        let monitor = unsafe { MonitorFromPoint(anchor_center, MONITOR_DEFAULTTONEAREST) };
        let mut monitor_info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: the info struct has the documented size.
        let monitor_ok = unsafe { GetMonitorInfoW(monitor, &mut monitor_info) }.as_bool();
        if !monitor_ok {
            monitor_info.rcWork = RECT {
                left: self.virtual_left,
                top: self.virtual_top,
                right: self.virtual_left + self.virtual_width,
                bottom: self.virtual_top + self.virtual_height,
            };
        }

        let mut dpi_x = 96;
        let mut dpi_y = 96;
        // SAFETY: plain DPI query for the chosen monitor.
        if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_err() {
            dpi_x = 96;
        }
        let dpi = i32::try_from(dpi_x).unwrap_or(96);
        let desired_width = 150.max(mul_div(180, dpi, 96));
        let desired_height = 26.max(mul_div(30, dpi, 96));
        let gap = 3.max(mul_div(6, dpi, 96));
        let monitor_margin = 3.max(mul_div(5, dpi, 96));
        let screen_rect = crate::dock_rename_layout::calculate_adjacent_edit_rect(
            anchor_screen,
            monitor_info.rcWork,
            self.dock_settings.position,
            desired_width,
            desired_height,
            gap,
            monitor_margin,
        );

        let style = WS_POPUP.0 | WS_VISIBLE.0 | ES_CENTER as u32 | ES_AUTOHSCROLL as u32;
        let font_height = 12.max(mul_div(self.item_font_size.round() as i32, dpi, 96));
        let edit_margin = 3.max(mul_div(5, dpi, 96));
        // Dock-anchored editors place in screen coordinates already.
        let screen_class = wide_z("EDIT");
        let screen_text = wide_z(text);
        // SAFETY: plain native EDIT window creation owned by the overlay.
        let created = unsafe {
            CreateWindowExW(
                WS_EX_CLIENTEDGE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                pcwstr(&screen_class),
                pcwstr(&screen_text),
                windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(style),
                screen_rect.left,
                screen_rect.top,
                screen_rect.right - screen_rect.left,
                screen_rect.bottom - screen_rect.top,
                Some(self.hwnd),
                None,
                Some(self.instance),
                None,
            )
        };
        let Ok(edit) = created else {
            return false;
        };
        self.rename_edit = edit;

        if !self.rename_font.is_invalid() {
            // SAFETY: the font is owned by this app.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.rename_font.0));
            }
        }
        let face = wide_z("Segoe UI");
        // SAFETY: plain GDI font creation.
        self.rename_font = unsafe {
            CreateFontW(
                -font_height,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 as u32) | (FF_DONTCARE.0 as u32),
                PCWSTR(face.as_ptr()),
            )
        };
        let font_handle = if self.rename_font.is_invalid() {
            // SAFETY: stock fonts are process-wide.
            HGDIOBJ(unsafe { GetStockObject(DEFAULT_GUI_FONT) }.0)
        } else {
            HGDIOBJ(self.rename_font.0)
        };
        let margin = (edit_margin.max(1) & 0xFFFF) as u32;
        let margins = (margin & 0xFFFF) | (margin << 16);
        // SAFETY: messages to the freshly created EDIT window.
        unsafe {
            let _ = SendMessageW(
                edit,
                windows::Win32::UI::WindowsAndMessaging::WM_SETFONT,
                Some(WPARAM(font_handle.0 as usize)),
                Some(LPARAM(1)),
            );
            let _ = SendMessageW(
                edit,
                EM_SETMARGINS,
                Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)),
                Some(LPARAM(margins as isize)),
            );
            let _ = SetWindowSubclass(
                edit,
                Some(DesktopApp::rename_edit_subclass_proc),
                1,
                self as *mut Self as usize,
            );
            let _ = SetWindowPos(
                edit,
                Some(HWND_TOPMOST),
                screen_rect.left,
                screen_rect.top,
                screen_rect.right - screen_rect.left,
                screen_rect.bottom - screen_rect.top,
                SWP_SHOWWINDOW,
            );
            let _ = SendMessageW(
                edit,
                EM_SETSEL,
                Some(WPARAM(0)),
                Some(LPARAM(selection_end as isize)),
            );
            let _ = SetFocus(Some(edit));
        }
        true
    }

    /// Legacy `RenameEditSubclassProc`.
    pub(crate) unsafe extern "system" fn rename_edit_subclass_proc(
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
        match message {
            WM_MOUSEWHEEL => {
                if app.rename_controller.blocks_scrolling() {
                    return LRESULT(0);
                }
            }
            WM_KEYDOWN => {
                if wparam.0 as u32 == VK_RETURN.0 as u32 {
                    app.commit_rename(false);
                    return LRESULT(0);
                }
                if wparam.0 as u32 == VK_ESCAPE.0 as u32 {
                    app.commit_rename(true);
                    return LRESULT(0);
                }
            }
            WM_KILLFOCUS => {
                if !app.rename_commit_pending {
                    app.rename_commit_pending = true;
                    // SAFETY: posts to the app-owned overlay window.
                    let posted = unsafe {
                        PostMessageW(
                            Some(app.hwnd),
                            COMMIT_RENAME_MESSAGE,
                            WPARAM(0),
                            LPARAM(0),
                        )
                    };
                    if posted.is_err() {
                        app.rename_commit_pending = false;
                        app.commit_rename(false);
                    }
                }
                return LRESULT(0);
            }
            _ => {}
        }
        // SAFETY: forwarded with the caller's arguments.
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }
}

/// Legacy `MulDiv` for positive divisors.
fn mul_div(value: i32, numerator: i32, denominator: i32) -> i32 {
    if denominator == 0 {
        return 0;
    }
    i32::try_from((i64::from(value) * i64::from(numerator) + i64::from(denominator / 2))
        / i64::from(denominator))
    .unwrap_or(i32::MAX)
}

/// Removes the rename subclass before destroying the editor.
pub(crate) fn remove_rename_subclass(edit: HWND) {
    // SAFETY: the same proc/id pair was installed in `create_rename_edit`.
    unsafe {
        let _ = RemoveWindowSubclass(edit, Some(DesktopApp::rename_edit_subclass_proc), 1);
    }
}
