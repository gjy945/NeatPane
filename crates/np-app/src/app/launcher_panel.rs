//! Custom Win-key launcher and search panel.
//!
//! Replaces the legacy Dock-only `quick_search` popup. One layered, topmost
//! popup hosts both the launcher home grid (empty query) and the integrated
//! search results, opening from the lone-Win tap, the backup hotkey or the
//! Dock search slot.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::core::{w, BOOL, PCSTR, PCWSTR};
use windows::Win32::Foundation::{
    COLORREF, HGLOBAL, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen, CreateRoundRectRgn,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, Ellipse, FillRect, GetDC, GetMonitorInfoW,
    GetStockObject, GetTextExtentPoint32W, IntersectClipRect, ValidateRect, LineTo, MonitorFromPoint,
    MonitorFromWindow, MoveToEx, ReleaseDC, RestoreDC, RoundRect, SaveDC, ScreenToClient,
    SelectObject, SetBkMode, SetTextColor, SetViewportOrgEx, SetWindowRgn, AC_SRC_ALPHA,
    AC_SRC_OVER, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS,
    DRAW_TEXT_FORMAT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE,
    DT_VCENTER, FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, HDC, HFONT, HGDIOBJ, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, NULL_BRUSH, OUT_DEFAULT_PRECIS, PS_SOLID, TRANSPARENT,
};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::Ime::{
    ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, ImmSetCandidateWindow,
    ImmSetCompositionWindow, CANDIDATEFORM, COMPOSITIONFORM, CFS_CANDIDATEPOS, CFS_POINT,
    GCS_COMPSTR, GCS_CURSORPOS, GCS_RESULTSTR, HIMC, IME_COMPOSITION_STRING,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_BACK, VK_CONTROL,
    VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN,
    VK_RIGHT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClassNameW, GetCursorPos, GetForegroundWindow,
    GetWindowLongPtrW, GetWindowThreadProcessId, IsWindow, KillTimer, LoadCursorW, PostMessageW,
    RegisterClassExW, SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, UpdateLayeredWindow, ULW_ALPHA, CREATESTRUCTW, CS_DBLCLKS, GWLP_USERDATA,
    HWND_TOPMOST, HTCLIENT, IDC_ARROW, IDC_IBEAM, MA_ACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SW_SHOW, WM_ACTIVATE, WM_APP, WM_CHAR, WM_ERASEBKGND, WM_IME_COMPOSITION,
    WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONUP,
    WM_CLOSE, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_NCDESTROY, WM_PAINT,
    WM_RBUTTONUP, WM_SETFOCUS, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::app::desktop_app::DesktopApp;
use crate::launcher_model::{LauncherEntry, LauncherKind, LauncherTarget};
use crate::l10n;
use crate::modern_menu::{Appearance, IconFont, MenuItem, MenuOptions};

const PANEL_CLASS: &str = "NeatPane.LauncherPanel";
const WM_LAUNCHER_ACTIVATE: u32 = WM_APP + 0xA1;
const WM_LAUNCHER_FOOTER: u32 = WM_APP + 0xA2;
const WM_LAUNCHER_RESET: u32 = WM_APP + 0xA3;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_ANIM: usize = 0x4C51;
const TIMER_CARET: usize = 0x4C52;
const OPEN_DURATION_MS: f32 = 160.0;
const CLOSE_DURATION_MS: f32 = 120.0;
const MODE_DURATION_MS: f32 = 160.0;
const CONTENT_DURATION_MS: f32 = 140.0;
const CARET_BLINK_MS: u32 = 530;

const WIDTH_DIP: i32 = 720;
const HEIGHT_LAUNCHER_DIP: i32 = 392;
const HEIGHT_SEARCH_DIP: i32 = 536;
const SHADOW_DIP: i32 = 24;
const RADIUS_DIP: i32 = 16;
const GRID_COLUMNS: usize = 6;
const GRID_ROWS: usize = 2;
const ROW_HEIGHT_DIP: i32 = 56;
const CELL_HEIGHT_DIP: i32 = 96;
const SEARCH_LIMIT: usize = 60;

// DWM / window-composition helpers (kept local so the panel does not depend
// on modern_menu internals).
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
const DWMWCP_ROUND: i32 = 2;
const DWMSBT_TRANSIENTWINDOW: i32 = 3;
const WCA_ACCENT_POLICY: i32 = 19;
const ACCENT_BLUR_BEHIND: i32 = 3;
const ACCENT_ACRYLIC_BLUR_BEHIND: i32 = 4;

#[repr(C)]
struct Margins {
    cx_left_width: i32,
    cx_right_width: i32,
    cy_top_height: i32,
    cy_bottom_height: i32,
}

#[repr(C)]
struct AccentPolicy {
    state: i32,
    flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttributeData {
    attribute: i32,
    data: *mut c_void,
    size: usize,
}

type DwmSetWindowAttributeFn = unsafe extern "system" fn(HWND, u32, *const c_void, u32) -> i32;
type DwmExtendFrameIntoClientAreaFn = unsafe extern "system" fn(HWND, *const Margins) -> i32;
type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttributeData) -> i32;

struct WindowAppearanceFunctions {
    set_window_attribute: Option<DwmSetWindowAttributeFn>,
    extend_frame: Option<DwmExtendFrameIntoClientAreaFn>,
    set_composition_attribute: Option<SetWindowCompositionAttributeFn>,
}

fn window_appearance_functions() -> &'static WindowAppearanceFunctions {
    static FUNCTIONS: OnceLock<WindowAppearanceFunctions> = OnceLock::new();
    FUNCTIONS.get_or_init(|| unsafe {
        let dwm = LoadLibraryW(w!("dwmapi.dll")).ok();
        let user32 = GetModuleHandleW(w!("user32.dll")).ok();
        WindowAppearanceFunctions {
            set_window_attribute: dwm.and_then(|module| {
                GetProcAddress(module, PCSTR(c"DwmSetWindowAttribute".as_ptr().cast())).map(
                    |address| {
                        std::mem::transmute::<
                            unsafe extern "system" fn() -> isize,
                            DwmSetWindowAttributeFn,
                        >(address)
                    },
                )
            }),
            extend_frame: dwm.and_then(|module| {
                GetProcAddress(module, PCSTR(c"DwmExtendFrameIntoClientArea".as_ptr().cast())).map(
                    |address| {
                        std::mem::transmute::<
                            unsafe extern "system" fn() -> isize,
                            DwmExtendFrameIntoClientAreaFn,
                        >(address)
                    },
                )
            }),
            set_composition_attribute: user32.and_then(|module| {
                GetProcAddress(module, PCSTR(c"SetWindowCompositionAttribute".as_ptr().cast())).map(
                    |address| {
                        std::mem::transmute::<
                            unsafe extern "system" fn() -> isize,
                            SetWindowCompositionAttributeFn,
                        >(address)
                    },
                )
            }),
        }
    })
}

fn rgb(r: u32, g: u32, b: u32) -> COLORREF {
    COLORREF(r | (g << 8) | (b << 16))
}

fn color_channels(color: COLORREF) -> (u8, u8, u8) {
    (
        (color.0 & 0xFF) as u8,
        ((color.0 >> 8) & 0xFF) as u8,
        ((color.0 >> 16) & 0xFF) as u8,
    )
}

fn mix_color(bg: COLORREF, fg: COLORREF, t: f32) -> COLORREF {
    let t = t.clamp(0.0, 1.0);
    let (br, bgc, bb) = color_channels(bg);
    let (fr, fgc, fb) = color_channels(fg);
    let lerp = |a: u8, b: u8| -> u32 {
        ((a as f32) + ((b as f32) - (a as f32)) * t).round().clamp(0.0, 255.0) as u32
    };
    rgb(lerp(br, fr), lerp(bgc, fgc), lerp(bb, fb))
}

fn sc(dpi: u32, dip: i32) -> i32 {
    ((i64::from(dip) * i64::from(dpi) + 48) / 96) as i32
}

fn scf(dpi: u32, dip: f32) -> f32 {
    dip * (dpi as f32) / 96.0
}

fn pt_in_rect(rect: &RECT, x: i32, y: i32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn prev_char_boundary(text: &str, index: usize) -> usize {
    if index == 0 || index > text.len() {
        return 0;
    }
    text[..index]
        .char_indices()
        .last()
        .map_or(0, |(position, _)| position)
}

fn next_char_boundary(text: &str, index: usize) -> usize {
    if index >= text.len() {
        return text.len();
    }
    index
        + text[index..]
            .chars()
            .next()
            .map_or(1, char::len_utf8)
}

fn truncate_label(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    let keep = max_chars.saturating_sub(1);
    let mut result: String = text.chars().take(keep).collect();
    result.push('…');
    result
}

#[derive(Clone, Copy)]
struct Palette {
    panel_bg: COLORREF,
    search_bg: COLORREF,
    search_border: COLORREF,
    text_primary: COLORREF,
    text_secondary: COLORREF,
    text_placeholder: COLORREF,
    divider: COLORREF,
    border: COLORREF,
    hover_fill: COLORREF,
    selected_fill: COLORREF,
    selected_border: COLORREF,
    chip_fill: COLORREF,
    button_hover: COLORREF,
    tile_app: COLORREF,
    tile_collection: COLORREF,
    tile_tool: COLORREF,
    tile_file: COLORREF,
    tile_desktop: COLORREF,
    caret: COLORREF,
    shadow_alpha: f32,
    surface_alpha: f32,
}

impl Palette {
    fn resolve(light: bool, blur: bool) -> Self {
        if light {
            Self {
                panel_bg: rgb(247, 249, 252),
                search_bg: rgb(255, 255, 255),
                search_border: rgb(226, 231, 238),
                text_primary: rgb(24, 27, 32),
                text_secondary: rgb(96, 104, 118),
                text_placeholder: rgb(142, 150, 162),
                divider: rgb(232, 235, 240),
                border: rgb(206, 213, 224),
                hover_fill: rgb(238, 241, 246),
                selected_fill: rgb(224, 238, 252),
                selected_border: rgb(118, 174, 236),
                chip_fill: rgb(236, 239, 244),
                button_hover: rgb(232, 236, 242),
                tile_app: rgb(0, 120, 212),
                tile_collection: rgb(13, 148, 136),
                tile_tool: rgb(217, 119, 6),
                tile_file: rgb(100, 116, 139),
                tile_desktop: rgb(79, 70, 229),
                caret: rgb(24, 27, 32),
                shadow_alpha: 38.0,
                surface_alpha: if blur { 182.0 } else { 242.0 },
            }
        } else {
            Self {
                panel_bg: rgb(30, 33, 40),
                search_bg: rgb(42, 46, 56),
                search_border: rgb(58, 64, 78),
                text_primary: rgb(240, 243, 248),
                text_secondary: rgb(154, 164, 180),
                text_placeholder: rgb(112, 122, 138),
                divider: rgb(48, 54, 66),
                border: rgb(74, 82, 96),
                hover_fill: rgb(44, 49, 60),
                selected_fill: rgb(40, 58, 84),
                selected_border: rgb(88, 146, 214),
                chip_fill: rgb(46, 52, 64),
                button_hover: rgb(40, 45, 56),
                tile_app: rgb(56, 132, 255),
                tile_collection: rgb(20, 184, 166),
                tile_tool: rgb(245, 158, 11),
                tile_file: rgb(148, 163, 184),
                tile_desktop: rgb(129, 140, 248),
                caret: rgb(240, 243, 248),
                shadow_alpha: 70.0,
                surface_alpha: if blur { 194.0 } else { 244.0 },
            }
        }
    }

    fn tile_color(&self, kind: LauncherKind) -> COLORREF {
        match kind {
            LauncherKind::App => self.tile_app,
            LauncherKind::Collection => self.tile_collection,
            LauncherKind::Tool => self.tile_tool,
            LauncherKind::File => self.tile_file,
            LauncherKind::Desktop => self.tile_desktop,
        }
    }

    fn is_surface_color(&self, value: u32) -> bool {
        [
            self.panel_bg,
            self.search_bg,
            self.hover_fill,
            self.selected_fill,
            self.chip_fill,
            self.button_hover,
        ]
        .iter()
        .any(|color| color.0 == value)
    }
}

struct PanelFonts {
    search: HFONT,
    name: HFONT,
    small: HFONT,
    tiny: HFONT,
    glyph: HFONT,
    glyph_big: HFONT,
}

impl PanelFonts {
    fn create(dpi: u32) -> Self {
        let face = wide_z("Segoe UI");
        let make = |px: i32, weight: i32| -> HFONT {
            // SAFETY: font description pointers live for the call.
            unsafe {
                CreateFontW(
                    -sc(dpi, px),
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    (DEFAULT_PITCH.0 as u32) | (FF_DONTCARE.0 as u32),
                    PCWSTR(face.as_ptr()),
                )
            }
        };
        Self {
            search: make(16, FW_NORMAL.0 as i32),
            name: make(15, FW_SEMIBOLD.0 as i32),
            small: make(12, FW_NORMAL.0 as i32),
            tiny: make(11, FW_NORMAL.0 as i32),
            glyph: make(14, FW_SEMIBOLD.0 as i32),
            glyph_big: make(19, FW_SEMIBOLD.0 as i32),
        }
    }
}

impl Drop for PanelFonts {
    fn drop(&mut self) {
        // SAFETY: every font was created by this struct and is released once.
        unsafe {
            for font in [
                self.search,
                self.name,
                self.small,
                self.tiny,
                self.glyph,
                self.glyph_big,
            ] {
                if !font.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(font.0));
                }
            }
        }
    }
}

