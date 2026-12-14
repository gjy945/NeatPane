//! Full-list popup for an overflowing collection panel.
//!
//! The legacy collection widget shows a "全部" tile when its members exceed the
//! panel footprint; clicking it opens a searchable grid with every member.
//! This module draws that grid with GDI, mirroring the Fluent menu look, and
//! returns the chosen item identity to the desktop session.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE};
use windows::Win32::Graphics::Gdi::{
    AlphaBlend, BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection,
    CreateFontW, CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint,
    FillRect, GetMonitorInfoW, InvalidateRect, MonitorFromWindow, SelectObject, SetBkColor,
    SetBkMode, SetTextColor, SetWindowRgn, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
    DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    FF_DONTCARE, FONT_OUTPUT_PRECISION, HBRUSH, HDC, HFONT, HGDIOBJ, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, OUT_TT_ONLY_PRECIS, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetWindowLongPtrW, GetWindowTextW, PostQuitMessage, RegisterClassW, SendMessageW,
    SetForegroundWindow, SetWindowLongPtrW, ShowWindow, TranslateMessage, CS_DROPSHADOW,
    GWLP_USERDATA, MSG, SW_SHOW, WM_CHAR, WM_COMMAND, WM_CTLCOLOREDIT, WM_DESTROY, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_SETFONT, WNDCLASSW,
    WS_CHILD, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use crate::contract::{CollectionEntry, IconImage};

const CLASS_NAME: &str = "NeatPaneCollectionPopup";
const EN_CHANGE: u32 = 0x0300;
const VK_ESCAPE: usize = 0x1B;
const EM_SETSEL: u32 = 0x00B1;
const EM_SETCUEBANNER: u32 = 0x1501;
const EM_SETMARGINS: u32 = 0x00D3;

const BG: u32 = 0x00F9_F9F9;
const BORDER: u32 = 0x00E3_E3E3;
const HOVER: u32 = 0x00EC_ECEC;
const TEXT: u32 = 0x0018_1818;
const MUTED: u32 = 0x0080_8080;
const FIELD: u32 = 0x00F0_F0F0;
const ICON_COLOR: u32 = 0x0058_5858;

const GLYPH_SEARCH: char = '\u{E721}';
const GLYPH_CLOSE: char = '\u{E711}';

const COLUMNS: usize = 6;
const PAD: f32 = 24.0;
const SEARCH_Y: f32 = 56.0;
const SEARCH_H: f32 = 38.0;
const GRID_TOP: f32 = 112.0;
const ROW_H: f32 = 104.0;
const ICON: f32 = 48.0;

struct PopupState {
    title: String,
    entries: Vec<CollectionEntry>,
    bitmaps: Vec<Option<windows::Win32::Graphics::Gdi::HBITMAP>>,
    hwnd: HWND,
    edit: HWND,
    query: String,
    hover: Option<usize>,
    scroll: usize,
    scale: f32,
    result: Option<usize>,
    done: bool,
    closing: bool,
    title_font: HFONT,
    label_font: HFONT,
    glyph_font: HFONT,
    edit_font: HFONT,
    field_brush: HBRUSH,
}

impl PopupState {
    fn px(&self, value: f32) -> i32 {
        (value * self.scale).round() as i32
    }

    fn read_query(&mut self) {
        let mut buffer = [0u16; 256];
        let length = unsafe { GetWindowTextW(self.edit, &mut buffer) };
        self.query = String::from_utf16_lossy(&buffer[..length.max(0) as usize]);
    }

    fn filtered(&self) -> Vec<usize> {
        let needle = self.query.trim().to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| needle.is_empty() || entry.label.to_lowercase().contains(&needle))
            .map(|(index, _)| index)
            .collect()
    }

    /// Returns `(width_px, height_px, cell_width_dip, height_dip)`.
    fn layout(&self) -> (i32, i32, f32, f32) {
        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rect);
        }
        let width = (rect.right - rect.left) as f32 / self.scale;
        let usable = width - PAD * 2.0;
        let cell = (usable - (COLUMNS as f32 - 1.0) * 8.0) / COLUMNS as f32;
        let height = (rect.bottom - rect.top) as f32 / self.scale;
        (rect.right, rect.bottom, cell, height)
    }

    fn filtered_rows(&self) -> usize {
        self.filtered().len().div_ceil(COLUMNS)
    }

    fn max_scroll(&self, height: f32) -> usize {
        let visible = ((height - GRID_TOP - 16.0) / ROW_H).floor().max(1.0) as usize;
        self.filtered_rows().saturating_sub(visible)
    }

    fn ensure_bitmap(&mut self, index: usize) {
        if self.bitmaps[index].is_some() {
            return;
        }
        let Some(icon) = self.entries[index].icon.as_ref() else {
            return;
        };
        self.bitmaps[index] = create_bitmap(icon);
    }

    fn entry_at(&mut self, x: f32, y: f32) -> Option<usize> {
        if y < GRID_TOP {
            return None;
        }
        let (_, _, cell, height) = self.layout();
        let usable = cell * COLUMNS as f32 + (COLUMNS as f32 - 1.0) * 8.0;
        if x < PAD || x >= PAD + usable || y >= height - 8.0 {
            return None;
        }
        let column = ((x - PAD) / (cell + 8.0)).floor() as usize;
        let row = self.scroll + ((y - GRID_TOP) / ROW_H).floor() as usize;
        if column >= COLUMNS {
            return None;
        }
        let filtered = self.filtered();
        filtered.get(row * COLUMNS + column).copied()
    }

    fn paint(&mut self, hwnd: HWND) {
        let mut paint = PAINTSTRUCT::default();
        let hdc = unsafe { BeginPaint(hwnd, &mut paint) };
        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut rect);
        }
        let width = rect.right.max(1);
        let height = rect.bottom.max(1);
        let memory = unsafe { CreateCompatibleDC(Some(hdc)) };
        let buffer = unsafe { CreateCompatibleBitmap(hdc, width, height) };
        let old = unsafe { SelectObject(memory, HGDIOBJ(buffer.0)) };
        let background = unsafe { CreateSolidBrush(COLORREF(BG)) };
        unsafe {
            FillRect(memory, &rect, background);
            let _ = DeleteObject(HGDIOBJ(background.0));
            SetBkMode(memory, TRANSPARENT);
        }

        let (_, _, cell, _) = self.layout();
        // Title and close button.
        let _ = unsafe { SelectObject(memory, HGDIOBJ(self.title_font.0)) };
        unsafe {
            SetTextColor(memory, COLORREF(TEXT));
        }
        let title_bounds = RECT {
            left: self.px(PAD),
            top: self.px(12.0),
            right: self.px(PAD + 400.0),
            bottom: self.px(46.0),
        };
        let title: Vec<u16> = self.title.encode_utf16().collect();
        unsafe {
            DrawTextW(
                memory,
                &mut title.clone(),
                &mut title_bounds.clone(),
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
        }
        let _ = unsafe { SelectObject(memory, HGDIOBJ(self.glyph_font.0)) };
        unsafe {
            SetTextColor(memory, COLORREF(MUTED));
        }
        let close_bounds = RECT {
            left: width - self.px(48.0),
            top: self.px(12.0),
            right: width - self.px(16.0),
            bottom: self.px(46.0),
        };
        let mut close: Vec<u16> = GLYPH_CLOSE.to_string().encode_utf16().collect();
        unsafe {
            DrawTextW(
                memory,
                &mut close,
                &mut close_bounds.clone(),
                DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX,
            );
        }

        // Search field.
        let field = RECT {
            left: self.px(PAD),
            top: self.px(SEARCH_Y),
            right: width - self.px(PAD),
            bottom: self.px(SEARCH_Y + SEARCH_H),
        };
        let brush = unsafe { CreateSolidBrush(COLORREF(FIELD)) };
        let pen = unsafe { CreateSolidBrush(COLORREF(0x00DD_DDDD)) };
        unsafe {
            let _ = FillRect(memory, &field, brush);
            let _ = DeleteObject(HGDIOBJ(brush.0));
            let _ = DeleteObject(HGDIOBJ(pen.0));
            SetTextColor(memory, COLORREF(ICON_COLOR));
        }
        let mut search: Vec<u16> = GLYPH_SEARCH.to_string().encode_utf16().collect();
        let search_bounds = RECT {
            left: self.px(PAD + 12.0),
            top: self.px(SEARCH_Y + 8.0),
            right: self.px(PAD + 36.0),
            bottom: self.px(SEARCH_Y + SEARCH_H - 8.0),
        };
        unsafe {
            DrawTextW(
                memory,
                &mut search,
                &mut search_bounds.clone(),
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
        }

        // Entry grid.
        let filtered = self.filtered();
        let _ = unsafe { SelectObject(memory, HGDIOBJ(self.label_font.0)) };
        let (_, _, _, client_height) = self.layout();
        let max_row = ((client_height - GRID_TOP) / ROW_H).floor().max(1.0) as usize;
        for row in 0..max_row {
            for column in 0..COLUMNS {
                let index = self.scroll * COLUMNS + row * COLUMNS + column;
                let Some(entry_index) = filtered.get(index).copied() else {
                    continue;
                };
                let left = PAD + column as f32 * (cell + 8.0);
                let top = GRID_TOP + row as f32 * ROW_H;
                let hovered = self.hover == Some(entry_index);
                if hovered {
                    let hover_rect = RECT {
                        left: self.px(left),
                        top: self.px(top),
                        right: self.px(left + cell),
                        bottom: self.px(top + ROW_H - 8.0),
                    };
                    let hover_brush = unsafe { CreateSolidBrush(COLORREF(HOVER)) };
                    unsafe {
                        FillRect(memory, &hover_rect, hover_brush);
                        let _ = DeleteObject(HGDIOBJ(hover_brush.0));
                    }
                }
                let icon_x = self.px(left + (cell - ICON) / 2.0);
                let icon_y = self.px(top + 8.0);
                self.ensure_bitmap(entry_index);
                if let (Some(bitmap), Some(icon)) = (
                    self.bitmaps[entry_index],
                    self.entries[entry_index].icon.as_ref(),
                ) {
                    let icon_dc = unsafe { CreateCompatibleDC(Some(memory)) };
                    let old_icon = unsafe { SelectObject(icon_dc, HGDIOBJ(bitmap.0)) };
                    let blend = BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        BlendFlags: 0,
                        SourceConstantAlpha: 255,
                        AlphaFormat: AC_SRC_ALPHA as u8,
                    };
                    unsafe {
                        let _ = AlphaBlend(
                            memory,
                            icon_x,
                            icon_y,
                            self.px(ICON),
                            self.px(ICON),
                            icon_dc,
                            0,
                            0,
                            icon.width as i32,
                            icon.height as i32,
                            blend,
                        );
                        let _ = SelectObject(icon_dc, old_icon);
                        let _ = DeleteDC(icon_dc);
                    }
                }
                let label_bounds = RECT {
                    left: self.px(left + 4.0),
                    top: self.px(top + ICON + 10.0),
                    right: self.px(left + cell - 4.0),
                    bottom: self.px(top + ROW_H - 10.0),
                };
                let label: Vec<u16> = self.entries[entry_index].label.encode_utf16().collect();
                unsafe {
                    SetTextColor(memory, COLORREF(TEXT));
                    DrawTextW(
                        memory,
                        &mut label.clone(),
                        &mut label_bounds.clone(),
                        DT_CENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                }
            }
        }

        if filtered.is_empty() {
            let empty_bounds = RECT {
                left: self.px(PAD),
                top: self.px(GRID_TOP + 32.0),
                right: width - self.px(PAD),
                bottom: self.px(GRID_TOP + 64.0),
            };
            let empty: Vec<u16> = "没有匹配的项目".encode_utf16().collect();
            unsafe {
                SetTextColor(memory, COLORREF(MUTED));
                DrawTextW(
                    memory,
                    &mut empty.clone(),
                    &mut empty_bounds.clone(),
                    DT_CENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            }
        }

        // Border.
        let edge = unsafe { CreateSolidBrush(COLORREF(BORDER)) };
        let outline = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::FrameRect(memory, &outline, edge);
            let _ = DeleteObject(HGDIOBJ(edge.0));
            let _ = BitBlt(hdc, 0, 0, width, height, Some(memory), 0, 0, SRCCOPY);
            let _ = SelectObject(memory, old);
            let _ = DeleteObject(HGDIOBJ(buffer.0));
            let _ = DeleteDC(memory);
        }
        unsafe {
            let _ = EndPaint(hwnd, &paint);
        }
    }

    fn move_hover(&mut self, x: f32, y: f32) {
        let next = self.entry_at(x, y);
        if next != self.hover {
            self.hover = next;
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn scroll_by(&mut self, rows: i32) {
        let (_, _, _, height) = self.layout();
        let max = self.max_scroll(height);
        let next = (self.scroll as i32 + rows).clamp(0, max as i32) as usize;
        if next != self.scroll {
            self.scroll = next;
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn finish(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.done = true;
        let _ = unsafe { ReleaseCapture() };
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl Drop for PopupState {
    fn drop(&mut self) {
        for bitmap in self.bitmaps.drain(..).flatten() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
            }
        }
        for font in [
            self.title_font,
            self.label_font,
            self.glyph_font,
            self.edit_font,
        ] {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
        }
    }
}

fn create_bitmap(icon: &IconImage) -> Option<windows::Win32::Graphics::Gdi::HBITMAP> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: icon.width as i32,
            biHeight: -(icon.height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let bitmap =
        unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) }.ok()?;
    if bits.is_null() {
        return None;
    }
    // SAFETY: `bits` points at a `width * height * 4` byte DIB section.
    unsafe {
        std::ptr::copy_nonoverlapping(icon.pixels.as_ptr(), bits.cast::<u8>(), icon.pixels.len());
    }
    Some(bitmap)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe extern "system" fn popup_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PopupState;
    if pointer.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let state = unsafe { &mut *pointer };
    match message {
        WM_PAINT => {
            state.paint(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            let x = loword(lparam.0) as f32 / state.scale;
            let y = hiword(lparam.0) as f32 / state.scale;
            state.move_hover(x, y);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = loword(lparam.0) as f32 / state.scale;
            let y = hiword(lparam.0) as f32 / state.scale;
            let (width_px, _, _, height) = state.layout();
            let width = width_px as f32 / state.scale;
            let outside = x < 0.0 || y < 0.0 || x >= width || y >= height;
            let close_button = y < 46.0 && x > width - 56.0;
            if outside || close_button {
                state.finish();
            } else if let Some(index) = state.entry_at(x, y) {
                state.result = Some(index);
                state.finish();
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
            state.scroll_by(if delta < 0 { 3 } else { -3 });
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut c_void);
            unsafe {
                SetBkColor(hdc, COLORREF(FIELD));
                SetTextColor(hdc, COLORREF(TEXT));
            }
            LRESULT(state.field_brush.0 as isize)
        }
        WM_COMMAND => {
            let code = (wparam.0 >> 16) as u32;
            if code == EN_CHANGE {
                state.read_query();
                state.scroll = 0;
                state.hover = None;
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_CHAR => LRESULT(0),
        WM_DESTROY => LRESULT(0),
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn key_code(message: &MSG) -> usize {
    // SAFETY: `WPARAM` is a transparent wrapper around `usize`.
    let raw = unsafe { std::mem::transmute::<WPARAM, usize>(message.wParam) };
    raw & 0xFFFF
}

fn loword(value: isize) -> i32 {
    (value & 0xFFFF) as u16 as i16 as i32
}

fn hiword(value: isize) -> i32 {
    ((value >> 16) & 0xFFFF) as u16 as i16 as i32
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn create_font(size: f32, weight: i32, family: &[u16]) -> HFONT {
    unsafe {
        CreateFontW(
            -size.round() as i32,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            FONT_OUTPUT_PRECISION(OUT_TT_ONLY_PRECIS.0),
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(family.as_ptr()),
        )
    }
}

/// Shows the full member list of a collection.
///
/// Returns the chosen entry id, or `None` when dismissed.
#[must_use]
pub fn show_collection(owner: HWND, title: &str, entries: Vec<CollectionEntry>) -> Option<String> {
    if entries.is_empty() {
        return None;
    }
    ensure_class();
    let dpi = unsafe { GetDpiForWindow(owner) };
    let scale = (if dpi == 0 { 96 } else { dpi }) as f32 / 96.0;

    let mut monitor = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `monitor` is a valid MONITORINFO for the query.
    let monitor_ok = unsafe {
        let handle = MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(handle, &mut monitor)
    }
    .as_bool();
    let area = if monitor_ok {
        monitor.rcWork
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    };
    let width = ((area.right - area.left) as f32 * 0.62).clamp(640.0 * scale, 900.0 * scale);
    let height = ((area.bottom - area.top) as f32 * 0.66).clamp(480.0 * scale, 720.0 * scale);
    let left = area.left + ((area.right - area.left) as f32 - width) as i32 / 2;
    let top = area.top + ((area.bottom - area.top) as f32 - height) as i32 / 2;

    let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }
        .map(|module| HINSTANCE(module.0))
        .unwrap_or_default();
    let family = wide("Segoe UI");
    let glyph_family = wide("Segoe MDL2 Assets");
    let state = Box::new(PopupState {
        title: title.to_owned(),
        bitmaps: vec![None; entries.len()],
        entries,
        hwnd: HWND::default(),
        edit: HWND::default(),
        query: String::new(),
        hover: None,
        scroll: 0,
        scale,
        result: None,
        done: false,
        closing: false,
        title_font: create_font(20.0 * scale, 600, &family),
        label_font: create_font(12.5 * scale, 400, &family),
        glyph_font: create_font(13.0 * scale, 400, &glyph_family),
        edit_font: create_font(13.0 * scale, 400, &family),
        field_brush: unsafe { CreateSolidBrush(COLORREF(FIELD)) },
    });
    let pointer = Box::into_raw(state);

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            PCWSTR(wide(CLASS_NAME).as_ptr()),
            PCWSTR(wide(title).as_ptr()),
            WS_POPUP,
            left,
            top,
            width as i32,
            height as i32,
            None,
            None,
            Some(instance),
            Some(pointer.cast()),
        )
    };
    let Ok(hwnd) = hwnd else {
        unsafe { drop(Box::from_raw(pointer)) };
        return None;
    };
    unsafe {
        (*pointer).hwnd = hwnd;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
        let preference = 2i32; // DWMWCP_ROUND
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&preference as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );
        let radius = (*pointer).px(10.0);
        let region = CreateRoundRectRgn(0, 0, width as i32 + 1, height as i32 + 1, radius, radius);
        SetWindowRgn(hwnd, Some(region), true);
    }

    let edit = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            PCWSTR::null(),
            WS_CHILD | WS_VISIBLE,
            (*pointer).px(PAD + 38.0),
            (*pointer).px(SEARCH_Y + 8.0),
            width as i32 - (*pointer).px(PAD * 2.0 + 50.0),
            (*pointer).px(SEARCH_H - 16.0),
            Some(hwnd),
            None,
            Some(instance),
            None,
        )
    };
    if let Ok(edit) = edit {
        unsafe {
            (*pointer).edit = edit;
            SendMessageW(
                edit,
                WM_SETFONT,
                Some(WPARAM((*pointer).edit_font.0 as usize)),
                Some(LPARAM(1)),
            );
            SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            SendMessageW(edit, EM_SETMARGINS, Some(WPARAM(0)), Some(LPARAM(4)));
            let cue = wide("搜索");
            SendMessageW(
                edit,
                EM_SETCUEBANNER,
                Some(WPARAM(1)),
                Some(LPARAM(cue.as_ptr() as isize)),
            );
        }
    }

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        SetCapture(hwnd);
        if !(*pointer).edit.is_invalid() {
            let _ = SetFocus(Some((*pointer).edit));
        } else {
            let _ = SetFocus(Some(hwnd));
        }
        (*pointer).read_query();
    }

    let mut message = MSG::default();
    loop {
        if unsafe { (*pointer).done } {
            break;
        }
        let result = unsafe { GetMessageW(&mut message, None, 0, 0) };
        if result.0 <= 0 {
            if result.0 == 0 {
                unsafe { PostQuitMessage(0) };
            }
            break;
        }
        if message.message == WM_KEYDOWN {
            let key = key_code(&message);
            if key == VK_ESCAPE {
                unsafe { (*pointer).finish() };
                break;
            }
        }
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }

    unsafe {
        (*pointer).closing = true;
        let _ = ReleaseCapture();
        if !(*pointer).hwnd.is_invalid() {
            let _ = DestroyWindow((*pointer).hwnd);
        }
    }
    let result = unsafe {
        let state: &PopupState = &*pointer;
        state.result.map(|index| state.entries[index].id.clone())
    };
    unsafe { drop(Box::from_raw(pointer)) };
    result
}

fn ensure_class() {
    static REGISTERED: AtomicBool = AtomicBool::new(false);
    if REGISTERED.load(Ordering::Relaxed) {
        return;
    }
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }
        .map(|module| HINSTANCE(module.0))
        .unwrap_or_default();
    let class = WNDCLASSW {
        style: CS_DROPSHADOW,
        lpfnWndProc: Some(popup_proc),
        hInstance: instance,
        lpszClassName: PCWSTR(wide(CLASS_NAME).as_ptr()),
        ..Default::default()
    };
    // SAFETY: registering our own class name is safe to attempt once.
    unsafe {
        let _ = RegisterClassW(&class);
    }
    REGISTERED.store(true, Ordering::Relaxed);
}
