//! Fluent-style popup menu drawn by GDI, matching the legacy NeatPane menus.
//!
//! The native Win32 menu cannot draw the legacy horizontal quick-action row or
//! the Fluent glyph icons, so this module owns a small popup window per depth
//! and runs a modal message loop while it is open. Leaf commands are returned
//! as `usize` ids that the desktop session maps to `DesktopAction`s.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW,
    CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect,
    FrameRect, GetMonitorInfoW, GetStockObject, GetTextExtentPoint32W, InvalidateRect,
    MonitorFromPoint, RoundRect, SelectObject, SetBkMode, SetTextColor, SetWindowRgn,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER,
    DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FONT_OUTPUT_PRECISION,
    HDC, HFONT, HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST, NULL_BRUSH, OUT_DEFAULT_PRECIS,
    OUT_TT_ONLY_PRECIS, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetCursorPos,
    GetMessageW, GetSystemMetrics, GetWindowLongPtrW, PostQuitMessage, RegisterClassW,
    SetForegroundWindow, SetWindowLongPtrW, ShowWindow, TranslateMessage, CS_DROPSHADOW,
    GWLP_USERDATA, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SW_SHOWNOACTIVATE, WM_ACTIVATE,
    WM_CAPTURECHANGED, WM_CHAR, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WM_SETCURSOR,
    WM_SYSKEYDOWN, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

const CLASS_NAME: &str = "NeatPaneFluentMenu";
const WA_INACTIVE: usize = 0;
const VK_ESCAPE: u16 = 0x1B;
const VK_RETURN: u16 = 0x0D;
const VK_UP: u16 = 0x26;
const VK_DOWN: u16 = 0x28;
const VK_LEFT: u16 = 0x25;
const VK_RIGHT: u16 = 0x27;
const VK_HOME: u16 = 0x24;
const VK_END: u16 = 0x23;

const BG: u32 = 0x00F9_F9F9;
const BORDER: u32 = 0x00E3_E3E3;
const HOVER: u32 = 0x00EC_ECEC;
const TEXT: u32 = 0x0018_1818;
const MUTED: u32 = 0x0096_9696;
const SEPARATOR: u32 = 0x00E7_E7E7;
const ICON: u32 = 0x004A_4A4A;
const CHECK: char = '\u{E73E}';
const CHEVRON: char = '\u{E76C}';

/// One entry in a popup menu.
#[derive(Clone, Debug)]
pub struct MenuItem {
    /// Display text.
    pub label: String,
    /// Segoe MDL2 Assets glyph shown in the icon column.
    pub icon: Option<char>,
    /// Command id returned when the entry is chosen.
    pub command: usize,
    /// Whether the entry can be chosen.
    pub enabled: bool,
    /// Whether a check mark replaces the icon.
    pub checked: bool,
    /// Whether the entry belongs to the top quick-action row.
    pub quick: bool,
    /// Submenu entries; when non-empty `command` is ignored.
    pub children: Vec<MenuItem>,
}

impl MenuItem {
    /// Creates a normal command entry.
    #[must_use]
    pub fn new(label: impl Into<String>, icon: Option<char>, command: usize) -> Self {
        Self {
            label: label.into(),
            icon,
            command,
            enabled: true,
            checked: false,
            quick: false,
            children: Vec::new(),
        }
    }

    /// Creates a separator entry.
    #[must_use]
    pub fn separator() -> Self {
        Self {
            label: String::new(),
            icon: None,
            command: 0,
            enabled: false,
            checked: false,
            quick: false,
            children: Vec::new(),
        }
    }

    /// Creates a submenu entry.
    #[must_use]
    pub fn submenu(label: impl Into<String>, icon: Option<char>, children: Vec<MenuItem>) -> Self {
        Self {
            label: label.into(),
            icon,
            command: 0,
            enabled: true,
            checked: false,
            quick: false,
            children,
        }
    }

    /// Marks the entry as a top-row quick action.
    #[must_use]
    pub fn quick(mut self) -> Self {
        self.quick = true;
        self
    }

    /// Sets the enabled state.
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Sets the checked state.
    #[must_use]
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    fn is_separator(&self) -> bool {
        self.label.is_empty() && self.icon.is_none() && self.children.is_empty()
    }
}

struct Row {
    entry: usize,
    rect: RECT,
    quick: bool,
}