struct LauncherPanelState {
    app: *mut DesktopApp,
    hwnd: HWND,
    dpi: u32,
    light_theme: bool,
    blur_enabled: bool,
    palette: Palette,
    fonts: PanelFonts,
    panel_w: i32,
    panel_h: f32,
    panel_left: i32,
    panel_top: i32,
    anchor_left: i32,
    anchor_bottom: i32,
    min_top: i32,
    height_launcher: f32,
    height_search: f32,
    query: String,
    cursor: usize,
    pending_high_surrogate: Option<u16>,
    ime_composition: String,
    ime_cursor: usize,
    results: Vec<LauncherEntry>,
    search_mode: bool,
    selected: usize,
    scroll_top: usize,
    hover: usize,
    hover_footer: u8,
    hover_clear: bool,
    opening: bool,
    open_start_tick: u32,
    closing: bool,
    close_start_tick: u32,
    height_animating: bool,
    mode_start_tick: u32,
    mode_from_height: f32,
    mode_target_height: f32,
    content_progress: f32,
    caret_visible: bool,
    anim_timer_running: bool,
    tracking_mouse: bool,
    was_active: bool,
    context_menu_open: bool,
    pending_launch: bool,
    rendered_once: bool,
    region_height: i32,
}

// ── Layout helpers ─────────────────────────────────────────────────────────

fn search_field_rect(state: &LauncherPanelState) -> RECT {
    let inset = sc(state.dpi, 20);
    let top = sc(state.dpi, 16);
    RECT {
        left: inset,
        top,
        right: state.panel_w - inset,
        bottom: top + sc(state.dpi, 52),
    }
}

fn search_text_rect(state: &LauncherPanelState) -> RECT {
    let field = search_field_rect(state);
    RECT {
        left: field.left + sc(state.dpi, 44),
        top: field.top,
        right: field.right - sc(state.dpi, 46),
        bottom: field.bottom,
    }
}

fn clear_button_rect(state: &LauncherPanelState) -> RECT {
    let field = search_field_rect(state);
    let size = sc(state.dpi, 28);
    let right = field.right - sc(state.dpi, 8);
    let center_y = (field.top + field.bottom) / 2;
    RECT {
        left: right - size,
        top: center_y - size / 2,
        right,
        bottom: center_y - size / 2 + size,
    }
}

fn footer_buttons(state: &LauncherPanelState) -> (RECT, RECT) {
    let panel_h = state.panel_h.round() as i32;
    let footer_top = panel_h - sc(state.dpi, 48);
    let y = footer_top + sc(state.dpi, 9);
    let height = sc(state.dpi, 30);
    let width = sc(state.dpi, 62);
    let settings = RECT {
        left: sc(state.dpi, 16),
        top: y,
        right: sc(state.dpi, 16) + width,
        bottom: y + height,
    };
    let refresh = RECT {
        left: sc(state.dpi, 24) + width,
        top: y,
        right: sc(state.dpi, 24) + width * 2,
        bottom: y + height,
    };
    (settings, refresh)
}

fn content_top(state: &LauncherPanelState) -> i32 {
    sc(state.dpi, 88)
}

fn content_bottom(state: &LauncherPanelState) -> i32 {
    let panel_h = state.panel_h.round() as i32;
    panel_h - sc(state.dpi, 48)
}

fn visible_row_count(state: &LauncherPanelState) -> usize {
    let available = content_bottom(state) - content_top(state) - sc(state.dpi, 4);
    let row_h = sc(state.dpi, ROW_HEIGHT_DIP).max(1);
    (available / row_h).max(1) as usize
}

fn grid_cell_rect(state: &LauncherPanelState, index: usize) -> RECT {
    let left_pad = sc(state.dpi, 20);
    let content_w = state.panel_w - left_pad * 2;
    let cell_w = (content_w / GRID_COLUMNS as i32).max(1);
    let top = content_top(state) + sc(state.dpi, 30);
    let column = index % GRID_COLUMNS;
    let row = index / GRID_COLUMNS;
    let cell_h = sc(state.dpi, CELL_HEIGHT_DIP);
    let left = left_pad + column as i32 * cell_w;
    RECT {
        left,
        top: top + row as i32 * cell_h,
        right: left + cell_w,
        bottom: top + row as i32 * cell_h + cell_h,
    }
}

fn row_rect(state: &LauncherPanelState, visual_index: usize) -> RECT {
    let top = content_top(state) + sc(state.dpi, 2) + visual_index as i32 * sc(state.dpi, ROW_HEIGHT_DIP);
    RECT {
        left: sc(state.dpi, 16),
        top: top + sc(state.dpi, 2),
        right: state.panel_w - sc(state.dpi, 16),
        bottom: top + sc(state.dpi, ROW_HEIGHT_DIP) - sc(state.dpi, 2),
    }
}

fn ensure_selected_visible(state: &mut LauncherPanelState) {
    if state.results.is_empty() {
        state.selected = 0;
        state.scroll_top = 0;
        return;
    }
    state.selected = state.selected.min(state.results.len() - 1);
    if state.search_mode {
        let visible = visible_row_count(state);
        if state.selected < state.scroll_top {
            state.scroll_top = state.selected;
        } else if state.selected >= state.scroll_top + visible {
            state.scroll_top = state.selected + 1 - visible;
        }
        let max_scroll = state.results.len().saturating_sub(visible);
        state.scroll_top = state.scroll_top.min(max_scroll);
    } else {
        state.scroll_top = 0;
    }
}

fn entry_index_at_point(state: &LauncherPanelState, client_x: i32, client_y: i32) -> Option<usize> {
    let shadow = sc(state.dpi, SHADOW_DIP);
    let x = client_x - shadow;
    let y = client_y - shadow;
    if x < 0 || y < 0 || x >= state.panel_w || y >= state.panel_h.round() as i32 {
        return None;
    }
    if state.search_mode {
        let top = content_top(state);
        if y < top {
            return None;
        }
        for visual in 0..visible_row_count(state) {
            let index = state.scroll_top + visual;
            if index >= state.results.len() {
                break;
            }
            if pt_in_rect(&row_rect(state, visual), x, y) {
                return Some(index);
            }
        }
        None
    } else {
        for index in 0..state.results.len() {
            if pt_in_rect(&grid_cell_rect(state, index), x, y) {
                return Some(index);
            }
        }
        None
    }
}

fn clear_button_hit(state: &LauncherPanelState, client_x: i32, client_y: i32) -> bool {
    if state.query.is_empty() {
        return false;
    }
    let shadow = sc(state.dpi, SHADOW_DIP);
    pt_in_rect(&clear_button_rect(state), client_x - shadow, client_y - shadow)
}

fn footer_hit(state: &LauncherPanelState, client_x: i32, client_y: i32) -> u8 {
    let shadow = sc(state.dpi, SHADOW_DIP);
    let x = client_x - shadow;
    let y = client_y - shadow;
    let (settings, refresh) = footer_buttons(state);
    if pt_in_rect(&settings, x, y) {
        1
    } else if pt_in_rect(&refresh, x, y) {
        2
    } else {
        0
    }
}

// ── Entry rebuild / animation ──────────────────────────────────────────────

fn ensure_anim_timer(state: &mut LauncherPanelState) {
    if state.anim_timer_running || state.hwnd.0.is_null() {
        return;
    }
    // SAFETY: plain timer on our own window.
    unsafe {
        SetTimer(Some(state.hwnd), TIMER_ANIM, 15, None);
    }
    state.anim_timer_running = true;
}

fn start_closing(state: &mut LauncherPanelState) {
    if state.closing || state.pending_launch {
        return;
    }
    state.closing = true;
    state.close_start_tick = unsafe { GetTickCount() };
    state.opening = false;
    ensure_anim_timer(state);
}

fn rebuild_entries(state: &mut LauncherPanelState, animate_mode_change: bool) {
    if state.app.is_null() {
        return;
    }
    // SAFETY: the app outlives the panel window.
    let app = unsafe { &mut *state.app };
    let trimmed = state.query.trim().to_owned();
    let search_mode = !trimmed.is_empty();
    let previous_mode = state.search_mode;
    let new_results = if search_mode {
        app.launcher_search_entries(&trimmed)
    } else {
        app.launcher_home_entries()
    };
    state.results = new_results;
    state.search_mode = search_mode;
    state.selected = 0;
    state.scroll_top = 0;
    state.hover = usize::MAX;
    ensure_selected_visible(state);
    let target_height = if search_mode {
        state.height_search
    } else {
        state.height_launcher
    };
    if animate_mode_change && search_mode != previous_mode {
        state.mode_from_height = state.panel_h;
        state.mode_target_height = target_height;
        state.mode_start_tick = unsafe { GetTickCount() };
        state.height_animating = true;
        state.content_progress = 0.0;
        ensure_anim_timer(state);
    } else if !state.height_animating {
        state.panel_h = target_height;
        state.content_progress = 1.0;
    } else {
        state.mode_target_height = target_height;
    }
}

