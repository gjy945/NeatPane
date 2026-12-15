//! Port of legacy `src/app/app_drag_hint_window.cpp`.
//!
//! Drag-hint layered popup lifecycle and GDI rendering.

use std::ffi::c_void;

use windows::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject,
    DrawTextW, GetDC, GetMonitorInfoW, GetTextExtentPoint32W, MonitorFromPoint, ReleaseDC,
    SelectObject, SetBkMode, SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, BLENDFUNCTION, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
    DIB_RGB_COLORS, DT_END_ELLIPSIS, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_NORMAL, HGDIOBJ,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, OUT_DEFAULT_PRECIS, TRANSPARENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetWindowLongPtrW, IsWindow, IsWindowVisible, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, UpdateLayeredWindow, GWLP_HWNDPARENT, HWND_TOPMOST, SWP_NOACTIVATE,
    SWP_NOOWNERZORDER, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, ULW_ALPHA, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::app::desktop_app::{pcwstr, wide_z, DesktopApp};
use crate::constants::HINT_WINDOW_CLASS_NAME;

fn gdi(handle: *mut c_void) -> HGDIOBJ {
    HGDIOBJ(handle)
}

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | ((g as u32) << 8) | ((b as u32) << 16))
}

const fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

impl DesktopApp {
    /// Legacy `EnsureDragHintWindow`.
    pub(crate) fn ensure_drag_hint_window(&mut self) -> bool {
        if !self.hint_hwnd.0.is_null() && unsafe { IsWindow(Some(self.hint_hwnd)) }.as_bool() {
            return true;
        }
        self.hint_hwnd = HWND::default();
        let owner = if self.floating_dock_visible
            && !self.floating_dock_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.floating_dock_hwnd)) }.as_bool()
        {
            Some(self.floating_dock_hwnd)
        } else {
            None
        };
        let class_name = wide_z(HINT_WINDOW_CLASS_NAME);
        let window_name = wide_z("");
        let created = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST,
                pcwstr(&class_name),
                pcwstr(&window_name),
                WS_POPUP,
                0,
                0,
                1,
                1,
                owner,
                None,
                Some(self.instance),
                None,
            )
        };
        self.hint_hwnd = created.unwrap_or_default();
        !self.hint_hwnd.0.is_null()
    }

    /// Legacy `SyncDragHintWindowOwner`. The owner only becomes the floating
    /// dock window, which lands with the floating-dock suite.
    pub(crate) fn sync_drag_hint_window_owner(&self) {
        if self.hint_hwnd.0.is_null() || !unsafe { IsWindow(Some(self.hint_hwnd)) }.as_bool() {
            return;
        }
        let requested_owner = if self.floating_dock_visible
            && !self.floating_dock_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.floating_dock_hwnd)) }.as_bool()
        {
            self.floating_dock_hwnd
        } else {
            HWND::default()
        };
        // SAFETY: reads the hint window's owner slot.
        let current_owner = HWND(
            unsafe { GetWindowLongPtrW(self.hint_hwnd, GWLP_HWNDPARENT) } as *mut c_void,
        );
        if current_owner != requested_owner {
            // SAFETY: writes the owner slot on the app-owned hint window.
            unsafe {
                SetWindowLongPtrW(
                    self.hint_hwnd,
                    GWLP_HWNDPARENT,
                    requested_owner.0 as isize,
                );
            }
        }
    }

    /// Legacy `HideDragHintWindow`.
    pub(crate) fn hide_drag_hint_window(&mut self) {
        if !self.hint_hwnd.0.is_null() && unsafe { IsWindow(Some(self.hint_hwnd)) }.as_bool() {
            // SAFETY: hides the app-owned layered window.
            unsafe {
                let _ = ShowWindow(self.hint_hwnd, SW_HIDE);
            }
        }
        self.hint_text_cache.clear();
    }

    /// Legacy `DestroyDragHintWindow`.
    pub(crate) fn destroy_drag_hint_window(&mut self) {
        if !self.hint_hwnd.0.is_null() && unsafe { IsWindow(Some(self.hint_hwnd)) }.as_bool() {
            // SAFETY: destroys the app-owned layered window.
            unsafe {
                let _ = DestroyWindow(self.hint_hwnd);
            }
        }
        self.hint_hwnd = HWND::default();
    }

    /// Legacy `ShowDragHintWindow` (client coordinates).
    pub(crate) fn show_drag_hint_window(&mut self, client_point: POINT, text: &str) {
        if text.is_empty() {
            self.hide_drag_hint_window();
            return;
        }

        // Skip the expensive GDI rebuild when only the position changed.
        if text == self.hint_text_cache
            && !self.hint_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.hint_hwnd)) }.as_bool()
            && unsafe { IsWindowVisible(self.hint_hwnd) }.as_bool()
        {
            self.sync_drag_hint_window_owner();
            let mut screen_point = client_point;
            // SAFETY: converts from the overlay's client space.
            unsafe {
                let _ = ClientToScreen(self.hwnd, &mut screen_point);
            }
            // SAFETY: moves the app-owned layered window.
            unsafe {
                let _ = SetWindowPos(
                    self.hint_hwnd,
                    Some(HWND_TOPMOST),
                    screen_point.x + 48,
                    screen_point.y + 22,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
                );
            }
            return;
        }
        self.hint_text_cache = text.to_owned();

        if !self.ensure_drag_hint_window() {
            self.hide_drag_hint_window();
            return;
        }
        self.sync_drag_hint_window_owner();

        let mut screen_point = client_point;
        // SAFETY: converts from the overlay's client space.
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut screen_point);
        }
        self.render_drag_hint_window(screen_point, text);
    }

    /// Legacy `ShowDragHintWindowScreen` (screen coordinates).
    pub(crate) fn show_drag_hint_window_screen(&mut self, screen_point: POINT, text: &str) {
        if text.is_empty() || !self.ensure_drag_hint_window() {
            self.hide_drag_hint_window();
            return;
        }
        self.sync_drag_hint_window_owner();
        self.render_drag_hint_window(screen_point, text);
    }

    /// Shared layered-window paint for both hint entry points.
    fn render_drag_hint_window(&mut self, screen_point: POINT, text: &str) {
        let face = wide_z("Segoe UI");
        // SAFETY: plain GDI drawing; every object is released below.
        unsafe {
            let screen_dc = GetDC(None);
            let font = CreateFontW(
                -15,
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
                DEFAULT_PITCH.0 as u32 | FF_DONTCARE.0 as u32,
                pcwstr(&face),
            );
            let old_font = SelectObject(screen_dc, gdi(font.0));
            let wide_text: Vec<u16> = text.encode_utf16().collect();
            let mut text_size = SIZE::default();
            let _ = GetTextExtentPoint32W(screen_dc, &wide_text, &mut text_size);
            SelectObject(screen_dc, old_font);

            let width = (text_size.cx + 24).clamp(130, 520);
            let height = (text_size.cy + 14).clamp(32, 46);
            let mut window_pos = POINT {
                x: screen_point.x + 48,
                y: screen_point.y + 22,
            };

            let monitor = MonitorFromPoint(screen_point, MONITOR_DEFAULTTONEAREST);
            let mut monitor_info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !monitor.0.is_null() && GetMonitorInfoW(monitor, &mut monitor_info).as_bool() {
                window_pos.x = window_pos.x.clamp(
                    monitor_info.rcWork.left + 8,
                    monitor_info.rcWork.right - width - 8,
                );
                window_pos.y = window_pos.y.clamp(
                    monitor_info.rcWork.top + 8,
                    monitor_info.rcWork.bottom - height - 8,
                );
            }

            let bitmap_info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let Ok(bitmap) = CreateDIBSection(
                Some(screen_dc),
                &bitmap_info,
                DIB_RGB_COLORS,
                &mut bits,
                None,
                0,
            ) else {
                let _ = DeleteObject(gdi(font.0));
                ReleaseDC(None, screen_dc);
                self.hide_drag_hint_window();
                return;
            };
            if bits.is_null() {
                let _ = DeleteObject(gdi(bitmap.0));
                let _ = DeleteObject(gdi(font.0));
                ReleaseDC(None, screen_dc);
                self.hide_drag_hint_window();
                return;
            }

            let pixels = bits.cast::<u32>();
            let background = argb(255, 255, 255, 255);
            let border = argb(255, 205, 211, 220);
            for y in 0..height {
                for x in 0..width {
                    *pixels.add((y * width + x) as usize) =
                        if x == 0 || y == 0 || x == width - 1 || y == height - 1 {
                            border
                        } else {
                            background
                        };
                }
            }

            let memory_dc = CreateCompatibleDC(Some(screen_dc));
            let old_bitmap = SelectObject(memory_dc, gdi(bitmap.0));
            let old_memory_font = SelectObject(memory_dc, gdi(font.0));
            SetBkMode(memory_dc, TRANSPARENT);
            SetTextColor(memory_dc, rgb(25, 32, 42));
            let mut text_rect = windows::Win32::Foundation::RECT {
                left: 10,
                top: 0,
                right: width - 10,
                bottom: height,
            };
            let mut draw_text = wide_text.clone();
            DrawTextW(
                memory_dc,
                &mut draw_text,
                &mut text_rect,
                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
            );

            // GDI text leaves the alpha bytes at zero; force opaque pixels.
            for index in 0..(width * height) as usize {
                let pixel = *pixels.add(index);
                let r = ((pixel >> 16) & 0xff) as u8;
                let g = ((pixel >> 8) & 0xff) as u8;
                let b = (pixel & 0xff) as u8;
                *pixels.add(index) = argb(255, r, g, b);
            }

            let source_point = POINT::default();
            let window_size = SIZE {
                cx: width,
                cy: height,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                self.hint_hwnd,
                Some(screen_dc),
                Some(&window_pos),
                Some(&window_size),
                Some(memory_dc),
                Some(&source_point),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            let _ = SetWindowPos(
                self.hint_hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
            );

            SelectObject(memory_dc, old_memory_font);
            SelectObject(memory_dc, old_bitmap);
            let _ = DeleteDC(memory_dc);
            let _ = DeleteObject(gdi(bitmap.0));
            let _ = DeleteObject(gdi(font.0));
            ReleaseDC(None, screen_dc);
        }
    }
}