struct Popup {
    hwnd: HWND,
    items: Vec<MenuItem>,
    rows: Vec<Row>,
    depth: usize,
    parent_item: usize,
    origin: POINT,
    size: SIZE,
    hover: Option<usize>,
    selected: Option<usize>,
}

impl Popup {
    fn contains(&self, point: POINT) -> bool {
        point.x >= self.origin.x
            && point.y >= self.origin.y
            && point.x < self.origin.x + self.size.cx
            && point.y < self.origin.y + self.size.cy
    }

    fn row_at(&self, point: POINT) -> Option<&Row> {
        let client = POINT {
            x: point.x - self.origin.x,
            y: point.y - self.origin.y,
        };
        self.rows.iter().find(|row| {
            client.x >= row.rect.left
                && client.x < row.rect.right
                && client.y >= row.rect.top
                && client.y < row.rect.bottom
        })
    }

    fn selectable(&self, entry: usize) -> bool {
        self.items
            .get(entry)
            .is_some_and(|item| !item.is_separator() && item.enabled)
    }
}

struct MenuController {
    root_items: Vec<MenuItem>,
    popups: Vec<Popup>,
    scale: f32,
    text_font: HFONT,
    quick_text_font: HFONT,
    icon_font: HFONT,
    quick_icon_font: HFONT,
    measure_dc: HDC,
    running: bool,
    closing: bool,
    armed: bool,
    result: Option<usize>,
}

impl MenuController {
    fn new(items: Vec<MenuItem>, dpi: u32) -> Self {
        let scale = (dpi.max(96) as f32 / 96.0).clamp(1.0, 3.0);
        let s = |value: f32| (value * scale).round().max(1.0) as i32;
        let font = |height: i32, face: PCWSTR, precision: u8| unsafe {
            CreateFontW(
                -height,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                FONT_OUTPUT_PRECISION(precision),
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                face,
            )
        };
        // SAFETY: the GDI objects are process-owned and released in Drop.
        let (text_font, quick_text_font, icon_font, quick_icon_font, measure_dc) = unsafe {
            (
                font(s(13.0), w!("Segoe UI"), OUT_DEFAULT_PRECIS.0),
                font(s(10.0), w!("Segoe UI"), OUT_DEFAULT_PRECIS.0),
                font(s(16.0), w!("Segoe MDL2 Assets"), OUT_TT_ONLY_PRECIS.0),
                font(s(20.0), w!("Segoe MDL2 Assets"), OUT_TT_ONLY_PRECIS.0),
                CreateCompatibleDC(None),
            )
        };
        Self {
            root_items: items,
            popups: Vec::new(),
            scale,
            text_font,
            quick_text_font,
            icon_font,
            quick_icon_font,
            measure_dc,
            running: true,
            closing: false,
            armed: false,
            result: None,
        }
    }

    fn s(&self, value: f32) -> i32 {
        (value * self.scale).round().max(1.0) as i32
    }