fn reset_query(state_ptr: *mut LauncherPanelState) {
    if state_ptr.is_null() {
        return;
    }
    // SAFETY: the state belongs to the live panel window.
    let state = unsafe { &mut *state_ptr };
    state.query.clear();
    state.cursor = 0;
    state.pending_high_surrogate = None;
    state.ime_composition.clear();
    state.ime_cursor = 0;
    state.closing = false;
    state.pending_launch = false;
    state.selected = 0;
    state.scroll_top = 0;
    state.hover = usize::MAX;
    state.hover_clear = false;
    state.caret_visible = true;
    state.search_mode = false;
    state.panel_h = state.height_launcher;
    state.height_animating = false;
    state.content_progress = 1.0;
    state.opening = true;
    state.open_start_tick = unsafe { GetTickCount() };
    rebuild_entries(state, false);
    ensure_anim_timer(state);
}

fn apply_query_edit(state: &mut LauncherPanelState) {
    state.caret_visible = true;
    state.pending_high_surrogate = None;
    rebuild_entries(state, true);
    update_ime_position(state);
    render(state);
}

// ── IME ────────────────────────────────────────────────────────────────────

fn read_ime_string(context: HIMC, index: IME_COMPOSITION_STRING) -> String {
    // SAFETY: IME composition buffers are queried twice: size, then data.
    unsafe {
        let bytes = ImmGetCompositionStringW(context, index, None, 0);
        if bytes <= 0 {
            return String::new();
        }
        let mut units = vec![0u16; bytes as usize / std::mem::size_of::<u16>()];
        let copied = ImmGetCompositionStringW(
            context,
            index,
            Some(units.as_mut_ptr().cast()),
            bytes as u32,
        );
        if copied < 0 {
            return String::new();
        }
        units.truncate(copied as usize / std::mem::size_of::<u16>());
        String::from_utf16_lossy(&units)
    }
}

fn insert_text_at_cursor(state: &mut LauncherPanelState, text: &str) {
    if text.is_empty() {
        return;
    }
    let cursor = state.cursor.min(state.query.len());
    state.query.insert_str(cursor, text);
    state.cursor = cursor + text.len();
}

fn paste_clipboard(state: &mut LauncherPanelState) -> bool {
    let hwnd = state.hwnd;
    if hwnd.0.is_null() {
        return false;
    }
    // SAFETY: standard clipboard open/read/close sequence.
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return false;
        }
        let mut text = String::new();
        if let Ok(handle) = GetClipboardData(CF_UNICODETEXT.0 as u32) {
            let global = HGLOBAL(handle.0);
            let pointer = GlobalLock(global);
            if !pointer.is_null() {
                let units = pointer.cast::<u16>();
                let mut length = 0usize;
                while length < 32_768 && *units.add(length) != 0 {
                    length += 1;
                }
                text = String::from_utf16_lossy(std::slice::from_raw_parts(units, length));
                let _ = GlobalUnlock(global);
            }
        }
        let _ = CloseClipboard();
        let cleaned: String = text
            .chars()
            .map(|character| {
                if matches!(character, '\r' | '\n' | '\t') {
                    ' '
                } else {
                    character
                }
            })
            .collect();
        let cleaned = cleaned.trim();
        if cleaned.is_empty() {
            return false;
        }
        insert_text_at_cursor(state, cleaned);
        true
    }
}

fn update_ime_position(state: &LauncherPanelState) {
    if state.hwnd.0.is_null() || !state.rendered_once {
        return;
    }
    // SAFETY: plain IME context acquisition and release.
    unsafe {
        let context = ImmGetContext(state.hwnd);
        if context.0.is_null() {
            return;
        }
        let (panel_x, panel_y) = caret_position_pixels(state);
        let mut point = POINT {
            x: state.panel_left + panel_x,
            y: state.panel_top + panel_y,
        };
        let _ = ScreenToClient(state.hwnd, &mut point);
        let composition = COMPOSITIONFORM {
            dwStyle: CFS_POINT,
            ptCurrentPos: point,
            rcArea: RECT::default(),
        };
        let _ = ImmSetCompositionWindow(context, &composition);
        let candidate = CANDIDATEFORM {
            dwIndex: 0,
            dwStyle: CFS_CANDIDATEPOS,
            ptCurrentPos: POINT {
                x: point.x,
                y: point.y + sc(state.dpi, 24),
            },
            rcArea: RECT::default(),
        };
        let _ = ImmSetCandidateWindow(context, &candidate);
        let _ = ImmReleaseContext(state.hwnd, context);
    }
}

// ── Text measuring ─────────────────────────────────────────────────────────

unsafe fn measure_text(dc: HDC, font: HFONT, text: &str) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    let old = unsafe { SelectObject(dc, HGDIOBJ(font.0)) };
    let mut size = SIZE::default();
    // SAFETY: buffer and SIZE are live for the call.
    let _ = unsafe { GetTextExtentPoint32W(dc, &wide, &mut size) };
    unsafe {
        SelectObject(dc, old);
    }
    size.cx
}

fn caret_position_pixels(state: &LauncherPanelState) -> (i32, i32) {
    let field = search_field_rect(state);
    let text_rect = search_text_rect(state);
    let line_h = sc(state.dpi, 26);
    let center_y = (field.top + field.bottom) / 2;
    let avail = (text_rect.right - text_rect.left).max(1);
    let cursor = state.cursor.min(state.query.len());
    let before = &state.query[..cursor];
    let composition_prefix: String = state
        .ime_composition
        .chars()
        .take(state.ime_cursor)
        .collect();
    let dc = unsafe { GetDC(None) };
    let (before_w, comp_w) = if dc.0.is_null() {
        (0, 0)
    } else {
        let before_w = unsafe { measure_text(dc, state.fonts.search, before) };
        let comp_w = unsafe { measure_text(dc, state.fonts.search, &composition_prefix) };
        unsafe {
            let _ = ReleaseDC(None, dc);
        }
        (before_w, comp_w)
    };
    let cursor_x = before_w + comp_w;
    let total_x = cursor_x
        + unsafe {
            let dc = GetDC(None);
            if dc.0.is_null() {
                0
            } else {
                let after_w = measure_text(dc, state.fonts.search, &state.query[cursor..]);
                let _ = ReleaseDC(None, dc);
                after_w
            }
        };
    let offset = (cursor_x + sc(state.dpi, 2) - avail)
        .max(0)
        .min((total_x - avail + sc(state.dpi, 16)).max(0));
    (
        text_rect.left + cursor_x - offset,
        center_y - line_h / 2,
    )
}

// ── Rendering ──────────────────────────────────────────────────────────────

struct PaintContext {
    dc: HDC,
    dpi: u32,
}

impl PaintContext {
    fn fill_round_rect(
        &self,
        rect: RECT,
        radius: i32,
        fill: COLORREF,
        border: Option<COLORREF>,
    ) {
        // SAFETY: GDI objects are selected and restored symmetrically.
        unsafe {
            let brush = CreateSolidBrush(fill);
            let pen = CreatePen(PS_SOLID, 1, border.unwrap_or(fill));
            let old_brush = SelectObject(self.dc, HGDIOBJ(brush.0));
            let old_pen = SelectObject(self.dc, HGDIOBJ(pen.0));
            let _ = RoundRect(
                self.dc,
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                radius * 2,
                radius * 2,
            );
            SelectObject(self.dc, old_pen);
            SelectObject(self.dc, old_brush);
            let _ = DeleteObject(HGDIOBJ(pen.0));
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }
    }

    fn text(
        &self,
        font: HFONT,
        color: COLORREF,
        text: &str,
        rect: &RECT,
        format: DRAW_TEXT_FORMAT,
    ) {
        if text.is_empty() {
            return;
        }
        // SAFETY: font and text buffers live for the call.
        unsafe {
            let old_font = SelectObject(self.dc, HGDIOBJ(font.0));
            SetTextColor(self.dc, color);
            SetBkMode(self.dc, TRANSPARENT);
            let mut wide: Vec<u16> = text.encode_utf16().collect();
            let mut rect = *rect;
            DrawTextW(self.dc, &mut wide, &mut rect, format);
            SelectObject(self.dc, old_font);
        }
    }

    fn line(&self, color: COLORREF, x1: i32, y1: i32, x2: i32, y2: i32) {
        // SAFETY: pen is created and deleted locally.
        unsafe {
            let pen = CreatePen(PS_SOLID, 1, color);
            let old_pen = SelectObject(self.dc, HGDIOBJ(pen.0));
            let _ = MoveToEx(self.dc, x1, y1, None);
            let _ = LineTo(self.dc, x2, y2);
            SelectObject(self.dc, old_pen);
            let _ = DeleteObject(HGDIOBJ(pen.0));
        }
    }