    fn measure(&self, text: &str, font: HFONT) -> i32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut size = SIZE::default();
        // SAFETY: `measure_dc` is a live memory DC; the font is selected only
        // for the measurement.
        unsafe {
            let previous = SelectObject(self.measure_dc, HGDIOBJ(font.0));
            let ok = GetTextExtentPoint32W(self.measure_dc, &wide, &mut size);
            SelectObject(self.measure_dc, previous);
            if ok.as_bool() {
                size.cx
            } else {
                (text.chars().count() as i32) * self.s(8.0)
            }
        }
    }

    fn build_popup(&self, items: Vec<MenuItem>, depth: usize, parent_item: usize) -> Popup {
        let item_height = self.s(30.0);
        let separator_height = self.s(9.0);
        let quick_height = self.s(54.0);
        let icon_width = self.s(26.0);
        let right_pad = self.s(12.0);
        let arrow_width = self.s(18.0);
        let vertical_pad = self.s(6.0);

        let quick_count = items.iter().filter(|item| item.quick).count();
        let quick_cell = items
            .iter()
            .filter(|item| item.quick)
            .map(|item| self.measure(&item.label, self.quick_text_font) + self.s(22.0))
            .max()
            .unwrap_or(0)
            .max(self.s(52.0));
        let quick_width = if quick_count > 0 {
            quick_cell * quick_count as i32 + self.s(16.0)
        } else {
            0
        };

        let mut list_width = self.s(170.0);
        for item in items.iter().filter(|item| !item.quick) {
            if item.is_separator() {
                continue;
            }
            let check = if item.checked { self.s(22.0) } else { 0 };
            let arrow = if item.children.is_empty() {
                0
            } else {
                arrow_width
            };
            let width = self.s(10.0)
                + icon_width
                + check
                + self.measure(&item.label, self.text_font)
                + arrow
                + right_pad;
            list_width = list_width.max(width);
        }
        let width = list_width.max(quick_width);

        let mut y = vertical_pad;
        let mut rows = Vec::new();
        if quick_count > 0 {
            let mut x = self.s(8.0);
            for (entry, item) in items.iter().enumerate() {
                if !item.quick {
                    continue;
                }
                rows.push(Row {
                    entry,
                    rect: RECT {
                        left: x,
                        top: y,
                        right: x + quick_cell,
                        bottom: y + quick_height,
                    },
                    quick: true,
                });
                x += quick_cell;
            }
            y += quick_height + self.s(7.0);
        }
        for (entry, item) in items.iter().enumerate() {
            if item.quick {
                continue;
            }
            let height = if item.is_separator() {
                separator_height
            } else {
                item_height
            };
            rows.push(Row {
                entry,
                rect: RECT {
                    left: self.s(6.0),
                    top: y,
                    right: width - self.s(6.0),
                    bottom: y + height,
                },
                quick: false,
            });
            y += height;
        }
        y += vertical_pad;

        Popup {
            hwnd: HWND(std::ptr::null_mut()),
            items,
            rows,
            depth,
            parent_item,
            origin: POINT::default(),
            size: SIZE { cx: width, cy: y },
            hover: None,
            selected: None,
        }
    }

    fn create_popup(&mut self, popup: Popup, x: i32, y: i32) -> bool {
        let (x, y) = clamp_to_monitor(x, y, popup.size);
        let class: Vec<u16> = CLASS_NAME.encode_utf16().chain([0]).collect();
        let instance = match unsafe { GetModuleHandleW(None) } {
            Ok(module) => HINSTANCE(module.0),
            Err(_) => HINSTANCE::default(),
        };
        let mut ex_style = WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        if popup.depth > 0 {
            ex_style |= WS_EX_NOACTIVATE;
        }
        // SAFETY: the class is registered and the popup has no owner.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                PCWSTR(class.as_ptr()),
                w!(""),
                WS_POPUP,
                x,
                y,
                popup.size.cx,
                popup.size.cy,
                None,
                None,
                Some(instance),
                None,
            )
        };
        let Ok(hwnd) = hwnd else {
            return false;
        };
        let root = popup.depth == 0;
        let mut popup = popup;
        popup.hwnd = hwnd;
        popup.origin = POINT { x, y };
        self.popups.push(popup);
        // SAFETY: the new window is owned by this thread; the controller
        // outlives it.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, self as *mut MenuController as isize);
            let preference = DWMWCP_ROUND;
            let rounded = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &preference as *const _ as *const c_void,
                std::mem::size_of_val(&preference) as u32,
            )
            .is_ok();
            if !rounded {
                let width = self.popups.last().map_or(1, |popup| popup.size.cx);
                let height = self.popups.last().map_or(1, |popup| popup.size.cy);
                let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, 16, 16);
                if !region.0.is_null() {
                    let _ = SetWindowRgn(hwnd, Some(region), false);
                }
            }
            if root {
                let _ = ShowWindow(hwnd, SW_SHOW);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
        true
    }

    fn open_root(&mut self, x: i32, y: i32) -> bool {
        let items = std::mem::take(&mut self.root_items);
        let popup = self.build_popup(items, 0, 0);
        self.create_popup(popup, x, y)
    }

    fn index_of(&self, hwnd: HWND) -> Option<usize> {
        self.popups.iter().position(|popup| popup.hwnd == hwnd)
    }

    fn popup_at(&self, point: POINT) -> Option<usize> {
        self.popups.iter().rposition(|popup| popup.contains(point))
    }

    fn close_deeper_than(&mut self, depth: usize) {
        while self.popups.len() > depth + 1 {
            if let Some(popup) = self.popups.pop() {
                // SAFETY: the popup window is owned by this thread.
                unsafe {
                    let _ = DestroyWindow(popup.hwnd);
                }
            }
        }
    }

    fn close_all(&mut self) {
        while let Some(popup) = self.popups.pop() {
            // SAFETY: the popup window is owned by this thread.
            unsafe {
                SetWindowLongPtrW(popup.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(popup.hwnd);
            }
        }
    }

    fn invalidate(&self, index: usize) {
        if let Some(popup) = self.popups.get(index) {
            // SAFETY: repainting only reads menu state.
            unsafe {
                let _ = InvalidateRect(Some(popup.hwnd), None, false);
            }
        }
    }

    fn set_hover(&mut self, index: usize, hover: Option<usize>) {
        let mut changed = false;
        if let Some(popup) = self.popups.get_mut(index) {
            if popup.hover != hover {
                popup.hover = hover;
                changed = true;
            }
            if hover.is_some() {
                popup.selected = None;
            }
        }
        if changed {
            self.invalidate(index);
        }
    }

    fn set_selected(&mut self, index: usize, selected: Option<usize>) {
        let mut changed = false;
        if let Some(popup) = self.popups.get_mut(index) {
            if popup.selected != selected {
                popup.selected = selected;
                changed = true;
            }
            popup.hover = None;
        }
        if changed {
            self.invalidate(index);
        }
    }

    fn open_children(&mut self, index: usize, entry: usize) {
        let Some((children, depth, parent_origin, parent_width, row)) =
            self.popups.get(index).and_then(|popup| {
                let item = popup.items.get(entry)?;
                if item.children.is_empty() || !item.enabled {
                    return None;
                }
                if self.popups.len() > index + 1
                    && self.popups[index + 1].parent_item == entry
                    && self.popups[index + 1].depth == popup.depth + 1
                {
                    return None;
                }
                let row = popup
                    .rows
                    .iter()
                    .find(|row| row.entry == entry)
                    .map(|row| row.rect)?;
                Some((
                    item.children.clone(),
                    popup.depth,
                    popup.origin,
                    popup.size.cx,
                    row,
                ))
            })
        else {
            return;
        };
        self.close_deeper_than(index);
        let popup = self.build_popup(children, depth + 1, entry);
        let mut x = parent_origin.x + parent_width - self.s(4.0);
        let mut y = parent_origin.y + row.top - self.s(6.0);
        let work = monitor_work_area(POINT { x, y });
        if x + popup.size.cx > work.right {
            x = parent_origin.x - popup.size.cx + self.s(4.0);
        }
        if y + popup.size.cy > work.bottom {
            y = work.bottom - popup.size.cy;
        }
        let _ = self.create_popup(popup, x, y);
    }

    fn on_mouse_move(&mut self, point: POINT) {
        let Some(index) = self.popup_at(point) else {
            for index in 0..self.popups.len() {
                self.set_hover(index, None);
            }
            return;
        };
        let row = self.popups[index].row_at(point).map(|row| row.entry);
        self.set_hover(index, row);
        if let Some(entry) = row {
            let has_children = self.popups[index]
                .items
                .get(entry)
                .is_some_and(|item| !item.children.is_empty() && item.enabled);
            if has_children {
                self.open_children(index, entry);
            } else {
                self.close_deeper_than(index);
            }
        }
    }

    fn on_click(&mut self, point: POINT) {
        let Some(index) = self.popup_at(point) else {
            self.cancel();
            return;
        };
        let entry = self.popups[index].row_at(point).map(|row| row.entry);
        if let Some(entry) = entry {
            self.activate(index, entry);
        }
    }

    fn activate(&mut self, index: usize, entry: usize) {
        let Some(item) = self.popups[index].items.get(entry).cloned() else {
            return;
        };
        if !item.enabled || item.is_separator() {
            return;
        }
        if !item.children.is_empty() {
            self.open_children(index, entry);
            return;
        }
        self.result = Some(item.command);
        self.running = false;
    }

    fn on_key(&mut self, key: u16) {
        let Some(index) = self.popups.len().checked_sub(1) else {
            return;
        };
        match key {
            VK_ESCAPE => {
                if index == 0 {
                    self.cancel();
                } else {
                    self.close_deeper_than(index.saturating_sub(1));
                }
            }
            VK_UP | VK_DOWN | VK_HOME | VK_END => {
                let selectable: Vec<usize> = self.popups[index]
                    .rows
                    .iter()
                    .map(|row| row.entry)
                    .filter(|entry| self.popups[index].selectable(*entry))
                    .collect();
                if selectable.is_empty() {
                    return;
                }
                let current = self.popups[index]
                    .selected
                    .and_then(|entry| selectable.iter().position(|item| *item == entry));
                let next = match key {
                    VK_HOME => 0,
                    VK_END => selectable.len() - 1,
                    VK_UP => match current {
                        Some(0) | None => selectable.len() - 1,
                        Some(position) => position - 1,
                    },
                    _ => match current {
                        Some(position) if position + 1 < selectable.len() => position + 1,
                        _ => 0,
                    },
                };
                self.set_selected(index, Some(selectable[next]));
            }
            VK_RIGHT => {
                if let Some(entry) = self.popups[index].selected {
                    self.open_children(index, entry);
                    if let Some(child) = self.popups.get_mut(index + 1) {
                        child.selected = first_selectable(&child.items);
                    }
                }
            }
            VK_LEFT => {
                if index > 0 {
                    self.close_deeper_than(index - 1);
                }
            }
            VK_RETURN => {
                let entry = self.popups[index].hover.or(self.popups[index].selected);
                if let Some(entry) = entry {
                    self.activate(index, entry);
                }
            }
            _ => {}
        }
    }

    fn cancel(&mut self) {
        self.running = false;
        self.result = None;
    }

    fn paint(&self, hwnd: HWND) {
        let Some(index) = self.index_of(hwnd) else {
            return;
        };
        let popup = &self.popups[index];
        // SAFETY: painting happens on the owning thread inside WM_PAINT.
        unsafe {
            let mut paint = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut paint);
            let mut rect = RECT::default();
            let _ = GetClientRect(hwnd, &mut rect);
            if rect.right <= 0 || rect.bottom <= 0 {
                let _ = EndPaint(hwnd, &paint);
                return;
            }
            let memory = CreateCompatibleDC(Some(hdc));
            let bitmap = CreateCompatibleBitmap(hdc, rect.right, rect.bottom);
            let previous = SelectObject(memory, HGDIOBJ(bitmap.0));

            let bg = solid(BG);
            FillRect(memory, &rect, bg);
            let _ = DeleteObject(HGDIOBJ(bg.0));
            SetBkMode(memory, TRANSPARENT);

            for row in &popup.rows {
                let Some(item) = popup.items.get(row.entry) else {
                    continue;
                };
                if item.is_separator() {
                    let line = solid(SEPARATOR);
                    let middle = row.rect.top + (row.rect.bottom - row.rect.top) / 2;
                    let line_rect = RECT {
                        left: row.rect.left + self.s(8.0),
                        top: middle,
                        right: row.rect.right - self.s(8.0),
                        bottom: middle + 1,
                    };
                    FillRect(memory, &line_rect, line);
                    let _ = DeleteObject(HGDIOBJ(line.0));
                    continue;
                }
                let highlighted =
                    popup.hover == Some(row.entry) || popup.selected == Some(row.entry);
                if highlighted {
                    let brush = solid(HOVER);
                    let null_pen = GetStockObject(NULL_BRUSH);
                    let old_brush = SelectObject(memory, HGDIOBJ(brush.0));
                    let old_pen = SelectObject(memory, null_pen);
                    let _ = RoundRect(
                        memory,
                        row.rect.left,
                        row.rect.top,
                        row.rect.right,
                        row.rect.bottom,
                        8,
                        8,
                    );
                    let _ = SelectObject(memory, old_brush);
                    let _ = SelectObject(memory, old_pen);
                    let _ = DeleteObject(HGDIOBJ(brush.0));
                }
                if row.quick {
                    self.draw_quick(memory, item, &row.rect);
                } else {
                    self.draw_item(memory, item, &row.rect);
                }
            }

            let border = solid(BORDER);
            let _ = FrameRect(memory, &rect, border);
            let _ = DeleteObject(HGDIOBJ(border.0));
            let _ = BitBlt(
                hdc,
                0,
                0,
                rect.right,
                rect.bottom,
                Some(memory),
                0,
                0,
                SRCCOPY,
            );
            let _ = SelectObject(memory, previous);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(memory);
            let _ = EndPaint(hwnd, &paint);
        }
    }

    #[allow(unsafe_op_in_unsafe_fn)]
    unsafe fn draw_item(&self, hdc: HDC, item: &MenuItem, rect: &RECT) {
        let color = if item.enabled { ICON } else { MUTED };
        if item.checked {
            self.draw_glyph(hdc, CHECK, self.s(11.0), self.s(15.0), rect, color);
        } else if let Some(glyph) = item.icon {
            self.draw_glyph(hdc, glyph, self.s(10.0), self.s(16.0), rect, color);
        }
        let text_left = rect.left + self.s(10.0) + self.s(26.0);
        let text_right = if item.children.is_empty() {
            rect.right - self.s(10.0)
        } else {
            rect.right - self.s(26.0)
        };
        SetTextColor(hdc, colorref(if item.enabled { TEXT } else { MUTED }));
        let previous = SelectObject(hdc, HGDIOBJ(self.text_font.0));
        let mut wide: Vec<u16> = item.label.encode_utf16().collect();
        let mut text_rect = RECT {
            left: text_left,
            top: rect.top,
            right: text_right,
            bottom: rect.bottom,
        };
        DrawTextW(
            hdc,
            &mut wide,
            &mut text_rect,
            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        let _ = SelectObject(hdc, previous);
        if !item.children.is_empty() {
            self.draw_glyph(
                hdc,
                CHEVRON,
                rect.right - self.s(24.0),
                self.s(12.0),
                rect,
                if item.enabled { ICON } else { MUTED },
            );
        }
    }

    #[allow(unsafe_op_in_unsafe_fn)]
    unsafe fn draw_quick(&self, hdc: HDC, item: &MenuItem, rect: &RECT) {
        let color = if item.enabled { ICON } else { MUTED };
        if let Some(glyph) = item.icon {
            let previous = SelectObject(hdc, HGDIOBJ(self.quick_icon_font.0));
            SetTextColor(hdc, colorref(color));
            let mut wide = [glyph as u16];
            let mut glyph_rect = RECT {
                left: rect.left,
                top: rect.top + self.s(5.0),
                right: rect.right,
                bottom: rect.top + self.s(31.0),
            };
            DrawTextW(
                hdc,
                &mut wide,
                &mut glyph_rect,
                DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX,
            );
            let _ = SelectObject(hdc, previous);
        }
        SetTextColor(hdc, colorref(if item.enabled { TEXT } else { MUTED }));
        let previous = SelectObject(hdc, HGDIOBJ(self.quick_text_font.0));
        let mut wide: Vec<u16> = item.label.encode_utf16().collect();
        let mut text_rect = RECT {
            left: rect.left + self.s(2.0),
            top: rect.top + self.s(31.0),
            right: rect.right - self.s(2.0),
            bottom: rect.bottom - self.s(2.0),
        };
        DrawTextW(
            hdc,
            &mut wide,
            &mut text_rect,
            DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        let _ = SelectObject(hdc, previous);
    }

    #[allow(unsafe_op_in_unsafe_fn)]
    unsafe fn draw_glyph(
        &self,
        hdc: HDC,
        glyph: char,
        left: i32,
        size: i32,
        rect: &RECT,
        color: u32,
    ) {
        let previous = SelectObject(hdc, HGDIOBJ(self.icon_font.0));
        SetTextColor(hdc, colorref(color));
        let mut wide = [glyph as u16];
        let mut glyph_rect = RECT {
            left: rect.left + left,
            top: rect.top,
            right: rect.left + left + size + self.s(8.0),
            bottom: rect.bottom,
        };
        DrawTextW(
            hdc,
            &mut wide,
            &mut glyph_rect,
            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
        let _ = SelectObject(hdc, previous);
    }
}

impl Drop for MenuController {
    fn drop(&mut self) {
        self.close_all();
        // SAFETY: these GDI objects were created in `new` and are no longer used.
        unsafe {
            for font in [
                self.text_font,
                self.quick_text_font,
                self.icon_font,
                self.quick_icon_font,
            ] {
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
            let _ = DeleteDC(self.measure_dc);
        }
    }
}

fn first_selectable(items: &[MenuItem]) -> Option<usize> {
    items
        .iter()
        .position(|item| !item.is_separator() && item.enabled)
}

fn solid(color: u32) -> windows::Win32::Graphics::Gdi::HBRUSH {
    // SAFETY: creating a solid brush has no preconditions.
    unsafe { CreateSolidBrush(colorref(color)) }
}

fn colorref(color: u32) -> COLORREF {
    let r = (color >> 16) & 0xFF;
    let g = (color >> 8) & 0xFF;
    let b = color & 0xFF;
    COLORREF(r | (g << 8) | (b << 16))
}

fn monitor_work_area(point: POINT) -> RECT {
    // SAFETY: the monitor lookup accepts any point and a valid out-structure.
    unsafe {
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            info.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: GetSystemMetrics(SM_CXSCREEN),
                bottom: GetSystemMetrics(SM_CYSCREEN),
            }
        }
    }
}

fn clamp_to_monitor(x: i32, y: i32, size: SIZE) -> (i32, i32) {
    let area = monitor_work_area(POINT { x, y });
    let x = x.clamp(area.left, (area.right - size.cx).max(area.left));
    let y = y.clamp(area.top, (area.bottom - size.cy).max(area.top));
    (x, y)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe extern "system" fn menu_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut MenuController;
    if pointer.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let controller = unsafe { &mut *pointer };
    match message {
        WM_PAINT => {
            controller.paint(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            let mut point = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut point);
            }
            controller.on_mouse_move(point);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => LRESULT(0),
        WM_LBUTTONUP => {
            let mut point = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut point);
            }
            controller.on_click(point);
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            controller.cancel();
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            controller.on_key(wparam.0 as u16);
            LRESULT(0)
        }
        WM_CHAR => LRESULT(0),
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == WA_INACTIVE && controller.armed && !controller.closing {
                controller.cancel();
            }
            LRESULT(0)
        }
        WM_KILLFOCUS | WM_CAPTURECHANGED => {
            if controller.armed && !controller.closing {
                controller.cancel();
            }
            LRESULT(0)
        }
        WM_TIMER | WM_SETCURSOR => LRESULT(0),
        WM_DESTROY => LRESULT(0),
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// Registers the menu window class once per process.
fn ensure_class() {
    static REGISTERED: AtomicBool = AtomicBool::new(false);
    if REGISTERED.load(Ordering::Relaxed) {
        return;
    }
    let class: Vec<u16> = CLASS_NAME.encode_utf16().chain([0]).collect();
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }
        .map(|module| HINSTANCE(module.0))
        .unwrap_or_default();
    let window = WNDCLASSW {
        style: CS_DROPSHADOW,
        lpfnWndProc: Some(menu_proc),
        hInstance: instance,
        lpszClassName: PCWSTR(class.as_ptr()),
        ..Default::default()
    };
    // SAFETY: registering our own class name is safe to attempt once.
    unsafe {
        let _ = RegisterClassW(&window);
    }
    REGISTERED.store(true, Ordering::Relaxed);
}