    fn glyph_tile(
        &self,
        rect: RECT,
        radius: i32,
        fill: COLORREF,
        glyph: &str,
        font: HFONT,
    ) {
        self.fill_round_rect(rect, radius, fill, None);
        self.text(
            font,
            rgb(255, 255, 255),
            glyph,
            &rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
    }
}

fn entry_glyph(entry: &LauncherEntry) -> String {
    entry
        .name
        .chars()
        .find(|character| !character.is_whitespace())
        .unwrap_or('?')
        .to_uppercase()
        .collect()
}

unsafe fn draw_magnifier(ctx: &PaintContext, field: RECT, color: COLORREF) {
    let dpi = ctx.dpi;
    let cx = field.left + sc(dpi, 26);
    let cy = (field.top + field.bottom) / 2;
    let radius = sc(dpi, 6);
    // SAFETY: GDI objects are restored after drawing.
    unsafe {
        let pen = CreatePen(PS_SOLID, sc(dpi, 2).max(1), color);
        let old_pen = SelectObject(ctx.dc, HGDIOBJ(pen.0));
        let old_brush = SelectObject(ctx.dc, GetStockObject(NULL_BRUSH));
        let _ = Ellipse(
            ctx.dc,
            cx - radius,
            cy - radius,
            cx + radius,
            cy + radius,
        );
        let handle = radius * 3 / 4;
        let _ = MoveToEx(ctx.dc, cx + handle, cy + handle, None);
        let _ = LineTo(
            ctx.dc,
            cx + handle + sc(dpi, 5),
            cy + handle + sc(dpi, 5),
        );
        SelectObject(ctx.dc, old_brush);
        SelectObject(ctx.dc, old_pen);
        let _ = DeleteObject(HGDIOBJ(pen.0));
    }
}

fn render(state: &mut LauncherPanelState) {
    if state.hwnd.0.is_null() {
        return;
    }
    let now = unsafe { GetTickCount() };
    let dpi = state.dpi;

    // Advance animation timelines.
    let open_p = if state.opening {
        let p = (now.wrapping_sub(state.open_start_tick) as f32 / OPEN_DURATION_MS).clamp(0.0, 1.0);
        if p >= 1.0 {
            state.opening = false;
        }
        p
    } else if state.closing {
        1.0
    } else {
        1.0
    };
    let close_p = if state.closing {
        (now.wrapping_sub(state.close_start_tick) as f32 / CLOSE_DURATION_MS).clamp(0.0, 1.0)
    } else {
        0.0
    };
    if state.height_animating {
        let elapsed = now.wrapping_sub(state.mode_start_tick) as f32;
        let p = (elapsed / MODE_DURATION_MS).clamp(0.0, 1.0);
        let eased = ease_out_cubic(p);
        state.panel_h = state.mode_from_height
            + (state.mode_target_height - state.mode_from_height) * eased;
        state.content_progress =
            ease_out_cubic((elapsed / CONTENT_DURATION_MS).clamp(0.0, 1.0));
        if p >= 1.0 {
            state.panel_h = state.mode_target_height;
            state.content_progress = 1.0;
            state.height_animating = false;
        }
    } else {
        state.content_progress = 1.0;
    }

    let panel_h = state.panel_h.round().max(1.0) as i32;
    let panel_w = state.panel_w;
    let shadow = sc(dpi, SHADOW_DIP);
    let window_w = panel_w + shadow * 2;
    let window_h = panel_h + shadow * 2;
    let panel_top = (state.anchor_bottom - panel_h).max(state.min_top);
    let panel_left = state.anchor_left;
    state.panel_left = panel_left;
    state.panel_top = panel_top;
    if state.blur_enabled && state.region_height != panel_h {
        state.region_height = panel_h;
        let shadow = sc(dpi, SHADOW_DIP);
        let diameter = sc(dpi, RADIUS_DIP) * 2;
        // SAFETY: region ownership transfers to the window.
        unsafe {
            let region = CreateRoundRectRgn(
                shadow,
                shadow,
                shadow + panel_w + 1,
                shadow + panel_h + 1,
                diameter,
                diameter,
            );
            if !region.0.is_null() && SetWindowRgn(state.hwnd, Some(region), true) == 0 {
                let _ = DeleteObject(HGDIOBJ(region.0));
            }
        }
    }

    let fade = ease_out_cubic(open_p) * (1.0 - ease_out_cubic(close_p));
    let slide = ((1.0 - ease_out_cubic(open_p)) * 10.0 + ease_out_cubic(close_p) * 6.0)
        * scf(dpi, 1.0);

    let mut bitmap_info = BITMAPINFO::default();
    bitmap_info.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: window_w,
        biHeight: -window_h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let mut raw_pixels: *mut c_void = std::ptr::null_mut();
    // SAFETY: standard DIB section creation.
    let bitmap = unsafe {
        CreateDIBSection(None, &bitmap_info, DIB_RGB_COLORS, &mut raw_pixels, None, 0)
    };
    let memory_dc = unsafe { CreateCompatibleDC(None) };
    let bitmap = match bitmap {
        Ok(bitmap) if !memory_dc.0.is_null() && !raw_pixels.is_null() => bitmap,
        other => {
            if let Ok(bitmap) = other {
                if !bitmap.0.is_null() {
                    unsafe {
                        let _ = DeleteObject(HGDIOBJ(bitmap.0));
                    }
                }
            }
            if !memory_dc.0.is_null() {
                unsafe {
                    let _ = DeleteDC(memory_dc);
                }
            }
            return;
        }
    };

    // SAFETY: GDI resources are released before returning.
    unsafe {
        let old_bitmap = SelectObject(memory_dc, HGDIOBJ(bitmap.0));
        let ctx = PaintContext {
            dc: memory_dc,
            dpi,
        };
        let palette = state.palette;
        let panel_rect = RECT {
            left: shadow,
            top: shadow,
            right: shadow + panel_w,
            bottom: shadow + panel_h,
        };
        // Fill the whole window with the panel surface colour; the analytic
        // mask below turns outside pixels into the soft shadow.
        let bg_brush = CreateSolidBrush(palette.panel_bg);
        let full = RECT {
            left: 0,
            top: 0,
            right: window_w,
            bottom: window_h,
        };
        FillRect(memory_dc, &full, bg_brush);
        let _ = DeleteObject(HGDIOBJ(bg_brush.0));

        let saved = SaveDC(memory_dc);
        let _ = IntersectClipRect(
            memory_dc,
            panel_rect.left,
            panel_rect.top,
            panel_rect.right,
            panel_rect.bottom,
        );
        let _ = SetViewportOrgEx(memory_dc, shadow, shadow, None);

        draw_panel_content(state, &ctx, panel_w, panel_h, panel_bg_color(palette));

        let _ = RestoreDC(memory_dc, saved);
        let _ = SetViewportOrgEx(memory_dc, 0, 0, None);

        // Analytic rounded-panel alpha mask + soft shadow.
        let pixels = raw_pixels.cast::<u32>();
        let center_x = shadow as f32 + panel_w as f32 * 0.5;
        let center_y = shadow as f32 + panel_h as f32 * 0.5;
        let half_width = panel_w as f32 * 0.5;
        let half_height = panel_h as f32 * 0.5;
        let radius = scf(dpi, RADIUS_DIP as f32);
        let shadow_f = shadow as f32;
        let surface_alpha = palette.surface_alpha;
        let (border_r, border_g, border_b) = color_channels(palette.border);
        for y in 0..window_h {
            for x in 0..window_w {
                let qx = ((x as f32 + 0.5) - center_x).abs() - (half_width - radius);
                let qy = ((y as f32 + 0.5) - center_y).abs() - (half_height - radius);
                let outside = qx.max(0.0).hypot(qy.max(0.0));
                let distance = outside + qx.max(qy).min(0.0) - radius;
                let pixel = &mut *pixels.add(y as usize * window_w as usize + x as usize);
                let rgb_value = *pixel & 0x00FF_FFFF;
                let surface = if palette.is_surface_color(rgb_value) {
                    surface_alpha
                } else {
                    255.0
                };
                let panel_coverage = (0.5 - distance).clamp(0.0, 1.0);
                let border_coverage = panel_coverage * (distance + 1.5).clamp(0.0, 1.0);
                let outside_distance = distance.max(0.0);
                let mut local_shadow_alpha = 0.0;
                if outside_distance < shadow_f {
                    let strength = 1.0 - outside_distance / shadow_f;
                    local_shadow_alpha =
                        palette.shadow_alpha * strength * strength * (1.0 - panel_coverage);
                }
                let mut blue = (*pixel & 0xFF) as f32;
                let mut green = ((*pixel >> 8) & 0xFF) as f32;
                let mut red = ((*pixel >> 16) & 0xFF) as f32;
                blue += (f32::from(border_b) - blue) * border_coverage;
                green += (f32::from(border_g) - green) * border_coverage;
                red += (f32::from(border_r) - red) * border_coverage;
                let local_panel_alpha = surface * panel_coverage;
                let alpha = (local_panel_alpha
                    + local_shadow_alpha * (1.0 - local_panel_alpha / 255.0))
                    .clamp(0.0, 255.0)
                    * fade;
                let premultiplied_blue = (blue * local_panel_alpha / 255.0 * fade) as u32;
                let premultiplied_green = (green * local_panel_alpha / 255.0 * fade) as u32;
                let premultiplied_red = (red * local_panel_alpha / 255.0 * fade) as u32;
                *pixel = premultiplied_blue
                    | (premultiplied_green << 8)
                    | (premultiplied_red << 16)
                    | ((alpha as u32) << 24);
            }
        }

        let destination = POINT {
            x: panel_left - shadow,
            y: panel_top - shadow + slide.round() as i32,
        };
        let size = SIZE {
            cx: window_w,
            cy: window_h,
        };
        let source = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let presented = UpdateLayeredWindow(
            state.hwnd,
            None,
            Some(&destination),
            Some(&size),
            Some(memory_dc),
            Some(&source),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        )
        .is_ok();
        if presented && !state.rendered_once {
            state.rendered_once = true;
            let _ = ShowWindow(state.hwnd, SW_SHOW);
        }
        if !old_bitmap.0.is_null() {
            SelectObject(memory_dc, old_bitmap);
        }
        let _ = DeleteDC(memory_dc);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
    }
}

fn panel_bg_color(palette: Palette) -> COLORREF {
    palette.panel_bg
}

unsafe fn draw_panel_content(
    state: &LauncherPanelState,
    ctx: &PaintContext,
    panel_w: i32,
    panel_h: i32,
    bg: COLORREF,
) {
    let dpi = state.dpi;
    let palette = state.palette;
    let t = if state.height_animating {
        state.content_progress
    } else {
        1.0
    };
    let muted = |color: COLORREF| mix_color(bg, color, t);

    // Search field.
    let field = search_field_rect(state);
    ctx.fill_round_rect(
        field,
        sc(dpi, 14),
        palette.search_bg,
        Some(palette.search_border),
    );
    unsafe {
        draw_magnifier(ctx, field, palette.text_secondary);
    }

    // Text / placeholder / composition.
    let text_rect = search_text_rect(state);
    let line_h = sc(dpi, 26);
    let center_y = (field.top + field.bottom) / 2;
    let line_rect = RECT {
        left: text_rect.left,
        top: center_y - line_h / 2,
        right: text_rect.right,
        bottom: center_y - line_h / 2 + line_h + 2,
    };
    let saved = unsafe { SaveDC(ctx.dc) };
    unsafe {
        let _ = IntersectClipRect(
            ctx.dc,
            text_rect.left,
            field.top,
            text_rect.right,
            field.bottom,
        );
    }
    if state.query.is_empty() && state.ime_composition.is_empty() {
        ctx.text(
            state.fonts.search,
            palette.text_placeholder,
            &l10n::tr("app.launcher.search_hint"),
            &line_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
    } else {
        let cursor = state.cursor.min(state.query.len());
        let before = &state.query[..cursor];
        let after = &state.query[cursor..];
        let dc = ctx.dc;
        let before_w = unsafe { measure_text(dc, state.fonts.search, before) };
        let comp_w = unsafe { measure_text(dc, state.fonts.search, &state.ime_composition) };
        let total_w = before_w + comp_w + unsafe { measure_text(dc, state.fonts.search, after) };
        let avail = (text_rect.right - text_rect.left).max(1);
        let cursor_chars: String = state
            .ime_composition
            .chars()
            .take(state.ime_cursor)
            .collect();
        let cursor_w = before_w + unsafe { measure_text(dc, state.fonts.search, &cursor_chars) };
        let offset = (cursor_w + sc(dpi, 2) - avail)
            .max(0)
            .min((total_w - avail + sc(dpi, 16)).max(0));
        let x0 = text_rect.left - offset;
        let draw_line_rect = |x: i32, width: i32| RECT {
            left: x,
            top: line_rect.top,
            right: x + width.max(sc(dpi, 2)),
            bottom: line_rect.bottom,
        };
        if !before.is_empty() {
            let w = unsafe { measure_text(dc, state.fonts.search, before) };
            ctx.text(
                state.fonts.search,
                palette.text_primary,
                before,
                &draw_line_rect(x0, w),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }
        let comp_x = x0 + before_w;
        if !state.ime_composition.is_empty() {
            let comp_rect = draw_line_rect(comp_x, comp_w);
            ctx.text(
                state.fonts.search,
                palette.text_primary,
                &state.ime_composition,
                &comp_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            ctx.line(palette.text_primary, comp_rect.left, comp_rect.bottom - sc(dpi, 2), comp_rect.right, comp_rect.bottom - sc(dpi, 2));
        }
        if !after.is_empty() {
            ctx.text(
                state.fonts.search,
                palette.text_primary,
                after,
                &draw_line_rect(comp_x + comp_w, avail),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }
        if state.caret_visible && !state.closing && !state.context_menu_open && !state.pending_launch {
            let caret_x = comp_x
                + unsafe { measure_text(dc, state.fonts.search, &cursor_chars) };
            let caret_top = center_y - sc(dpi, 11);
            ctx.line(
                palette.caret,
                caret_x,
                caret_top,
                caret_x,
                caret_top + sc(dpi, 22),
            );
        }
    }
    unsafe {
        let _ = RestoreDC(ctx.dc, saved);
    }

    // Right-side clear button or ESC badge.
    if state.query.is_empty() {
        let field = search_field_rect(state);
        let badge_w = sc(dpi, 34);
        let badge_h = sc(dpi, 20);
        let badge = RECT {
            left: field.right - sc(dpi, 12) - badge_w,
            top: (field.top + field.bottom) / 2 - badge_h / 2,
            right: field.right - sc(dpi, 12),
            bottom: (field.top + field.bottom) / 2 - badge_h / 2 + badge_h,
        };
        ctx.fill_round_rect(badge, sc(dpi, 6), muted(palette.chip_fill), None);
        ctx.text(
            state.fonts.tiny,
            palette.text_secondary,
            "ESC",
            &badge,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
    } else {
        let clear = clear_button_rect(state);
        if state.hover_clear {
            ctx.fill_round_rect(
                clear,
                sc(dpi, 14),
                palette.button_hover,
                None,
            );
        }
        let cx = (clear.left + clear.right) / 2;
        let cy = (clear.top + clear.bottom) / 2;
        let r = sc(dpi, 4);
        ctx.line(palette.text_secondary, cx - r, cy - r, cx + r, cy + r);
        ctx.line(palette.text_secondary, cx - r, cy + r, cx + r, cy - r);
    }

    // Divider under the search field.
    let divider_y = sc(dpi, 80);
    ctx.line(palette.divider, sc(dpi, 20), divider_y, panel_w - sc(dpi, 20), divider_y);

    let top = content_top(state);
    let bottom = content_bottom(state);
    if state.search_mode {
        draw_search_results(state, ctx, top, bottom, muted);
    } else {
        draw_launcher_grid(state, ctx, top, bottom, muted);
    }

    // Footer.
    let footer_top = panel_h - sc(dpi, 48);
    ctx.line(palette.divider, sc(dpi, 20), footer_top, panel_w - sc(dpi, 20), footer_top);
    let (settings, refresh) = footer_buttons(state);
    for (button, label, hovered) in [
        (settings, l10n::tr("app.menu.settings"), state.hover_footer == 1),
        (
            refresh,
            l10n::tr("app.launcher.action_refresh"),
            state.hover_footer == 2,
        ),
    ] {
        if hovered {
            ctx.fill_round_rect(button, sc(dpi, 8), palette.button_hover, None);
        }
        ctx.text(
            state.fonts.small,
            palette.text_secondary,
            &label,
            &button,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
    }
    let hint = {
        let app = unsafe { state.app.as_ref() };
        if app.is_some_and(|app| app.general_settings.launcher_win_key_enabled) {
            l10n::tr("app.launcher.hint_win_key")
        } else {
            crate::win_key_hook::registered_backup_hotkey_label().to_owned()
        }
    };
    let hint_rect = RECT {
        left: panel_w / 2,
        top: footer_top + sc(dpi, 9),
        right: panel_w - sc(dpi, 20),
        bottom: footer_top + sc(dpi, 39),
    };
    ctx.text(
        state.fonts.tiny,
        palette.text_placeholder,
        &hint,
        &hint_rect,
        DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}

unsafe fn draw_launcher_grid(
    state: &LauncherPanelState,
    ctx: &PaintContext,
    top: i32,
    bottom: i32,
    muted: impl Fn(COLORREF) -> COLORREF,
) {
    let dpi = state.dpi;
    let palette = state.palette;
    let _ = bottom;
    let section = RECT {
        left: sc(dpi, 28),
        top: top + sc(dpi, 2),
        right: state.panel_w - sc(dpi, 28),
        bottom: top + sc(dpi, 24),
    };
    ctx.text(
        state.fonts.small,
        muted(palette.text_secondary),
        &l10n::tr("app.launcher.section_frequent"),
        &section,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
    if state.results.is_empty() {
        let empty = RECT {
            left: sc(dpi, 20),
            top: top + sc(dpi, 30),
            right: state.panel_w - sc(dpi, 20),
            bottom: bottom,
        };
        ctx.text(
            state.fonts.name,
            muted(palette.text_secondary),
            &l10n::tr("app.launcher.empty_home"),
            &empty,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        return;
    }
    let count = state.results.len().min(GRID_COLUMNS * GRID_ROWS);
    for index in 0..count {
        let entry = &state.results[index];
        let cell = grid_cell_rect(state, index);
        let is_selected = index == state.selected;
        let is_hover = index == state.hover;
        if is_selected || is_hover {
            let inset = sc(dpi, 6);
            let card = RECT {
                left: cell.left + inset,
                top: cell.top + sc(dpi, 2),
                right: cell.right - inset,
                bottom: cell.bottom - sc(dpi, 8),
            };
            let fill = if is_selected {
                palette.selected_fill
            } else {
                palette.hover_fill
            };
            let border = if is_selected {
                Some(palette.selected_border)
            } else {
                None
            };
            ctx.fill_round_rect(card, sc(dpi, 12), fill, border);
        }
        let tile_size = sc(dpi, 44);
        let tile_left = (cell.left + cell.right - tile_size) / 2;
        let tile_top = cell.top + sc(dpi, 16);
        let tile = RECT {
            left: tile_left,
            top: tile_top,
            right: tile_left + tile_size,
            bottom: tile_top + tile_size,
        };
        ctx.glyph_tile(
            tile,
            sc(dpi, 12),
            palette.tile_color(entry.kind),
            &entry_glyph(entry),
            state.fonts.glyph_big,
        );
        if entry.pinned {
            let dot = sc(dpi, 5);
            let dot_rect = RECT {
                left: tile.right - dot - sc(dpi, 2),
                top: tile.top + sc(dpi, 2),
                right: tile.right - sc(dpi, 2),
                bottom: tile.top + sc(dpi, 2) + dot,
            };
            ctx.fill_round_rect(dot_rect, dot / 2, palette.panel_bg, None);
        }
        let label_rect = RECT {
            left: cell.left + sc(dpi, 4),
            top: tile.bottom + sc(dpi, 8),
            right: cell.right - sc(dpi, 4),
            bottom: tile.bottom + sc(dpi, 28),
        };
        ctx.text(
            state.fonts.small,
            muted(palette.text_primary),
            &entry.name,
            &label_rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
    }
}

unsafe fn draw_search_results(
    state: &LauncherPanelState,
    ctx: &PaintContext,
    top: i32,
    bottom: i32,
    muted: impl Fn(COLORREF) -> COLORREF,
) {
    let dpi = state.dpi;
    let palette = state.palette;
    if state.results.is_empty() {
        let title_rect = RECT {
            left: sc(dpi, 20),
            top: top + sc(dpi, 70),
            right: state.panel_w - sc(dpi, 20),
            bottom: top + sc(dpi, 108),
        };
        ctx.text(
            state.fonts.name,
            muted(palette.text_secondary),
            &l10n::tr("app.launcher.no_results"),
            &title_rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let sub_rect = RECT {
            left: sc(dpi, 20),
            top: top + sc(dpi, 108),
            right: state.panel_w - sc(dpi, 20),
            bottom: top + sc(dpi, 132),
        };
        ctx.text(
            state.fonts.small,
            muted(palette.text_placeholder),
            &l10n::tr("app.launcher.no_results_hint"),
            &sub_rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        return;
    }
    let visible = visible_row_count(state);
    let end = (state.scroll_top + visible).min(state.results.len());
    for index in state.scroll_top..end {
        let visual = index - state.scroll_top;
        let rect = row_rect(state, visual);
        let entry = &state.results[index];
        let is_selected = index == state.selected;
        let is_hover = index == state.hover;
        if is_selected || is_hover {
            let fill = if is_selected {
                palette.selected_fill
            } else {
                palette.hover_fill
            };
            let border = if is_selected {
                Some(palette.selected_border)
            } else {
                None
            };
            ctx.fill_round_rect(rect, sc(dpi, 10), fill, border);
        }
        let icon_size = sc(dpi, 32);
        let icon_left = rect.left + sc(dpi, 14);
        let icon_top = (rect.top + rect.bottom - icon_size) / 2;
        let icon_rect = RECT {
            left: icon_left,
            top: icon_top,
            right: icon_left + icon_size,
            bottom: icon_top + icon_size,
        };
        ctx.glyph_tile(
            icon_rect,
            sc(dpi, 9),
            palette.tile_color(entry.kind),
            &entry_glyph(entry),
            state.fonts.glyph,
        );
        // Type chip on the right.
        let chip_label = l10n::tr(entry.kind.l10n_key());
        let chip_w = unsafe {
            measure_text(ctx.dc, state.fonts.tiny, &chip_label) + sc(dpi, 16)
        };
        let chip_h = sc(dpi, 20);
        let chip = RECT {
            left: rect.right - sc(dpi, 12) - chip_w,
            top: (rect.top + rect.bottom) / 2 - chip_h / 2,
            right: rect.right - sc(dpi, 12),
            bottom: (rect.top + rect.bottom) / 2 - chip_h / 2 + chip_h,
        };
        ctx.fill_round_rect(chip, sc(dpi, 10), muted(palette.chip_fill), None);
        ctx.text(
            state.fonts.tiny,
            palette.text_secondary,
            &chip_label,
            &chip,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let name_rect = RECT {
            left: icon_rect.right + sc(dpi, 12),
            top: rect.top,
            right: chip.left - sc(dpi, 10),
            bottom: rect.bottom,
        };
        ctx.text(
            state.fonts.name,
            muted(palette.text_primary),
            &entry.name,
            &name_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
    }
    // Thin scroll indicator.
    if state.results.len() > visible {
        let track_top = top + sc(dpi, 6);
        let track_bottom = bottom - sc(dpi, 6);
        let track_h = (track_bottom - track_top).max(1);
        let thumb_h = (track_h * visible as i32 / state.results.len() as i32).max(sc(dpi, 20));
        let max_scroll = state.results.len().saturating_sub(visible).max(1) as i32;
        let thumb_top = track_top
            + ((track_h - thumb_h) * state.scroll_top as i32 / max_scroll).clamp(0, track_h);
        let thumb = RECT {
            left: state.panel_w - sc(dpi, 9),
            top: thumb_top,
            right: state.panel_w - sc(dpi, 5),
            bottom: thumb_top + thumb_h,
        };
        ctx.fill_round_rect(thumb, sc(dpi, 2), palette.border, None);
    }
}

// ── Window helpers ─────────────────────────────────────────────────────────

fn class_is_shell_or_self(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return true;
    }
    let mut buffer = [0u16; 64];
    // SAFETY: read-only class-name query into an owned buffer.
    let length = unsafe { GetClassNameW(hwnd, &mut buffer) }.max(0) as usize;
    let name = String::from_utf16_lossy(&buffer[..length.min(buffer.len() - 1)]);
    matches!(
        name.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "MultitaskingViewFrame"
            | "ForegroundStaging"
            | "XamlExplorerHostIslandWindow"
            | "NeatPaneWindow"
            | "NeatPaneControl"
            | "NeatPane.LauncherPanel"
    )
}

fn force_foreground(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    // SAFETY: standard foreground activation with thread-input attachment.
    unsafe {
        let foreground = GetForegroundWindow();
        let mut foreground_pid = 0u32;
        let foreground_thread = if foreground.0.is_null() {
            0
        } else {
            GetWindowThreadProcessId(foreground, Some(&mut foreground_pid))
        };
        let current = GetCurrentThreadId();
        let attached = foreground_thread != 0
            && foreground_thread != current
            && AttachThreadInput(current, foreground_thread, true).as_bool();
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
        if attached {
            let _ = AttachThreadInput(current, foreground_thread, false);
        }
    }
}

fn apply_window_appearance(state: &LauncherPanelState, hwnd: HWND) {
    let functions = window_appearance_functions();
    let dark_mode = BOOL::from(!state.light_theme);
    if let Some(setter) = functions.set_window_attribute {
        // SAFETY: valid attribute buffer.
        unsafe {
            let _ = setter(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark_mode as *const BOOL).cast(),
                std::mem::size_of::<BOOL>() as u32,
            );
        }
    }
    if state.blur_enabled {
        let corner: i32 = DWMWCP_ROUND;
        let backdrop: i32 = DWMSBT_TRANSIENTWINDOW;
        if let Some(setter) = functions.set_window_attribute {
            // SAFETY: valid attribute buffers.
            unsafe {
                let _ = setter(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    (&corner as *const i32).cast(),
                    std::mem::size_of::<i32>() as u32,
                );
                let _ = setter(
                    hwnd,
                    DWMWA_SYSTEMBACKDROP_TYPE,
                    (&backdrop as *const i32).cast(),
                    std::mem::size_of::<i32>() as u32,
                );
            }
        }
        if let Some(extend) = functions.extend_frame {
            let margins = Margins {
                cx_left_width: -1,
                cx_right_width: -1,
                cy_top_height: -1,
                cy_bottom_height: -1,
            };
            // SAFETY: valid margins buffer.
            unsafe {
                let _ = extend(hwnd, &margins);
            }
        }
        if let Some(set_composition) = functions.set_composition_attribute {
            let tint = state.palette.panel_bg;
            let (r, g, b) = color_channels(tint);
            let tint_alpha: u32 = if state.light_theme { 0x58 } else { 0x60 };
            let mut accent = AccentPolicy {
                state: ACCENT_ACRYLIC_BLUR_BEHIND,
                flags: 2,
                gradient_color: (tint_alpha << 24)
                    | (u32::from(b) << 16)
                    | (u32::from(g) << 8)
                    | u32::from(r),
                animation_id: 0,
            };
            let mut data = WindowCompositionAttributeData {
                attribute: WCA_ACCENT_POLICY,
                data: (&mut accent as *mut AccentPolicy).cast(),
                size: std::mem::size_of::<AccentPolicy>(),
            };
            // SAFETY: valid accent policy and attribute data.
            unsafe {
                if set_composition(hwnd, &mut data) == 0 {
                    let mut fallback = AccentPolicy {
                        state: ACCENT_BLUR_BEHIND,
                        flags: 2,
                        gradient_color: 0,
                        animation_id: 0,
                    };
                    let mut fallback_data = WindowCompositionAttributeData {
                        attribute: WCA_ACCENT_POLICY,
                        data: (&mut fallback as *mut AccentPolicy).cast(),
                        size: std::mem::size_of::<AccentPolicy>(),
                    };
                    let _ = set_composition(hwnd, &mut fallback_data);
                }
            }
        }
    }
}

fn apply_blur_clip_region(state: &LauncherPanelState, hwnd: HWND) {
    if !state.blur_enabled || hwnd.0.is_null() {
        return;
    }
    let shadow = sc(state.dpi, SHADOW_DIP);
    let panel_h = state.panel_h.round().max(1.0) as i32;
    let diameter = sc(state.dpi, RADIUS_DIP) * 2;
    // SAFETY: region ownership transfers to the window.
    unsafe {
        let region = CreateRoundRectRgn(
            shadow,
            shadow,
            shadow + state.panel_w + 1,
            shadow + panel_h + 1,
            diameter,
            diameter,
        );
        if !region.0.is_null() && SetWindowRgn(hwnd, Some(region), true) == 0 {
            let _ = DeleteObject(HGDIOBJ(region.0));
        }
    }
}

// ── Context menu & actions ─────────────────────────────────────────────────

fn context_path(entry: &LauncherEntry) -> Option<String> {
    match &entry.target {
        LauncherTarget::DesktopItem { .. } | LauncherTarget::Path { .. } => {
            let detail = entry.detail.trim();
            if detail.is_empty() || detail.starts_with("::") || detail.starts_with("shell:") {
                None
            } else {
                Some(detail.to_owned())
            }
        }
        _ => None,
    }
}

fn show_context_menu(state_ptr: *mut LauncherPanelState, index: usize) {
    if state_ptr.is_null() {
        return;
    }
    // SAFETY: the state belongs to the live panel window; the nested menu loop
    // runs on the same UI thread.
    let state = unsafe { &mut *state_ptr };
    let Some(entry) = state.results.get(index).cloned() else {
        return;
    };
    if state.app.is_null() {
        return;
    }
    let path = context_path(&entry);
    let options = {
        // SAFETY: the app outlives the panel window.
        let app = unsafe { &mut *state.app };
        let pinned = app.launcher_entry_is_pinned(&entry.key);
        let mut items: Vec<MenuItem> = Vec::new();
        let detail = entry.detail.trim();
        if !detail.is_empty() && detail != entry.name {
            items.push(MenuItem {
                command: 0,
                label: truncate_label(detail, 64),
                enabled: false,
                ..Default::default()
            });
            items.push(MenuItem {
                separator: true,
                ..Default::default()
            });
        }
        let menu_row = |command: u32, label: String, enabled: bool| MenuItem {
            command,
            label,
            glyph: String::new(),
            icon_font: IconFont::FluentRegular,
            enabled,
            ..Default::default()
        };
        items.push(menu_row(1, l10n::tr("app.launcher.menu_open"), true));
        items.push(MenuItem {
            separator: true,
            ..Default::default()
        });
        items.push(menu_row(
            2,
            if pinned {
                l10n::tr("app.launcher.menu_unpin")
            } else {
                l10n::tr("app.launcher.menu_pin")
            },
            true,
        ));
        if entry.dynamic && !entry.pinned {
            items.push(menu_row(3, l10n::tr("app.launcher.menu_hide"), true));
        }
        if path.is_some() {
            items.push(MenuItem {
                separator: true,
                ..Default::default()
            });
            items.push(menu_row(4, l10n::tr("app.launcher.menu_reveal"), true));
            items.push(menu_row(5, l10n::tr("app.launcher.menu_copy_path"), true));
        }
        let mut cursor = POINT::default();
        // SAFETY: plain cursor query.
        unsafe {
            let _ = GetCursorPos(&mut cursor);
        }
        let owner = if !app.control_hwnd.0.is_null() {
            app.control_hwnd
        } else {
            state.hwnd
        };
        let mut options = MenuOptions {
            owner,
            anchor: cursor,
            dpi: state.dpi,
            light_theme: state.light_theme,
            topmost: true,
            appearance: Appearance::from_index(
                usize::try_from(app.menu_appearance_style).unwrap_or(0),
            ),
            ..Default::default()
        };
        app.configure_modern_menu_event_pump(&mut options);
        state.context_menu_open = true;
        let result = crate::modern_menu::show(&items, options);
        state.context_menu_open = false;
        result.command
    };

    // SAFETY: the panel window cannot be destroyed by the nested menu loop.
    let state = unsafe { &mut *state_ptr };
    let app = unsafe { &mut *state.app };
    match options {
        1 => {
            if let Some(found) = state.results.iter().position(|item| item.key == entry.key) {
                launch_index(state_ptr, found);
            }
            return;
        }
        2 => {
            app.launcher_toggle_pin(&entry);
        }
        3 => {
            app.launcher_hide_entry(&entry);
        }
        4 => {
            if let Some(path) = path.as_deref() {
                let _ = crate::item_location::reveal(app.shell_dialog_owner_hwnd(), path);
            }
        }
        5 => {
            if let Some(path) = path.as_deref() {
                let owner = app.shell_dialog_owner_hwnd();
                crate::app::app_context_commands::copy_paths_to_clipboard(
                    owner,
                    &[path.to_owned()],
                );
            }
        }
        _ => {}
    }
    if options == 2 || options == 3 {
        if let Some(found) = state.results.iter().position(|item| item.key == entry.key) {
            state.selected = found;
        }
        rebuild_entries(state, false);
        render(state);
    }
    if !state.hwnd.0.is_null() {
        force_foreground(state.hwnd);
    }
}

fn launch_index(state_ptr: *mut LauncherPanelState, index: usize) {
    if state_ptr.is_null() {
        return;
    }
    // SAFETY: the state belongs to the live panel window.
    let state = unsafe { &mut *state_ptr };
    if state.closing || state.pending_launch {
        return;
    }
    if index >= state.results.len() {
        return;
    }
    state.selected = index;
    state.pending_launch = true;
    // SAFETY: posts to our own window for deferred activation.
    unsafe {
        let _ = PostMessageW(
            Some(state.hwnd),
            WM_LAUNCHER_ACTIVATE,
            WPARAM(index),
            LPARAM(0),
        );
    }
}

// ── Window procedure ───────────────────────────────────────────────────────

fn panel_message_should_close_on_deactivate(state: &LauncherPanelState) -> bool {
    state.was_active
        && !state.closing
        && !state.context_menu_open
        && !state.pending_launch
}

unsafe extern "system" fn launcher_panel_wnd_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        // SAFETY: lparam is a CREATESTRUCTW during WM_NCCREATE.
        if let Some(create) = unsafe { (lparam.0 as *const CREATESTRUCTW).as_ref() } {
            // SAFETY: stores the state pointer for the window lifetime.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
            }
        }
        return LRESULT(1);
    }
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut LauncherPanelState };
    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    // SAFETY: the state lives until WM_NCDESTROY drops it below.
    let state = unsafe { &mut *state_ptr };
    match message {
        WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            // Layered surfaces are presented through UpdateLayeredWindow.
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            LRESULT(0)
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            if message == WM_SETFOCUS {
                state.caret_visible = true;
                update_ime_position(state);
                render(state);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_ANIM {
                if state.closing {
                    let elapsed = unsafe { GetTickCount() }
                        .wrapping_sub(state.close_start_tick) as f32;
                    if elapsed >= CLOSE_DURATION_MS {
                        unsafe {
                            let _ = DestroyWindow(hwnd);
                        }
                        return LRESULT(0);
                    }
                }
                render(state);
                let now = unsafe { GetTickCount() };
                let opening_done = !state.opening
                    || now.wrapping_sub(state.open_start_tick) as f32 >= OPEN_DURATION_MS;
                let height_done = !state.height_animating
                    || now.wrapping_sub(state.mode_start_tick) as f32 >= MODE_DURATION_MS;
                if opening_done && height_done && !state.closing {
                    state.opening = false;
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_ANIM);
                    }
                    state.anim_timer_running = false;
                }
            } else if wparam.0 == TIMER_CARET {
                state.caret_visible = !state.caret_visible;
                if !state.anim_timer_running {
                    render(state);
                }
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let active = (wparam.0 & 0xFFFF) as u32;
            if active != 0 {
                state.was_active = true;
                state.caret_visible = true;
                update_ime_position(state);
            } else if panel_message_should_close_on_deactivate(state) {
                start_closing(state);
            }
            LRESULT(0)
        }
        WM_LAUNCHER_RESET => {
            reset_query(state_ptr);
            force_foreground(hwnd);
            update_ime_position(state);
            render(state);
            LRESULT(0)
        }
        WM_LAUNCHER_FOOTER => {
            let action = wparam.0;
            let app_ptr = state.app;
            if action == 1 {
                state.pending_launch = true;
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                if let Some(app) = unsafe { app_ptr.as_mut() } {
                    app.show_settings_window();
                }
                return LRESULT(0);
            }
            if action == 2 {
                if let Some(app) = unsafe { app_ptr.as_mut() } {
                    app.reload_items();
                }
                rebuild_entries(state, false);
                render(state);
                force_foreground(hwnd);
            }
            LRESULT(0)
        }
        WM_LAUNCHER_ACTIVATE => {
            let index = wparam.0;
            let entry = state.results.get(index).cloned();
            let app_ptr = state.app;
            // Destroy the panel first so the launched window receives focus;
            // WM_NCDESTROY frees `state`, so do not touch it afterwards.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            if let Some(entry) = entry {
                if let Some(app) = unsafe { app_ptr.as_mut() } {
                    let target = entry.target.clone();
                    let launched = app.execute_launcher_target(&target);
                    if launched
                        && !matches!(
                            target,
                            LauncherTarget::DesktopItem { .. } | LauncherTarget::Tool { .. }
                        )
                    {
                        app.record_launcher_entry_launch(&entry);
                    }
                }
            }
            LRESULT(0)
        }
        WM_IME_STARTCOMPOSITION => {
            state.ime_composition.clear();
            state.ime_cursor = 0;
            render(state);
            LRESULT(0)
        }
        WM_IME_COMPOSITION => {
            let flags = lparam.0 as u32;
            // SAFETY: plain IME context acquisition and release.
            unsafe {
                let context = ImmGetContext(hwnd);
                if !context.0.is_null() {
                    let mut changed = false;
                    if flags & GCS_RESULTSTR.0 != 0 {
                        let result = read_ime_string(context, GCS_RESULTSTR);
                        state.ime_composition.clear();
                        state.ime_cursor = 0;
                        if !result.is_empty() {
                            insert_text_at_cursor(state, &result);
                            changed = true;
                        }
                    }
                    if flags & (GCS_COMPSTR.0 | GCS_CURSORPOS.0) != 0 {
                        state.ime_composition = read_ime_string(context, GCS_COMPSTR);
                        let cursor = ImmGetCompositionStringW(context, GCS_CURSORPOS, None, 0);
                        let composition_len = state.ime_composition.chars().count();
                        state.ime_cursor = if cursor >= 0 {
                            (cursor as usize).min(composition_len)
                        } else {
                            composition_len
                        };
                    }
                    let _ = ImmReleaseContext(hwnd, context);
                    if changed {
                        apply_query_edit(state);
                    } else {
                        state.caret_visible = true;
                        update_ime_position(state);
                        render(state);
                    }
                }
            }
            LRESULT(0)
        }
        WM_IME_ENDCOMPOSITION => {
            state.ime_composition.clear();
            state.ime_cursor = 0;
            render(state);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if state.closing || state.pending_launch {
                return LRESULT(0);
            }
            let key = wparam.0 as u32;
            let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
            if !state.ime_composition.is_empty() && key != VK_ESCAPE.0 as u32 {
                return LRESULT(0);
            }
            match key {
                k if k == VK_ESCAPE.0 as u32 => {
                    start_closing(state);
                }
                k if k == VK_RETURN.0 as u32 => {
                    if !state.results.is_empty() {
                        launch_index(state_ptr, state.selected);
                    }
                }
                k if k == VK_BACK.0 as u32 => {
                    if state.cursor > 0 {
                        let prev = prev_char_boundary(&state.query, state.cursor);
                        state.query.replace_range(prev..state.cursor, "");
                        state.cursor = prev;
                        apply_query_edit(state);
                    }
                }
                k if k == VK_DELETE.0 as u32 => {
                    if state.cursor < state.query.len() {
                        let next = next_char_boundary(&state.query, state.cursor);
                        state.query.replace_range(state.cursor..next, "");
                        apply_query_edit(state);
                    }
                }
                k if k == VK_LEFT.0 as u32 => {
                    if state.search_mode {
                        if state.cursor > 0 {
                            state.cursor = prev_char_boundary(&state.query, state.cursor);
                            state.caret_visible = true;
                            update_ime_position(state);
                            render(state);
                        }
                    } else if !state.results.is_empty() && state.selected > 0 {
                        state.selected -= 1;
                        render(state);
                    }
                }
                k if k == VK_RIGHT.0 as u32 => {
                    if state.search_mode {
                        if state.cursor < state.query.len() {
                            state.cursor = next_char_boundary(&state.query, state.cursor);
                            state.caret_visible = true;
                            update_ime_position(state);
                            render(state);
                        }
                    } else if !state.results.is_empty()
                        && state.selected + 1 < state.results.len()
                    {
                        state.selected += 1;
                        render(state);
                    }
                }
                k if k == VK_HOME.0 as u32 => {
                    if state.search_mode {
                        state.cursor = 0;
                        state.caret_visible = true;
                        update_ime_position(state);
                        render(state);
                    } else if !state.results.is_empty() {
                        state.selected = 0;
                        render(state);
                    }
                }
                k if k == VK_END.0 as u32 => {
                    if state.search_mode {
                        state.cursor = state.query.len();
                        state.caret_visible = true;
                        update_ime_position(state);
                        render(state);
                    } else if !state.results.is_empty() {
                        state.selected = state.results.len() - 1;
                        render(state);
                    }
                }
                k if k == VK_UP.0 as u32 => {
                    if !state.results.is_empty() {
                        if state.search_mode {
                            state.selected = state.selected.saturating_sub(1);
                            ensure_selected_visible(state);
                        } else if state.selected >= GRID_COLUMNS {
                            state.selected -= GRID_COLUMNS;
                        }
                        render(state);
                    }
                }
                k if k == VK_DOWN.0 as u32 => {
                    if !state.results.is_empty() {
                        if state.search_mode {
                            state.selected = (state.selected + 1).min(state.results.len() - 1);
                            ensure_selected_visible(state);
                        } else if state.selected + GRID_COLUMNS < state.results.len() {
                            state.selected += GRID_COLUMNS;
                        }
                        render(state);
                    }
                }
                k if k == VK_PRIOR.0 as u32 || k == VK_NEXT.0 as u32 => {
                    if state.search_mode && !state.results.is_empty() {
                        let page = visible_row_count(state).max(1);
                        if k == VK_PRIOR.0 as u32 {
                            state.selected = state.selected.saturating_sub(page);
                        } else {
                            state.selected =
                                (state.selected + page).min(state.results.len() - 1);
                        }
                        ensure_selected_visible(state);
                        render(state);
                    }
                }
                k if ctrl && k == b'V' as u32 => {
                    if paste_clipboard(state) {
                        apply_query_edit(state);
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CHAR => {
            if state.closing || state.pending_launch {
                return LRESULT(0);
            }
            let unit = wparam.0 as u16;
            if unit < 0x20 || unit == 0x7F {
                return LRESULT(0);
            }
            let character = if (0xD800..=0xDBFF).contains(&unit) {
                state.pending_high_surrogate = Some(unit);
                None
            } else if (0xDC00..=0xDFFF).contains(&unit) {
                state
                    .pending_high_surrogate
                    .take()
                    .and_then(|high| {
                        char::decode_utf16([high, unit])
                            .next()
                            .and_then(Result::ok)
                    })
            } else {
                state.pending_high_surrogate = None;
                char::from_u32(unit as u32)
            };
            if let Some(character) = character {
                let cursor = state.cursor.min(state.query.len());
                state.query.insert(cursor, character);
                state.cursor = cursor + character.len_utf8();
                apply_query_edit(state);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                let mut cursor_pos = POINT::default();
                // SAFETY: plain cursor / client coordinate queries.
                let over_search = unsafe {
                    let _ = GetCursorPos(&mut cursor_pos);
                    let _ = ScreenToClient(hwnd, &mut cursor_pos);
                    let shadow = sc(state.dpi, SHADOW_DIP);
                    pt_in_rect(
                        &search_field_rect(state),
                        cursor_pos.x - shadow,
                        cursor_pos.y - shadow,
                    )
                };
                // SAFETY: sets the cursor for this window.
                unsafe {
                    let cursor = LoadCursorW(
                        None,
                        if over_search { IDC_IBEAM } else { IDC_ARROW },
                    )
                    .unwrap_or_default();
                    let _ = SetCursor(Some(cursor));
                }
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_MOUSEMOVE => {
            if !state.tracking_mouse {
                // SAFETY: registers for the mouse-leave notification.
                unsafe {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut track);
                }
                state.tracking_mouse = true;
            }
            let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
            let hover = entry_index_at_point(state, x, y).unwrap_or(usize::MAX);
            let hover_footer = footer_hit(state, x, y);
            let hover_clear = clear_button_hit(state, x, y);
            if hover != state.hover
                || hover_footer != state.hover_footer
                || hover_clear != state.hover_clear
            {
                state.hover = hover;
                state.hover_footer = hover_footer;
                state.hover_clear = hover_clear;
                if !state.anim_timer_running && !state.closing {
                    render(state);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.tracking_mouse = false;
            if state.hover != usize::MAX
                || state.hover_footer != 0
                || state.hover_clear
            {
                state.hover = usize::MAX;
                state.hover_footer = 0;
                state.hover_clear = false;
                if !state.anim_timer_running && !state.closing {
                    render(state);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if state.closing || state.pending_launch {
                return LRESULT(0);
            }
            let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
            if clear_button_hit(state, x, y) {
                state.query.clear();
                state.cursor = 0;
                state.ime_composition.clear();
                state.ime_cursor = 0;
                apply_query_edit(state);
            } else if let Some(index) = entry_index_at_point(state, x, y) {
                launch_index(state_ptr, index);
            } else {
                let footer = footer_hit(state, x, y);
                if footer != 0 {
                    // SAFETY: posted to self for deferred handling.
                    unsafe {
                        let _ = PostMessageW(
                            Some(hwnd),
                            WM_LAUNCHER_FOOTER,
                            WPARAM(footer as usize),
                            LPARAM(0),
                        );
                    }
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            if state.closing || state.pending_launch {
                return LRESULT(0);
            }
            let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
            if let Some(index) = entry_index_at_point(state, x, y) {
                state.selected = index;
                render(state);
                show_context_menu(state_ptr, index);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            if state.search_mode && !state.results.is_empty() && !state.closing {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
                let step = (delta / 120) * 2;
                if step != 0 {
                    let visible = visible_row_count(state);
                    let max_scroll = state.results.len().saturating_sub(visible);
                    let next = (state.scroll_top as i32 - step).clamp(0, max_scroll as i32);
                    if next as usize != state.scroll_top {
                        state.scroll_top = next as usize;
                        render(state);
                    }
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: closes our own popup.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // SAFETY: the state was allocated with Box::into_raw in
            // open_launcher_panel.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let app_ptr = (*state_ptr).app;
                if !app_ptr.is_null() {
                    let app = &mut *app_ptr;
                    if app.launcher_panel_hwnd == hwnd {
                        app.launcher_panel_hwnd = HWND::default();
                    }
                }
                drop(Box::from_raw(state_ptr));
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

// ── DesktopApp integration ─────────────────────────────────────────────────

struct MonitorPlacement {
    work: RECT,
    dpi: u32,
}

fn resolve_monitor_placement(cursor: POINT) -> MonitorPlacement {
    let mut monitor = None;
    // SAFETY: read-only window/monitor queries.
    unsafe {
        let foreground = GetForegroundWindow();
        if !foreground.0.is_null() && !class_is_shell_or_self(foreground) {
            let candidate = MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST);
            if !candidate.0.is_null() {
                monitor = Some(candidate);
            }
        }
        if monitor.is_none() {
            let candidate = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
            if !candidate.0.is_null() {
                monitor = Some(candidate);
            }
        }
    }
    let Some(monitor) = monitor else {
        return MonitorPlacement {
            work: RECT {
                left: 0,
                top: 0,
                right: 1280,
                bottom: 720,
            },
            dpi: 96,
        };
    };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: monitor info query with an owned struct.
    let work = if unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
        info.rcWork
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1280,
            bottom: 720,
        }
    };
    let mut dpi = 96u32;
    let mut dpi_y = 96u32;
    // SAFETY: DPI query for a valid monitor.
    if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y) }.is_ok()
        && dpi >= 96
    {
    } else {
        dpi = 96;
    }
    MonitorPlacement { work, dpi }
}

impl DesktopApp {
    /// Applies the persisted launcher settings: installs/removes the Win-key
    /// hook and registers/unregisters the backup hotkey. Safe to call often.
    pub(crate) fn apply_launcher_settings(&mut self) {
        let control = self.control_hwnd;
        if control.0.is_null() {
            crate::win_key_hook::set_enabled(false, control);
            return;
        }
        if self.general_settings.launcher_win_key_enabled {
            if !crate::win_key_hook::set_enabled(true, control) {
                crate::utils::write_diagnostic_log_entry(
                    "Win-key low-level hook installation failed; backup hotkey remains active",
                    crate::utils::DiagnosticLogLevel::Warning,
                );
            }
        } else {
            crate::win_key_hook::set_enabled(false, control);
        }
        if self.general_settings.launcher_backup_hotkey_enabled {
            if !self.launcher_hotkey_registered && !control.0.is_null() {
                self.launcher_hotkey_registered =
                    crate::win_key_hook::register_backup_hotkey(control);
                if self.launcher_hotkey_registered {
                    let label = crate::win_key_hook::registered_backup_hotkey_label();
                    if crate::win_key_hook::backup_hotkey_used_fallback() {
                        crate::utils::write_diagnostic_log_entry(
                            &format!(
                                "Launcher preferred hotkey Ctrl+Alt+Space was taken; registered fallback {label}"
                            ),
                            crate::utils::DiagnosticLogLevel::Warning,
                        );
                    } else {
                        crate::utils::write_diagnostic_log_entry(
                            &format!("Launcher backup hotkey registered: {label}"),
                            crate::utils::DiagnosticLogLevel::Info,
                        );
                    }
                } else {
                    crate::utils::write_diagnostic_log_entry(
                        "Launcher backup hotkey registration failed for all candidates",
                        crate::utils::DiagnosticLogLevel::Warning,
                    );
                }
            }
        } else if self.launcher_hotkey_registered {
            crate::win_key_hook::unregister_backup_hotkey(control);
            self.launcher_hotkey_registered = false;
        }
    }

    /// Tears down launcher hooks/hotkeys and the panel window on exit.
    pub(crate) fn shutdown_launcher_runtime(&mut self) {
        crate::win_key_hook::shutdown();
        if self.launcher_hotkey_registered {
            crate::win_key_hook::unregister_backup_hotkey(self.control_hwnd);
            self.launcher_hotkey_registered = false;
        }
        self.close_launcher_panel();
    }

    /// Opens the launcher panel (or resets and re-focuses an existing one).
    pub(crate) fn open_launcher_panel(&mut self) {
        if !self.launcher_panel_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.launcher_panel_hwnd)) }.as_bool()
        {
            let hwnd = self.launcher_panel_hwnd;
            // SAFETY: posts reset to the live panel; then brings it forward.
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_LAUNCHER_RESET, WPARAM(0), LPARAM(0));
            }
            force_foreground(hwnd);
            return;
        }

        let mut cursor = POINT::default();
        // SAFETY: plain cursor query.
        unsafe {
            let _ = GetCursorPos(&mut cursor);
        }
        let placement = resolve_monitor_placement(cursor);
        let work = placement.work;
        let dpi = placement.dpi;
        let work_w = (work.right - work.left).max(1);
        let work_h = (work.bottom - work.top).max(1);
        let shadow = sc(dpi, SHADOW_DIP);
        let panel_w = sc(dpi, WIDTH_DIP)
            .min(work_w - sc(dpi, 24))
            .max(sc(dpi, 360));
        let max_height = (work_h - sc(dpi, 24)).max(sc(dpi, 260)) as f32;
        let height_launcher = scf(dpi, HEIGHT_LAUNCHER_DIP as f32).min(max_height);
        let height_search = scf(dpi, HEIGHT_SEARCH_DIP as f32).min(max_height);
        let safe_bottom = self.launcher_safe_bottom(work);
        let anchor_bottom = (safe_bottom - sc(dpi, 16)).max(work.top + sc(dpi, 12));
        let anchor_left = (work.left + (work_w - panel_w) / 2)
            .clamp(work.left + sc(dpi, 12), (work.right - sc(dpi, 12) - panel_w).max(work.left));
        let min_top = work.top + sc(dpi, 12);

        let light_theme = self.menu_light_theme;
        let appearance = crate::modern_menu_appearance_rules::resolve_for_current_windows(
            Appearance::FollowSystem,
            light_theme,
        );
        let blur_enabled = crate::modern_menu_appearance_rules::uses_system_blur(appearance);
        let palette = Palette::resolve(light_theme, blur_enabled);

        let instance: HINSTANCE = unsafe {
            GetModuleHandleW(None)
                .map(|module| HINSTANCE(module.0))
                .unwrap_or_default()
        };
        // SAFETY: plain class registration; already-registered is ignored.
        unsafe {
            let class = wide_z(PANEL_CLASS);
            let window_class = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_DBLCLKS,
                lpfnWndProc: Some(launcher_panel_wnd_proc),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: PCWSTR(class.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassExW(&window_class);
        }

        let app_ptr = if self.self_ptr.get().is_null() {
            self as *mut DesktopApp
        } else {
            self.self_ptr.get()
        };
        let state = Box::new(LauncherPanelState {
            app: app_ptr,
            hwnd: HWND::default(),
            dpi,
            light_theme,
            blur_enabled,
            palette,
            fonts: PanelFonts::create(dpi),
            panel_w,
            panel_h: height_launcher,
            panel_left: anchor_left,
            panel_top: min_top,
            anchor_left,
            anchor_bottom,
            min_top,
            height_launcher,
            height_search,
            query: String::new(),
            cursor: 0,
            pending_high_surrogate: None,
            ime_composition: String::new(),
            ime_cursor: 0,
            results: Vec::new(),
            search_mode: false,
            selected: 0,
            scroll_top: 0,
            hover: usize::MAX,
            hover_footer: 0,
            hover_clear: false,
            opening: true,
            open_start_tick: unsafe { GetTickCount() },
            closing: false,
            close_start_tick: 0,
            height_animating: false,
            mode_start_tick: 0,
            mode_from_height: height_launcher,
            mode_target_height: height_launcher,
            content_progress: 1.0,
            caret_visible: true,
            anim_timer_running: false,
            tracking_mouse: false,
            was_active: false,
            context_menu_open: false,
            pending_launch: false,
            rendered_once: false,
            region_height: 0,
        });
        let state_ptr = Box::into_raw(state);
        let class = wide_z(PANEL_CLASS);
        let title = wide_z("NeatPane Launcher");
        let window_w = panel_w + shadow * 2;
        let window_h = height_launcher.round() as i32 + shadow * 2;
        let panel_top = (anchor_bottom - height_launcher.round() as i32).max(min_top);
        // SAFETY: creates our popup and installs state in WM_NCCREATE.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                anchor_left - shadow,
                panel_top - shadow,
                window_w,
                window_h,
                None,
                None,
                Some(instance),
                Some(state_ptr as *const c_void),
            )
        };
        let Ok(hwnd) = hwnd else {
            // SAFETY: creation failed; reclaim the state allocation.
            unsafe {
                drop(Box::from_raw(state_ptr));
            }
            return;
        };
        // SAFETY: state was installed by WM_NCCREATE.
        let state = unsafe { &mut *state_ptr };
        state.hwnd = hwnd;
        self.launcher_panel_hwnd = hwnd;

        apply_window_appearance(state, hwnd);
        rebuild_entries(state, false);
        apply_blur_clip_region(state, hwnd);
        render(state);
        // SAFETY: show + focus + timers on our own window.
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                anchor_left - shadow,
                panel_top - shadow,
                window_w,
                window_h,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
            );
            let _ = SetTimer(Some(hwnd), TIMER_CARET, CARET_BLINK_MS, None);
        }
        force_foreground(hwnd);
        update_ime_position(state);
        ensure_anim_timer(state);
        render(state);
    }

    /// Closes the launcher panel immediately if present.
    pub(crate) fn close_launcher_panel(&mut self) {
        let hwnd = self.launcher_panel_hwnd;
        if hwnd.0.is_null() {
            return;
        }
        // SAFETY: destroys our own topmost popup window.
        unsafe {
            if IsWindow(Some(hwnd)).as_bool() {
                let _ = DestroyWindow(hwnd);
            }
        }
        self.launcher_panel_hwnd = HWND::default();
    }

    /// Toggles the launcher panel (lone Win tap, backup hotkey).
    pub(crate) fn toggle_launcher_panel(&mut self) {
        if !self.launcher_panel_hwnd.0.is_null()
            && unsafe { IsWindow(Some(self.launcher_panel_hwnd)) }.as_bool()
        {
            self.close_launcher_panel();
        } else {
            self.open_launcher_panel();
        }
    }

    /// Backwards-compatible Dock search slot entry point.
    pub(crate) fn open_quick_search(&mut self) {
        self.open_launcher_panel();
    }

    /// Backwards-compatible close hook used on shutdown/restart.
    pub(crate) fn close_quick_search(&mut self) {
        self.close_launcher_panel();
    }
}