/// Shows `items` as a modal popup menu at screen coordinates `(x, y)`.
///
/// Returns the chosen leaf command, or `None` when the user dismissed it.
#[must_use]
pub fn show_menu(owner: HWND, x: i32, y: i32, items: Vec<MenuItem>) -> Option<usize> {
    ensure_class();
    let dpi = {
        let dpi = unsafe { GetDpiForWindow(owner) };
        if dpi == 0 {
            96
        } else {
            dpi
        }
    };
    let pointer = Box::into_raw(Box::new(MenuController::new(items, dpi)));
    // SAFETY: the controller lives until the loop below ends.
    let opened = unsafe { (*pointer).open_root(x, y) };
    if !opened {
        // SAFETY: `open_root` failed without keeping any window alive.
        unsafe { drop(Box::from_raw(pointer)) };
        return None;
    }
    let root = unsafe { (*pointer).popups.first().map(|popup| popup.hwnd) }?;
    // SAFETY: the root window is live; capture and focus route every input
    // message to it while the menu is open.
    unsafe {
        let _ = ShowWindow(root, SW_SHOW);
        let _ = SetForegroundWindow(root);
        SetCapture(root);
        let _ = SetFocus(Some(root));
        (*pointer).armed = true;
    }

    let mut message = MSG::default();
    loop {
        // SAFETY: no mutable reference is held across message dispatch.
        let running = unsafe { (*pointer).running };
        if !running {
            break;
        }
        let result = unsafe { GetMessageW(&mut message, None, 0, 0) };
        if result.0 <= 0 {
            if result.0 == 0 {
                // SAFETY: re-posting WM_QUIT lets the outer desktop loop exit.
                unsafe { PostQuitMessage(message.wParam.0 as i32) };
            }
            break;
        }
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }

    // SAFETY: the controller is still alive; every window is destroyed before
    // the allocation is released.
    unsafe {
        (*pointer).closing = true;
        let _ = ReleaseCapture();
        (*pointer).close_all();
    }
    let result = unsafe { (*pointer).result };
    // SAFETY: all windows and GDI objects are released by the boxed value.
    unsafe { drop(Box::from_raw(pointer)) };
    result
}
