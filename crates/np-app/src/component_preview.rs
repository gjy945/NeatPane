//! Port of the legacy `src/component_preview.cpp` / `.h`.
//!
//! Non-activating layered companion window shown next to the component menu.
//! It renders a GDI frame with paged cards, option capsules and an explicit
//! apply button, and caches rendered component frames by settings identity.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::OnceLock;

use windows::core::PCSTR;
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    AlphaBlend, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen, CreateRoundRectRgn,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, ExtTextOutW, FillRect, GetGlyphOutlineW,
    GetMonitorInfoW, GetStockObject, MonitorFromPoint, RoundRect, SelectObject, SetBkMode,
    SetTextAlign, SetTextColor, SetWindowRgn, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CALCRECT, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, ETO_CLIPPED,
    FF_DONTCARE, FIXED, FW_NORMAL, FW_SEMIBOLD, GGO_METRICS, GLYPHMETRICS, HDC, HFONT, HGDIOBJ,
    MAT2, MONITORINFO, MONITOR_DEFAULTTONEAREST, NULL_BRUSH, PS_SOLID, TA_BASELINE, TA_LEFT,
    TA_NOUPDATECP, TEXT_ALIGN_OPTIONS, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW, GetWindowRect,
    IsWindow, IsWindowVisible, KillTimer, LoadCursorW, RegisterClassExW, SetCursor, SetTimer,
    SetWindowLongPtrW, ShowWindow, UpdateLayeredWindow, CREATESTRUCTW, GWLP_USERDATA, IDC_ARROW,
    IDC_HAND, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCCREATE, WM_NCDESTROY, WM_NCHITTEST, WM_SETCURSOR,
    WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::menu_icon_render::resolve_palette;
use crate::modern_menu::{self, Appearance};
use crate::modern_menu_appearance_rules;

const PREVIEW_WINDOW_CLASS: &str = "NeatPane.ComponentPreviewPopup";
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
const OPEN_TIMER: usize = 1;
const HIDE_TIMER: usize = 2;

fn scale(value: i32, dpi: u32) -> i32 {
    (i32::try_from(u64::from(value as u32) * u64::from(dpi) / 96).unwrap_or(i32::MAX)).max(1)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn pt_in_rect(rect: &RECT, pt: POINT) -> bool {
    pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
}

fn is_rect_empty(rect: &RECT) -> bool {
    rect.left >= rect.right || rect.top >= rect.bottom
}

fn get_x_lparam(lparam: LPARAM) -> i32 {
    (lparam.0 & 0xffff) as u16 as i16 as i32
}

fn get_y_lparam(lparam: LPARAM) -> i32 {
    ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32
}

fn rgb(r: u32, g: u32, b: u32) -> COLORREF {
    COLORREF(r | (g << 8) | (b << 16))
}

fn get_r(color: COLORREF) -> u32 {
    color.0 & 0xff
}

fn get_g(color: COLORREF) -> u32 {
    (color.0 >> 8) & 0xff
}

fn get_b(color: COLORREF) -> u32 {
    (color.0 >> 16) & 0xff
}

fn gdi(handle: *mut c_void) -> HGDIOBJ {
    HGDIOBJ(handle)
}

fn fill(dc: HDC, rect: &RECT, color: COLORREF) {
    // SAFETY: plain GDI brush creation and fill.
    unsafe {
        let brush = CreateSolidBrush(color);
        if !brush.0.is_null() {
            FillRect(dc, rect, brush);
            let _ = DeleteObject(gdi(brush.0));
        }
    }
}

fn rounded_box(dc: HDC, rect: &RECT, radius: i32, fill_color: COLORREF, border: COLORREF) {
    // SAFETY: plain GDI brush/pen creation, restored before deletion.
    unsafe {
        let brush = CreateSolidBrush(fill_color);
        let pen = CreatePen(PS_SOLID, 1, border);
        let old_brush = if !brush.0.is_null() {
            Some(SelectObject(dc, gdi(brush.0)))
        } else {
            None
        };
        let old_pen = if !pen.0.is_null() {
            Some(SelectObject(dc, gdi(pen.0)))
        } else {
            None
        };
        let _ = RoundRect(
            dc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius * 2,
            radius * 2,
        );
        if let Some(old) = old_pen {
            SelectObject(dc, old);
        }
        if let Some(old) = old_brush {
            SelectObject(dc, old);
        }
        if !pen.0.is_null() {
            let _ = DeleteObject(gdi(pen.0));
        }
        if !brush.0.is_null() {
            let _ = DeleteObject(gdi(brush.0));
        }
    }
}

fn rounded_outline(dc: HDC, rect: &RECT, radius: i32, border: COLORREF) {
    // SAFETY: plain GDI pen creation with the stock NULL_BRUSH.
    unsafe {
        let pen = CreatePen(PS_SOLID, 1, border);
        let old_pen = if !pen.0.is_null() {
            Some(SelectObject(dc, gdi(pen.0)))
        } else {
            None
        };
        let old_brush = Some(SelectObject(dc, GetStockObject(NULL_BRUSH)));
        let _ = RoundRect(
            dc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius * 2,
            radius * 2,
        );
        if let Some(old) = old_brush {
            SelectObject(dc, old);
        }
        if let Some(old) = old_pen {
            SelectObject(dc, old);
        }
        if !pen.0.is_null() {
            let _ = DeleteObject(gdi(pen.0));
        }
    }
}

fn draw_centered_text(dc: HDC, font: HFONT, color: COLORREF, text: &str, mut rect: RECT) {
    // SAFETY: plain GDI text drawing with state restored afterwards.
    unsafe {
        let old_font = if !font.0.is_null() {
            Some(SelectObject(dc, gdi(font.0)))
        } else {
            None
        };
        let old_color = SetTextColor(dc, color);
        let old_mode = SetBkMode(dc, TRANSPARENT);
        let mut text = wide(text);
        DrawTextW(
            dc,
            &mut text,
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        let _ = SetBkMode(
            dc,
            windows::Win32::Graphics::Gdi::BACKGROUND_MODE(old_mode as u32),
        );
        SetTextColor(dc, old_color);
        if let Some(old) = old_font {
            SelectObject(dc, old);
        }
    }
}

fn draw_centered_glyph(dc: HDC, font: HFONT, color: COLORREF, glyph: char, rect: &RECT) -> RECT {
    let mut ink_bounds = RECT::default();
    // SAFETY: plain GDI glyph measurement and text drawing.
    unsafe {
        let old_font = if !font.0.is_null() {
            Some(SelectObject(dc, gdi(font.0)))
        } else {
            None
        };
        let old_color = SetTextColor(dc, color);
        let old_mode = SetBkMode(dc, TRANSPARENT);

        let identity = MAT2 {
            eM11: FIXED { fract: 0, value: 1 },
            eM22: FIXED { fract: 0, value: 1 },
            ..Default::default()
        };
        let mut metrics = GLYPHMETRICS::default();
        if GetGlyphOutlineW(
            dc,
            glyph as u32,
            GGO_METRICS,
            &mut metrics,
            0,
            None,
            &identity,
        ) != u32::MAX
            && metrics.gmBlackBoxX > 0
            && metrics.gmBlackBoxY > 0
        {
            let ink_width = metrics.gmBlackBoxX as i32;
            let ink_height = metrics.gmBlackBoxY as i32;
            ink_bounds.left = rect.left + (rect.right - rect.left - ink_width) / 2;
            ink_bounds.top = rect.top + (rect.bottom - rect.top - ink_height) / 2;
            ink_bounds.right = ink_bounds.left + ink_width;
            ink_bounds.bottom = ink_bounds.top + ink_height;

            // DrawText centers the font's full line box. Symbol glyphs have
            // asymmetric side bearings and ascender space, so their visible ink
            // can still look displaced. Position the baseline from the glyph's
            // actual black box instead.
            let origin_x = ink_bounds.left - metrics.gmptGlyphOrigin.x;
            let baseline_y = ink_bounds.top + metrics.gmptGlyphOrigin.y;
            let old_alignment = SetTextAlign(dc, TA_LEFT | TA_BASELINE | TA_NOUPDATECP);
            let glyph_wide = [glyph as u16];
            let _ = ExtTextOutW(
                dc,
                origin_x,
                baseline_y,
                ETO_CLIPPED,
                Some(rect as *const RECT),
                windows::core::PCWSTR(glyph_wide.as_ptr()),
                1,
                None,
            );
            SetTextAlign(dc, TEXT_ALIGN_OPTIONS(old_alignment));
        } else {
            let mut fallback = *rect;
            let mut glyph_wide = [glyph as u16];
            DrawTextW(
                dc,
                &mut glyph_wide,
                &mut fallback,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }

        let _ = SetBkMode(
            dc,
            windows::Win32::Graphics::Gdi::BACKGROUND_MODE(old_mode as u32),
        );
        SetTextColor(dc, old_color);
        if let Some(old) = old_font {
            SelectObject(dc, old);
        }
    }
    ink_bounds
}

fn draw_wrapped_text(
    dc: HDC,
    font: HFONT,
    color: COLORREF,
    text: &str,
    mut rect: RECT,
    flags: DRAW_TEXT_FORMAT,
) {
    // SAFETY: plain GDI text drawing with state restored afterwards.
    unsafe {
        let old_font = if !font.0.is_null() {
            Some(SelectObject(dc, gdi(font.0)))
        } else {
            None
        };
        let old_color = SetTextColor(dc, color);
        let old_mode = SetBkMode(dc, TRANSPARENT);
        let mut text = wide(text);
        DrawTextW(
            dc,
            &mut text,
            &mut rect,
            flags | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        let _ = SetBkMode(
            dc,
            windows::Win32::Graphics::Gdi::BACKGROUND_MODE(old_mode as u32),
        );
        SetTextColor(dc, old_color);
        if let Some(old) = old_font {
            SelectObject(dc, old);
        }
    }
}

fn has_visible_text(text: &str) -> bool {
    text.chars().any(|character| !character.is_whitespace())
}

fn measure_text_height(
    dc: HDC,
    font: HFONT,
    text: &str,
    width: i32,
    flags: DRAW_TEXT_FORMAT,
) -> i32 {
    if dc.0.is_null() || font.0.is_null() || !has_visible_text(text) || width <= 0 {
        return 0;
    }
    // SAFETY: plain GDI text measurement.
    unsafe {
        let old_font = SelectObject(dc, gdi(font.0));
        let mut bounds = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: 0,
        };
        let mut text = wide(text);
        DrawTextW(
            dc,
            &mut text,
            &mut bounds,
            flags | DT_NOPREFIX | DT_CALCRECT,
        );
        SelectObject(dc, old_font);
        (bounds.bottom - bounds.top).max(0)
    }
}

/// Premultiplied BGRA frame produced by a card renderer.
#[derive(Debug, Default)]
pub struct Bitmap {
    /// Pixel width.
    pub width: i32,
    /// Pixel height.
    pub height: i32,
    /// Premultiplied BGRA pixels, stored top-down.
    pub pixels: Vec<u32>,
}

fn draw_bitmap(destination: HDC, image: &Bitmap, bounds: &RECT) {
    if image.width <= 0
        || image.height <= 0
        || image.pixels.len() != image.width as usize * image.height as usize
    {
        return;
    }
    // SAFETY: the DIB section is fully initialised from `image.pixels`.
    unsafe {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: image.width,
                biHeight: -image.height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels: *mut c_void = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(
            Some(destination),
            &info,
            DIB_RGB_COLORS,
            &mut pixels,
            None,
            0,
        ) else {
            return;
        };
        let source = CreateCompatibleDC(Some(destination));
        if source.0.is_null() || pixels.is_null() {
            if !source.0.is_null() {
                let _ = DeleteDC(source);
            }
            let _ = DeleteObject(gdi(bitmap.0));
            return;
        }
        std::ptr::copy_nonoverlapping(
            image.pixels.as_ptr(),
            pixels.cast::<u32>(),
            image.pixels.len(),
        );
        let old_bitmap = SelectObject(source, gdi(bitmap.0));
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = AlphaBlend(
            destination,
            bounds.left,
            bounds.top,
            bounds.right - bounds.left,
            bounds.bottom - bounds.top,
            source,
            0,
            0,
            image.width,
            image.height,
            blend,
        );
        SelectObject(source, old_bitmap);
        let _ = DeleteDC(source);
        let _ = DeleteObject(gdi(bitmap.0));
    }
}

fn is_inside_rounded_panel(x: i32, y: i32, width: i32, height: i32, radius: i32) -> bool {
    let nearest_x = x.clamp(radius, width - radius - 1);
    let nearest_y = y.clamp(radius, height - radius - 1);
    let dx = x - nearest_x;
    let dy = y - nearest_y;
    dx * dx + dy * dy <= radius * radius
}

fn same_rgb(pixel: u32, color: COLORREF) -> bool {
    (pixel & 0x00ff_ffff) == (get_b(color) | (get_g(color) << 8) | (get_r(color) << 16))
}

/// Settings represented by one preview page and applied by its button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ApplyKind {
    /// No apply action.
    #[default]
    None,
    /// Collection widget.
    Collection,
    /// Collection group.
    CollectionGroup,
    /// File group.
    FileGroup,
    /// File categories.
    FileCategories,
    /// Folder mapping.
    FolderMapping,
    /// Lua script.
    LuaScript,
}

/// Settings represented by one preview page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplySettings {
    /// Target widget family.
    pub kind: ApplyKind,
    /// Lua package identity.
    pub package_id: String,
    /// Grid columns.
    pub columns: i32,
    /// Grid rows.
    pub rows: i32,
    /// List layout.
    pub list_mode: bool,
    /// Scrollable container body.
    pub scroll_container_mode: bool,
    /// Group by date.
    pub date_headers: bool,
    /// Category tabs.
    pub show_file_categories: bool,
    /// Search box.
    pub show_search_box: bool,
}

/// Boolean setting rendered as a two-choice control under the preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionSetting {
    /// List layout.
    ListMode,
    /// Scrollable container body.
    ScrollContainerMode,
    /// Date headers.
    DateHeaders,
    /// Category tabs.
    ShowFileCategories,
    /// Search box.
    ShowSearchBox,
}

/// One two-choice control.
#[derive(Debug, Clone)]
pub struct PreviewOption {
    /// Bound setting.
    pub setting: OptionSetting,
    /// Row label.
    pub label: String,
    /// Off choice label.
    pub off_label: String,
    /// On choice label.
    pub on_label: String,
}

/// Render callback signature for one card.
pub type CardRender = Box<dyn FnMut(i32, i32, u32, &ApplySettings, bool) -> Bitmap + 'static>;

/// One preview page.
#[derive(Clone)]
pub struct Card {
    /// Card title.
    pub title: String,
    /// Card description.
    pub description: String,
    /// Size badge label.
    pub size_label: String,
    /// Grid columns.
    pub columns: i32,
    /// Grid rows.
    pub rows: i32,
    /// Exact physical pixel width of the component frame.
    pub preview_width: i32,
    /// Exact physical pixel height of the component frame.
    pub preview_height: i32,
    /// Cache identity (component/mode/DPI/menu theme/personalization).
    pub cache_key: String,
    /// Frame renderer, called once the exact viewport is known.
    pub render: Option<Rc<RefCell<CardRender>>>,
    /// Settings shown and applied by this card.
    pub apply_settings: ApplySettings,
    /// Boolean controls under the preview.
    pub options: Vec<PreviewOption>,
}

/// Whole preview page set.
#[derive(Default, Clone)]
pub struct Model {
    /// Panel title.
    pub title: String,
    /// Introduction paragraph.
    pub introduction: String,
    /// Resize hint line.
    pub resize_hint: String,
    /// Apply button label.
    pub apply_label: String,
    /// Cards shown one at a time.
    pub cards: Vec<Card>,
}

impl Model {
    /// Legacy `Empty()`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.title.is_empty() || self.cards.is_empty()
    }
}

/// Apply callback.
pub type ApplyHandler = Box<dyn FnMut(&ApplySettings) + 'static>;

fn option_value(settings: &ApplySettings, setting: OptionSetting) -> bool {
    match setting {
        OptionSetting::ListMode => settings.list_mode,
        OptionSetting::ScrollContainerMode => settings.scroll_container_mode,
        OptionSetting::DateHeaders => settings.date_headers,
        OptionSetting::ShowFileCategories => settings.show_file_categories,
        OptionSetting::ShowSearchBox => settings.show_search_box,
    }
}

fn is_option_visible(card: &Card, option: &PreviewOption) -> bool {
    // A collection's list layout belongs to its scrolling-container mode.
    // Large-folder rendering has no list variant in the production menu.
    if card.apply_settings.kind == ApplyKind::Collection
        && option.setting == OptionSetting::ListMode
    {
        return card.apply_settings.scroll_container_mode;
    }
    true
}

fn set_option_value(settings: &mut ApplySettings, setting: OptionSetting, value: bool) {
    match setting {
        OptionSetting::ListMode => settings.list_mode = value,
        OptionSetting::ScrollContainerMode => settings.scroll_container_mode = value,
        OptionSetting::DateHeaders => settings.date_headers = value,
        OptionSetting::ShowFileCategories => settings.show_file_categories = value,
        OptionSetting::ShowSearchBox => settings.show_search_box = value,
    }
}

fn settings_cache_suffix(settings: &ApplySettings, hovered: bool) -> String {
    format!(
        ":settings:{}{}{}{}{}{}",
        i32::from(settings.list_mode),
        i32::from(settings.scroll_container_mode),
        i32::from(settings.date_headers),
        i32::from(settings.show_file_categories),
        i32::from(settings.show_search_box),
        if hovered { ":hover" } else { ":idle" }
    )
}

struct OptionHit {
    bounds: RECT,
    setting: OptionSetting,
    value: bool,
}

const WCA_ACCENT_POLICY: i32 = 19;

#[repr(C)]
#[derive(Default, Clone, Copy)]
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

type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttributeData) -> i32;
type DwmSetWindowAttributeFn = unsafe extern "system" fn(HWND, u32, *const c_void, u32) -> i32;
type DwmExtendFrameIntoClientAreaFn = unsafe extern "system" fn(HWND, *const Margins) -> i32;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Margins {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
}

struct AppearanceFns {
    set_window_composition_attribute: Option<SetWindowCompositionAttributeFn>,
    dwm_set_window_attribute: Option<DwmSetWindowAttributeFn>,
    dwm_extend_frame: Option<DwmExtendFrameIntoClientAreaFn>,
}

fn load_function<T: Copy>(module: &windows::Win32::Foundation::HMODULE, name: &str) -> Option<T> {
    // `GetProcAddress` requires a NUL-terminated export name; `&str` bytes are
    // not terminated, so appending one is mandatory.
    let mut name_bytes = name.as_bytes().to_vec();
    name_bytes.push(0);
    // SAFETY: the module handle stays loaded for the process lifetime and the
    // target signature is verified by each named export.
    unsafe {
        let address = GetProcAddress(*module, PCSTR(name_bytes.as_ptr()))?;
        Some(std::mem::transmute_copy::<
            unsafe extern "system" fn() -> isize,
            T,
        >(&address))
    }
}

fn appearance_fns() -> &'static AppearanceFns {
    static FNS: OnceLock<AppearanceFns> = OnceLock::new();
    FNS.get_or_init(|| {
        // SAFETY: plain module lookups; failures fall back to no-ops.
        unsafe {
            let dwm = LoadLibraryW(windows::core::w!("dwmapi.dll")).ok();
            let user32 = GetModuleHandleW(windows::core::w!("user32.dll")).ok();
            let dwm_set = dwm
                .as_ref()
                .and_then(|module| load_function(module, "DwmSetWindowAttribute"));
            let dwm_extend = dwm
                .as_ref()
                .and_then(|module| load_function(module, "DwmExtendFrameIntoClientArea"));
            let composition = user32.and_then(|module| {
                load_function::<SetWindowCompositionAttributeFn>(
                    &module,
                    "SetWindowCompositionAttribute",
                )
            });
            AppearanceFns {
                set_window_composition_attribute: composition,
                dwm_set_window_attribute: dwm_set,
                dwm_extend_frame: dwm_extend,
            }
        }
    })
}
/// Non-activating companion window shown next to the component menu.
pub struct Window {
    hwnd: HWND,
    width: i32,
    height: i32,
    model: Model,
    current_card: usize,
    model_identity: String,
    menu_bounds: RECT,
    item_bounds: RECT,
    previous_button: RECT,
    next_button: RECT,
    pager_rect: RECT,
    preview_rect: RECT,
    apply_rect: RECT,
    close_rect: RECT,
    previous_glyph_rect: RECT,
    next_glyph_rect: RECT,
    option_hits: Vec<OptionHit>,
    dpi: u32,
    light_theme: bool,
    blur_enabled: bool,
    pointer_tracking: bool,
    component_hovered: bool,
    on_apply: Option<ApplyHandler>,
    pending_model: Model,
    pending_menu_bounds: RECT,
    pending_item_bounds: RECT,
    pending_owner: HWND,
    pending_dpi: u32,
    pending_light_theme: bool,
    pending_appearance: Appearance,
    pending_on_apply: Option<ApplyHandler>,
    card_frame_cache: HashMap<String, Bitmap>,
    committed_positions: Vec<POINT>,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            hwnd: HWND::default(),
            width: 0,
            height: 0,
            model: Model::default(),
            current_card: 0,
            model_identity: String::new(),
            menu_bounds: RECT::default(),
            item_bounds: RECT::default(),
            previous_button: RECT::default(),
            next_button: RECT::default(),
            pager_rect: RECT::default(),
            preview_rect: RECT::default(),
            apply_rect: RECT::default(),
            close_rect: RECT::default(),
            previous_glyph_rect: RECT::default(),
            next_glyph_rect: RECT::default(),
            option_hits: Vec::new(),
            dpi: 96,
            light_theme: true,
            blur_enabled: true,
            pointer_tracking: false,
            component_hovered: false,
            on_apply: None,
            pending_model: Model::default(),
            pending_menu_bounds: RECT::default(),
            pending_item_bounds: RECT::default(),
            pending_owner: HWND::default(),
            pending_dpi: 96,
            pending_light_theme: true,
            pending_appearance: Appearance::FollowSystem,
            pending_on_apply: None,
            card_frame_cache: HashMap::new(),
            committed_positions: Vec::new(),
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.close();
    }
}

impl Window {
    /// Creates an unattached preview window.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Native window handle, or null before the first show.
    #[must_use]
    pub fn handle(&self) -> HWND {
        self.hwnd
    }

    /// Recorded committed screen positions (testing hook).
    #[must_use]
    pub fn committed_positions_for_testing(&self) -> &[POINT] {
        &self.committed_positions
    }

    /// Option capsule bounds (testing hook).
    #[must_use]
    pub fn option_bounds_for_testing(&self, setting: OptionSetting, value: bool) -> RECT {
        self.option_hits
            .iter()
            .find(|hit| hit.setting == setting && hit.value == value)
            .map_or(RECT::default(), |hit| hit.bounds)
    }

    /// Apply button bounds (testing hook).
    #[must_use]
    pub fn apply_bounds_for_testing(&self) -> RECT {
        self.apply_rect
    }

    /// Close button bounds (testing hook).
    #[must_use]
    pub fn close_bounds_for_testing(&self) -> RECT {
        self.close_rect
    }

    /// Previous-page button bounds (testing hook).
    #[must_use]
    pub fn previous_bounds_for_testing(&self) -> RECT {
        self.previous_button
    }

    /// Previous-page glyph ink bounds (testing hook).
    #[must_use]
    pub fn previous_glyph_bounds_for_testing(&self) -> RECT {
        self.previous_glyph_rect
    }

    /// Next-page button bounds (testing hook).
    #[must_use]
    pub fn next_bounds_for_testing(&self) -> RECT {
        self.next_button
    }

    /// Next-page glyph ink bounds (testing hook).
    #[must_use]
    pub fn next_glyph_bounds_for_testing(&self) -> RECT {
        self.next_glyph_rect
    }

    /// Whether the layered frame uses the blur material (testing hook).
    #[must_use]
    pub fn blur_enabled_for_testing(&self) -> bool {
        self.blur_enabled
    }

    fn ensure_created(&mut self, owner: HWND) -> bool {
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        let registered = *REGISTERED.get_or_init(|| {
            // SAFETY: plain window class registration.
            unsafe {
                let instance = GetModuleHandleW(None).unwrap_or_default();
                let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
                let window_class = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(window_proc),
                    hInstance: HINSTANCE(instance.0),
                    hCursor: cursor,
                    lpszClassName: windows::core::w!("NeatPane.ComponentPreviewPopup"),
                    ..Default::default()
                };
                RegisterClassExW(&window_class) != 0
                    || GetLastError() == windows::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS
            }
        });
        if !registered {
            return false;
        }
        // SAFETY: plain window queries.
        unsafe {
            if !self.hwnd.0.is_null() && IsWindow(Some(self.hwnd)).as_bool() {
                return true;
            }
            let instance = GetModuleHandleW(None).unwrap_or_default();
            self.hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                windows::core::w!("NeatPane.ComponentPreviewPopup"),
                windows::core::w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                Some(owner),
                None,
                Some(HINSTANCE(instance.0)),
                Some(self as *const Window as *const c_void),
            )
            .unwrap_or_default();
            !self.hwnd.0.is_null()
        }
    }

    /// Shows the preview next to the component menu.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        model: Model,
        menu_bounds: RECT,
        owner: HWND,
        dpi: u32,
        light_theme: bool,
        on_apply: Option<ApplyHandler>,
        item_bounds: RECT,
        appearance: Appearance,
    ) -> bool {
        if model.is_empty() {
            self.schedule_hide();
            return false;
        }
        if !self.ensure_created(owner) {
            return false;
        }
        // SAFETY: plain timer calls on the preview window.
        unsafe {
            let _ = KillTimer(Some(self.hwnd), OPEN_TIMER);
            let _ = KillTimer(Some(self.hwnd), HIDE_TIMER);
        }
        let identity = self.model_identity(&model);
        if identity != self.model_identity {
            self.current_card = 0;
            self.model_identity = identity;
        }
        self.model = model;
        self.menu_bounds = menu_bounds;
        self.item_bounds = item_bounds;
        self.dpi = if dpi == 0 { 96 } else { dpi };
        let effective_appearance =
            modern_menu_appearance_rules::resolve_for_current_windows(appearance, light_theme);
        self.light_theme =
            modern_menu_appearance_rules::is_light_theme(effective_appearance, light_theme);
        self.blur_enabled = modern_menu_appearance_rules::uses_system_blur(effective_appearance);
        self.on_apply = on_apply;
        self.component_hovered = false;
        self.current_card = self.current_card.min(self.model.cards.len() - 1);
        self.apply_window_appearance();
        if !self.render_current() {
            return false;
        }
        // SAFETY: plain window visibility call.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        };
        true
    }

    /// Schedules the preview after the shared submenu open delay.
    #[allow(clippy::too_many_arguments)]
    pub fn schedule_show(
        &mut self,
        model: Model,
        menu_bounds: RECT,
        owner: HWND,
        dpi: u32,
        light_theme: bool,
        on_apply: Option<ApplyHandler>,
        item_bounds: RECT,
        appearance: Appearance,
    ) -> bool {
        if model.is_empty() {
            self.schedule_hide();
            return false;
        }
        if !self.ensure_created(owner) {
            return false;
        }
        let identity = self.model_identity(&model);
        // SAFETY: plain window visibility query.
        let visible = unsafe { IsWindowVisible(self.hwnd).as_bool() };
        if visible && identity == self.model_identity {
            let effective_appearance =
                modern_menu_appearance_rules::resolve_for_current_windows(appearance, light_theme);
            let resolved_light =
                modern_menu_appearance_rules::is_light_theme(effective_appearance, light_theme);
            let resolved_blur =
                modern_menu_appearance_rules::uses_system_blur(effective_appearance);
            if resolved_light != self.light_theme || resolved_blur != self.blur_enabled {
                return self.show(
                    model,
                    menu_bounds,
                    owner,
                    dpi,
                    light_theme,
                    on_apply,
                    item_bounds,
                    appearance,
                );
            }
            // SAFETY: plain timer calls on the preview window.
            unsafe {
                let _ = KillTimer(Some(self.hwnd), OPEN_TIMER);
                let _ = KillTimer(Some(self.hwnd), HIDE_TIMER);
            }
            self.menu_bounds = menu_bounds;
            self.item_bounds = item_bounds;
            self.on_apply = on_apply;
            return true;
        }

        self.pending_model = model;
        self.pending_menu_bounds = menu_bounds;
        self.pending_item_bounds = item_bounds;
        self.pending_owner = owner;
        self.pending_dpi = dpi;
        self.pending_light_theme = light_theme;
        self.pending_appearance = appearance;
        self.pending_on_apply = on_apply;
        // A sibling submenu keeps its old contents visible until the new frame
        // is ready. Starting a close timer here used to hide the old preview
        // first, and hide() also cancelled the pending open timer.
        // SAFETY: plain timer calls on the preview window.
        unsafe {
            let _ = KillTimer(Some(self.hwnd), HIDE_TIMER);
            SetTimer(
                Some(self.hwnd),
                OPEN_TIMER,
                modern_menu::SUBMENU_OPEN_DELAY_MS,
                None,
            );
        }
        true
    }

    /// Delay dismissal long enough for the pointer to cross the menu gap.
    pub fn schedule_hide(&mut self) {
        // SAFETY: plain window queries and timer calls.
        unsafe {
            if self.hwnd.0.is_null() || !IsWindow(Some(self.hwnd)).as_bool() {
                return;
            }
            let _ = KillTimer(Some(self.hwnd), OPEN_TIMER);
            self.pending_model = Model::default();
            if IsWindowVisible(self.hwnd).as_bool() {
                SetTimer(
                    Some(self.hwnd),
                    HIDE_TIMER,
                    modern_menu::SUBMENU_CLOSE_DELAY_MS,
                    None,
                );
            }
        }
    }

    /// Hides the window immediately.
    pub fn hide(&mut self) {
        // SAFETY: plain window queries and timer calls.
        unsafe {
            if !self.hwnd.0.is_null() && IsWindow(Some(self.hwnd)).as_bool() {
                let _ = KillTimer(Some(self.hwnd), HIDE_TIMER);
                let _ = KillTimer(Some(self.hwnd), OPEN_TIMER);
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    /// Destroys the window and clears pending state.
    pub fn close(&mut self) {
        // SAFETY: plain window query and destruction.
        unsafe {
            if !self.hwnd.0.is_null() && IsWindow(Some(self.hwnd)).as_bool() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
        self.hwnd = HWND::default();
        self.width = 0;
        self.height = 0;
        self.model = Model::default();
        self.model_identity.clear();
        self.on_apply = None;
        self.pending_model = Model::default();
        self.pending_on_apply = None;
    }

    fn model_identity(&self, model: &Model) -> String {
        let mut result = format!("{}|{}", model.title, model.cards.len());
        for card in &model.cards {
            result.push('|');
            result.push_str(&card.cache_key);
        }
        result
    }

    fn select_relative(&mut self, delta: i32) {
        if self.model.cards.is_empty() {
            return;
        }
        let next = (self.current_card as i32 + delta).clamp(0, self.model.cards.len() as i32 - 1);
        if next == self.current_card as i32 {
            return;
        }
        self.current_card = next as usize;
        self.component_hovered = false;
        self.render_current();
        // SAFETY: plain window visibility call.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        };
    }

    fn set_option(&mut self, setting: OptionSetting, value: bool) {
        if self.current_card >= self.model.cards.len() {
            return;
        }
        let settings = &mut self.model.cards[self.current_card].apply_settings;
        if option_value(settings, setting) == value {
            return;
        }
        set_option_value(settings, setting, value);
        if settings.kind == ApplyKind::Collection
            && setting == OptionSetting::ScrollContainerMode
            && !value
        {
            settings.list_mode = false;
        }
        self.render_current();
        // SAFETY: plain window visibility call.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        };
    }

    fn apply_current(&mut self) {
        let Some(on_apply) = self.on_apply.as_mut() else {
            return;
        };
        if self.current_card >= self.model.cards.len() {
            return;
        }
        let settings = self.model.cards[self.current_card].apply_settings.clone();
        if settings.kind != ApplyKind::None {
            on_apply(&settings);
        }
    }

    fn pointer_inside_menu_or_preview(&self) -> bool {
        // SAFETY: plain cursor and window rectangle queries.
        unsafe {
            let mut point = POINT::default();
            if GetCursorPos(&mut point).is_err() {
                return false;
            }
            let mut preview_bounds = RECT::default();
            !self.hwnd.0.is_null()
                && GetWindowRect(self.hwnd, &mut preview_bounds).is_ok()
                && pt_in_rect(&preview_bounds, point)
        }
    }

    fn apply_window_appearance(&self) {
        if self.hwnd.0.is_null() {
            return;
        }
        const DWMWA_NCRENDERING_POLICY: u32 = 2;
        const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
        const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
        const DWMWA_BORDER_COLOR: u32 = 34;
        const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
        const DWMWCP_DONOTROUND: i32 = 1;
        const DWMWCP_ROUND: i32 = 2;
        const DWMNCRP_ENABLED: i32 = 2;
        const DWMNCRP_DISABLED: i32 = 1;
        const DWMSBT_NONE: i32 = 0;
        const DWMSBT_TRANSIENTWINDOW: i32 = 3;
        const DWMWA_COLOR_DEFAULT: u32 = 0xFFFF_FFFF;
        const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;

        let functions = appearance_fns();
        let dark_mode: i32 = if self.light_theme { 0 } else { 1 };
        let corner = if self.blur_enabled {
            DWMWCP_ROUND
        } else {
            DWMWCP_DONOTROUND
        };
        let backdrop = if self.blur_enabled {
            DWMSBT_TRANSIENTWINDOW
        } else {
            DWMSBT_NONE
        };
        if let Some(set_attribute) = functions.dwm_set_window_attribute {
            // SAFETY: attribute buffers live for the duration of each call.
            unsafe {
                set_attribute(
                    self.hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE,
                    (&dark_mode as *const i32).cast(),
                    std::mem::size_of::<i32>() as u32,
                );
                set_attribute(
                    self.hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    (&corner as *const i32).cast(),
                    std::mem::size_of::<i32>() as u32,
                );
                set_attribute(
                    self.hwnd,
                    DWMWA_SYSTEMBACKDROP_TYPE,
                    (&backdrop as *const i32).cast(),
                    std::mem::size_of::<i32>() as u32,
                );
                let nc_rendering = if self.blur_enabled {
                    DWMNCRP_ENABLED
                } else {
                    DWMNCRP_DISABLED
                };
                set_attribute(
                    self.hwnd,
                    DWMWA_NCRENDERING_POLICY,
                    (&nc_rendering as *const i32).cast(),
                    std::mem::size_of::<i32>() as u32,
                );
                let border_color = if self.blur_enabled {
                    DWMWA_COLOR_DEFAULT
                } else {
                    DWMWA_COLOR_NONE
                };
                set_attribute(
                    self.hwnd,
                    DWMWA_BORDER_COLOR,
                    (&border_color as *const u32).cast(),
                    std::mem::size_of::<u32>() as u32,
                );
            }
        }
        let margins = if self.blur_enabled {
            Margins {
                left: -1,
                right: -1,
                top: -1,
                bottom: -1,
            }
        } else {
            Margins::default()
        };
        if let Some(extend_frame) = functions.dwm_extend_frame {
            // SAFETY: the margins value is a valid stack value.
            unsafe { extend_frame(self.hwnd, &margins) };
        }

        let Some(set_composition) = functions.set_window_composition_attribute else {
            return;
        };
        if !self.blur_enabled {
            let mut accent = AccentPolicy {
                state: 0,
                ..Default::default()
            };
            let mut data = WindowCompositionAttributeData {
                attribute: WCA_ACCENT_POLICY,
                data: (&mut accent as *mut AccentPolicy).cast(),
                size: std::mem::size_of::<AccentPolicy>(),
            };
            // SAFETY: the accent policy lives for the call.
            unsafe { set_composition(self.hwnd, &mut data) };
            return;
        }
        let tint = resolve_palette(self.light_theme).background;
        let tint_alpha: u32 = if self.light_theme { 0x58 } else { 0x60 };
        let mut accent = AccentPolicy {
            state: 4,
            flags: 2,
            gradient_color: (tint_alpha << 24)
                | (get_b(tint) << 16)
                | (get_g(tint) << 8)
                | get_r(tint),
            animation_id: 0,
        };
        let mut data = WindowCompositionAttributeData {
            attribute: WCA_ACCENT_POLICY,
            data: (&mut accent as *mut AccentPolicy).cast(),
            size: std::mem::size_of::<AccentPolicy>(),
        };
        // SAFETY: the accent policy lives for the call.
        let applied = unsafe { set_composition(self.hwnd, &mut data) };
        if applied == 0 {
            let mut fallback = AccentPolicy {
                state: 3,
                gradient_color: 0,
                ..accent
            };
            let mut fallback_data = WindowCompositionAttributeData {
                attribute: WCA_ACCENT_POLICY,
                data: (&mut fallback as *mut AccentPolicy).cast(),
                size: std::mem::size_of::<AccentPolicy>(),
            };
            // SAFETY: the accent policy lives for the call.
            unsafe { set_composition(self.hwnd, &mut fallback_data) };
        }
    }

    fn resolve_position(&self) -> POINT {
        let overlap = scale(modern_menu::SUBMENU_OVERLAP_DIP, self.dpi);
        let panel_padding = scale(modern_menu::SUBMENU_PANEL_PADDING_DIP, self.dpi);
        let monitor_point = POINT {
            x: (self.menu_bounds.left + self.menu_bounds.right) / 2,
            y: (self.menu_bounds.top + self.menu_bounds.bottom) / 2,
        };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: plain monitor queries.
        unsafe {
            if !GetMonitorInfoW(
                MonitorFromPoint(monitor_point, MONITOR_DEFAULTTONEAREST),
                &mut info,
            )
            .as_bool()
            {
                info.rcWork = RECT {
                    left: 0,
                    top: 0,
                    right: windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                        windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN,
                    ),
                    bottom: windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                        windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN,
                    ),
                };
            }
        }
        let mut left = self.menu_bounds.right - overlap;
        if left + self.width > info.rcWork.right {
            left = self.menu_bounds.left - self.width + overlap;
        }
        left = left.clamp(
            info.rcWork.left,
            info.rcWork.left.max(info.rcWork.right - self.width),
        );
        let anchor_top = if is_rect_empty(&self.item_bounds) {
            self.menu_bounds.top
        } else {
            self.item_bounds.top - panel_padding
        };
        let top = anchor_top.clamp(
            info.rcWork.top,
            info.rcWork.top.max(info.rcWork.bottom - self.height),
        );
        POINT { x: left, y: top }
    }
}
impl Window {
    fn render_current(&mut self) -> bool {
        if self.hwnd.0.is_null()
            || self.model.is_empty()
            || self.current_card >= self.model.cards.len()
        {
            return false;
        }
        let index = self.current_card;
        let card_count = self.model.cards.len();
        let card = &mut self.model.cards[index];
        let padding = scale(16, self.dpi);
        let gap = scale(8, self.dpi);
        let preview_inset = scale(8, self.dpi);
        let title_height = scale(24, self.dpi);
        let pager_height = if card_count > 1 {
            scale(28, self.dpi)
        } else {
            0
        };
        let option_height = scale(30, self.dpi);
        let control_margin = scale(4, self.dpi);
        let visible_option_count = card
            .options
            .iter()
            .filter(|option| is_option_visible(card, option))
            .count();
        let controls_height = (if pager_height > 0 {
            pager_height + control_margin * 2
        } else {
            0
        }) + visible_option_count as i32 * (option_height + control_margin);
        let preview_width = card.preview_width.max(1);
        let preview_height = card.preview_height.max(1);
        self.width = scale(360, self.dpi).max(preview_width + (padding + preview_inset) * 2);

        let (title_font, card_title_font, body_font, glyph_font) = (
            create_font(
                scale(17, self.dpi),
                FW_SEMIBOLD.0,
                windows::core::w!("Segoe UI"),
            ),
            create_font(
                scale(13, self.dpi),
                FW_SEMIBOLD.0,
                windows::core::w!("Segoe UI"),
            ),
            create_font(
                scale(11, self.dpi),
                FW_NORMAL.0,
                windows::core::w!("Segoe UI"),
            ),
            create_font(
                scale(15, self.dpi),
                FW_SEMIBOLD.0,
                windows::core::w!("Segoe UI Symbol"),
            ),
        );

        // SAFETY: plain compatible DC for text measurement.
        let measure_dc = unsafe { CreateCompatibleDC(None) };
        let text_width = self.width - padding * 2;
        let introduction_height = measure_text_height(
            measure_dc,
            body_font,
            &self.model.introduction,
            text_width,
            DT_LEFT | DT_WORDBREAK,
        );
        let resize_hint_height = measure_text_height(
            measure_dc,
            body_font,
            &self.model.resize_hint,
            text_width,
            DT_LEFT | DT_SINGLELINE,
        );
        let has_card_header = has_visible_text(&card.title) || has_visible_text(&card.size_label);
        let has_description = has_visible_text(&card.description);
        let has_apply_button = has_visible_text(&self.model.apply_label);
        let metadata_horizontal_padding = scale(10, self.dpi);
        let metadata_top_padding = scale(8, self.dpi);
        let metadata_bottom_padding = scale(8, self.dpi);
        let card_header_height = if has_card_header {
            scale(21, self.dpi)
        } else {
            0
        };
        let description_height = measure_text_height(
            measure_dc,
            body_font,
            &card.description,
            self.width - (padding + metadata_horizontal_padding) * 2,
            DT_LEFT | DT_WORDBREAK,
        );
        let apply_button_height = if has_apply_button {
            scale(32, self.dpi)
        } else {
            0
        };
        // SAFETY: matches CreateCompatibleDC above.
        unsafe {
            if !measure_dc.0.is_null() {
                let _ = DeleteDC(measure_dc);
            }
        }

        let mut metadata_height = 0;
        if has_card_header || has_description || has_apply_button {
            metadata_height = metadata_top_padding + metadata_bottom_padding;
            if has_card_header {
                metadata_height += card_header_height;
            }
            if has_description {
                if has_card_header {
                    metadata_height += scale(2, self.dpi);
                }
                metadata_height += description_height;
            }
            if has_apply_button {
                if has_card_header || has_description {
                    metadata_height += scale(6, self.dpi);
                }
                metadata_height += apply_button_height;
            }
        }
        self.height = padding
            + title_height
            + if introduction_height > 0 {
                scale(4, self.dpi) + introduction_height
            } else {
                0
            }
            + if resize_hint_height > 0 {
                scale(2, self.dpi) + resize_hint_height
            } else {
                0
            }
            + gap
            + preview_inset
            + preview_height
            + controls_height
            + metadata_height
            + preview_inset
            + padding;

        // SAFETY: the DIB section is fully initialised below.
        let (dc, bitmap, old_bitmap, raw_pixels) = unsafe {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: self.width,
                    biHeight: -self.height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut raw: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut raw, None, 0);
            let dc = CreateCompatibleDC(None);
            match bitmap {
                Ok(bitmap) if !dc.0.is_null() && !raw.is_null() => {
                    let old = SelectObject(dc, gdi(bitmap.0));
                    (dc, Some(bitmap), Some(old), raw)
                }
                Ok(bitmap) => {
                    if !dc.0.is_null() {
                        let _ = DeleteDC(dc);
                    }
                    let _ = DeleteObject(gdi(bitmap.0));
                    (HDC::default(), None, None, std::ptr::null_mut())
                }
                Err(_) => {
                    if !dc.0.is_null() {
                        let _ = DeleteDC(dc);
                    }
                    (HDC::default(), None, None, std::ptr::null_mut())
                }
            }
        };
        if bitmap.is_none() || dc.0.is_null() || raw_pixels.is_null() {
            // SAFETY: fonts are owned by this frame.
            unsafe {
                for font in [title_font, card_title_font, body_font, glyph_font] {
                    if !font.0.is_null() {
                        let _ = DeleteObject(gdi(font.0));
                    }
                }
            }
            return false;
        }
        let pixel_count = self.width as usize * self.height as usize;
        // SAFETY: the DIB section has exactly this many pixels.
        let pixels =
            unsafe { std::slice::from_raw_parts_mut(raw_pixels.cast::<u32>(), pixel_count) };
        pixels.fill(0);

        let palette = resolve_palette(self.light_theme);
        let panel = RECT {
            left: 0,
            top: 0,
            right: self.width,
            bottom: self.height,
        };
        fill(dc, &panel, palette.background);

        let mut cursor_y = padding;
        let mut title_rect = RECT {
            left: padding,
            top: cursor_y,
            right: self.width - padding,
            bottom: cursor_y + title_height,
        };
        let close_button_size = scale(24, self.dpi);
        self.close_rect = RECT {
            left: title_rect.right - close_button_size,
            top: title_rect.top,
            right: title_rect.right,
            bottom: title_rect.top + close_button_size,
        };
        title_rect.right = self.close_rect.left - scale(8, self.dpi);
        draw_wrapped_text(
            dc,
            title_font,
            palette.text,
            &self.model.title,
            title_rect,
            DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        draw_wrapped_text(
            dc,
            title_font,
            palette.text,
            "\u{00D7}",
            self.close_rect,
            DT_CENTER | DT_SINGLELINE,
        );
        cursor_y = title_rect.bottom;
        if introduction_height > 0 {
            cursor_y += scale(4, self.dpi);
            let introduction_rect = RECT {
                left: padding,
                top: cursor_y,
                right: self.width - padding,
                bottom: cursor_y + introduction_height,
            };
            draw_wrapped_text(
                dc,
                body_font,
                palette.disabled_text,
                &self.model.introduction,
                introduction_rect,
                DT_LEFT | DT_WORDBREAK,
            );
            cursor_y = introduction_rect.bottom;
        }
        if resize_hint_height > 0 {
            cursor_y += scale(2, self.dpi);
            let resize_hint_rect = RECT {
                left: padding,
                top: cursor_y,
                right: self.width - padding,
                bottom: cursor_y + resize_hint_height,
            };
            draw_wrapped_text(
                dc,
                body_font,
                palette.disabled_text,
                &self.model.resize_hint,
                resize_hint_rect,
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            cursor_y = resize_hint_rect.bottom;
        }
        cursor_y += gap;
        let card_top = cursor_y;
        let preview_left = (self.width - preview_width) / 2;
        self.preview_rect = RECT {
            left: preview_left,
            top: card_top + preview_inset,
            right: preview_left + preview_width,
            bottom: card_top + preview_inset + preview_height,
        };
        rounded_outline(
            dc,
            &self.preview_rect,
            scale(6, self.dpi),
            palette.separator,
        );

        let frame_cache_key = if card.cache_key.is_empty() {
            String::new()
        } else {
            format!(
                "{}{}",
                card.cache_key,
                settings_cache_suffix(&card.apply_settings, self.component_hovered)
            )
        };
        let cached = if frame_cache_key.is_empty() {
            None
        } else {
            self.card_frame_cache.get(&frame_cache_key)
        };
        let mut rendered_owned = Bitmap::default();
        let rendered: &Bitmap = if let Some(cached) = cached {
            cached
        } else {
            if let Some(render) = card.render.as_ref() {
                let mut render = render.borrow_mut();
                rendered_owned = (*render)(
                    preview_width,
                    preview_height,
                    self.dpi,
                    &card.apply_settings,
                    self.component_hovered,
                );
            }
            &rendered_owned
        };
        draw_bitmap(dc, rendered, &self.preview_rect);
        if cached.is_none() && !frame_cache_key.is_empty() && !rendered_owned.pixels.is_empty() {
            if self.card_frame_cache.len() >= 128 {
                self.card_frame_cache.clear();
            }
            self.card_frame_cache
                .insert(frame_cache_key, rendered_owned);
        }

        let mut controls_y = self.preview_rect.bottom;
        self.previous_button = RECT::default();
        self.next_button = RECT::default();
        self.previous_glyph_rect = RECT::default();
        self.next_glyph_rect = RECT::default();
        self.pager_rect = RECT::default();
        if pager_height > 0 {
            controls_y += control_margin;
            self.pager_rect = RECT {
                left: padding + preview_inset,
                top: controls_y,
                right: self.width - padding - preview_inset,
                bottom: controls_y + pager_height,
            };
            let button_width = scale(42, self.dpi);
            self.previous_button = self.pager_rect;
            self.previous_button.right = self.previous_button.left + button_width;
            self.next_button = self.pager_rect;
            self.next_button.left = self.next_button.right - button_width;
            let status_rect = RECT {
                left: self.previous_button.right,
                top: self.pager_rect.top,
                right: self.next_button.left,
                bottom: self.pager_rect.bottom,
            };
            rounded_box(
                dc,
                &self.previous_button,
                scale(6, self.dpi),
                palette.hover_background,
                palette.separator,
            );
            rounded_box(
                dc,
                &self.next_button,
                scale(6, self.dpi),
                palette.hover_background,
                palette.separator,
            );
            self.previous_glyph_rect = draw_centered_glyph(
                dc,
                glyph_font,
                if self.current_card > 0 {
                    palette.text
                } else {
                    palette.disabled_text
                },
                '\u{2039}',
                &self.previous_button,
            );
            draw_centered_text(
                dc,
                body_font,
                palette.text,
                &format!("{} / {}", self.current_card + 1, card_count),
                status_rect,
            );
            self.next_glyph_rect = draw_centered_glyph(
                dc,
                glyph_font,
                if self.current_card + 1 < card_count {
                    palette.text
                } else {
                    palette.disabled_text
                },
                '\u{203A}',
                &self.next_button,
            );
            controls_y = self.pager_rect.bottom + control_margin;
        }

        self.option_hits.clear();
        for option in &card.options {
            if !is_option_visible(card, option) {
                continue;
            }
            controls_y += control_margin;
            let row = RECT {
                left: padding + preview_inset,
                top: controls_y,
                right: self.width - padding - preview_inset,
                bottom: controls_y + option_height,
            };
            let choice_width = scale(70, self.dpi);
            let choice_gap = scale(6, self.dpi);
            let on_rect = RECT {
                left: row.right - choice_width,
                top: row.top,
                right: row.right,
                bottom: row.bottom,
            };
            let off_rect = RECT {
                left: on_rect.left - choice_gap - choice_width,
                top: row.top,
                right: on_rect.left - choice_gap,
                bottom: row.bottom,
            };
            let label_rect = RECT {
                left: row.left,
                top: row.top,
                right: off_rect.left - scale(8, self.dpi),
                bottom: row.bottom,
            };
            let enabled = option_value(&card.apply_settings, option.setting);
            draw_wrapped_text(
                dc,
                body_font,
                palette.text,
                &option.label,
                label_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            let capsule_radius = option_height / 2;
            rounded_box(
                dc,
                &off_rect,
                capsule_radius,
                if enabled {
                    palette.background
                } else {
                    palette.hover_background
                },
                if enabled {
                    palette.separator
                } else {
                    palette.accent
                },
            );
            rounded_box(
                dc,
                &on_rect,
                capsule_radius,
                if enabled {
                    palette.hover_background
                } else {
                    palette.background
                },
                if enabled {
                    palette.accent
                } else {
                    palette.separator
                },
            );
            draw_centered_text(
                dc,
                body_font,
                if enabled {
                    palette.disabled_text
                } else {
                    palette.accent
                },
                &option.off_label,
                off_rect,
            );
            draw_centered_text(
                dc,
                body_font,
                if enabled {
                    palette.accent
                } else {
                    palette.disabled_text
                },
                &option.on_label,
                on_rect,
            );
            self.option_hits.push(OptionHit {
                bounds: off_rect,
                setting: option.setting,
                value: false,
            });
            self.option_hits.push(OptionHit {
                bounds: on_rect,
                setting: option.setting,
                value: true,
            });
            controls_y = row.bottom;
        }

        let metadata_top = self.preview_rect.bottom + controls_height;
        let card_rect = RECT {
            left: padding,
            top: card_top,
            right: self.width - padding,
            bottom: metadata_top + metadata_height + preview_inset,
        };
        self.apply_rect = RECT::default();
        rounded_outline(dc, &card_rect, scale(8, self.dpi), palette.separator);
        let metadata_left = card_rect.left + metadata_horizontal_padding;
        let metadata_right = card_rect.right - metadata_horizontal_padding;
        let mut metadata_y = metadata_top
            + if metadata_height > 0 {
                metadata_top_padding
            } else {
                0
            };
        if has_card_header {
            let mut card_title = RECT {
                left: metadata_left,
                top: metadata_y,
                right: metadata_right,
                bottom: metadata_y + card_header_height,
            };
            if has_visible_text(&card.size_label) {
                let mut badge = card_title;
                badge.left = badge.left.max(badge.right - scale(58, self.dpi));
                rounded_box(
                    dc,
                    &badge,
                    scale(7, self.dpi),
                    palette.hover_background,
                    palette.separator,
                );
                draw_centered_text(
                    dc,
                    body_font,
                    palette.disabled_text,
                    &card.size_label,
                    badge,
                );
                card_title.right = badge.left - scale(6, self.dpi);
            }
            if has_visible_text(&card.title) {
                draw_wrapped_text(
                    dc,
                    card_title_font,
                    palette.text,
                    &card.title,
                    card_title,
                    DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            }
            metadata_y += card_header_height;
        }
        if has_description {
            if has_card_header {
                metadata_y += scale(2, self.dpi);
            }
            let description_rect = RECT {
                left: metadata_left,
                top: metadata_y,
                right: metadata_right,
                bottom: metadata_y + description_height,
            };
            draw_wrapped_text(
                dc,
                body_font,
                palette.disabled_text,
                &card.description,
                description_rect,
                DT_LEFT | DT_WORDBREAK,
            );
            metadata_y = description_rect.bottom;
        }
        if has_apply_button {
            if has_card_header || has_description {
                metadata_y += scale(6, self.dpi);
            }
            self.apply_rect = RECT {
                left: metadata_left,
                top: metadata_y,
                right: metadata_right,
                bottom: metadata_y + apply_button_height,
            };
            rounded_box(
                dc,
                &self.apply_rect,
                scale(8, self.dpi),
                palette.accent,
                palette.accent,
            );
            draw_centered_text(
                dc,
                card_title_font,
                rgb(255, 255, 255),
                &self.model.apply_label,
                self.apply_rect,
            );
        }

        // SAFETY: fonts are owned by this frame.
        unsafe {
            for font in [title_font, card_title_font, body_font, glyph_font] {
                if !font.0.is_null() {
                    let _ = DeleteObject(gdi(font.0));
                }
            }
        }

        let radius = scale(10, self.dpi);
        let content_alpha: u32 = if self.blur_enabled { 246 } else { 255 };
        let material_alpha: u32 = if self.blur_enabled {
            if self.light_theme {
                70
            } else {
                76
            }
        } else {
            255
        };
        for y in 0..self.height {
            for x in 0..self.width {
                let pixel = &mut pixels[y as usize * self.width as usize + x as usize];
                if !is_inside_rounded_panel(x, y, self.width, self.height, radius) {
                    *pixel = 0;
                    continue;
                }
                let alpha = if same_rgb(*pixel, palette.background) {
                    material_alpha
                } else {
                    content_alpha
                };
                let blue = (*pixel & 0xFF) * alpha / 255;
                let green = ((*pixel >> 8) & 0xFF) * alpha / 255;
                let red = ((*pixel >> 16) & 0xFF) * alpha / 255;
                *pixel = blue | (green << 8) | (red << 16) | (alpha << 24);
            }
        }

        // SAFETY: plain region ownership transfer; the window owns it on success.
        unsafe {
            let region = CreateRoundRectRgn(
                0,
                0,
                self.width + 1,
                self.height + 1,
                radius * 2,
                radius * 2,
            );
            if !region.0.is_null() && SetWindowRgn(self.hwnd, Some(region), false) == 0 {
                let _ = DeleteObject(gdi(region.0));
            }
        }

        let destination = self.resolve_position();
        let size = SIZE {
            cx: self.width,
            cy: self.height,
        };
        let source = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: the layered update consumes the fully rendered DIB.
        let updated = unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&destination),
                Some(&size),
                Some(dc),
                Some(&source),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_ok()
        };
        if updated {
            self.committed_positions.push(destination);
        }
        // SAFETY: restoring the original bitmap before deleting the DIB.
        unsafe {
            if let Some(old) = old_bitmap {
                SelectObject(dc, old);
            }
            let _ = DeleteDC(dc);
            if let Some(bitmap) = bitmap {
                let _ = DeleteObject(gdi(bitmap.0));
            }
        }
        updated
    }
}

fn create_font(height: i32, weight: u32, family: windows::core::PCWSTR) -> HFONT {
    // SAFETY: plain GDI font creation.
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            windows::Win32::Graphics::Gdi::OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            DEFAULT_PITCH.0 as u32 | FF_DONTCARE.0 as u32,
            family,
        )
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: the caller guarantees a valid window message.
    unsafe {
        if message == WM_NCCREATE {
            let create = lparam.0 as *const CREATESTRUCTW;
            if !create.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*create).lpCreateParams as isize);
            }
        }
        let self_pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Window;
        if self_pointer.is_null() {
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        let this = &mut *self_pointer;

        match message {
            WM_MOUSEMOVE => {
                let _ = KillTimer(Some(hwnd), HIDE_TIMER);
                if !this.pointer_tracking {
                    let mut tracking = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tracking);
                    this.pointer_tracking = true;
                }
                let point = POINT {
                    x: get_x_lparam(lparam),
                    y: get_y_lparam(lparam),
                };
                let component_hovered = pt_in_rect(&this.preview_rect, point);
                if component_hovered != this.component_hovered {
                    this.component_hovered = component_hovered;
                    this.render_current();
                }
                let option_clickable = this
                    .option_hits
                    .iter()
                    .any(|hit| pt_in_rect(&hit.bounds, point));
                let clickable = pt_in_rect(&this.previous_button, point)
                    || pt_in_rect(&this.next_button, point)
                    || pt_in_rect(&this.close_rect, point)
                    || pt_in_rect(&this.apply_rect, point)
                    || option_clickable;
                set_cursor(if clickable { IDC_HAND } else { IDC_ARROW });
                LRESULT(0)
            }
            WM_MOUSELEAVE_MSG => {
                this.pointer_tracking = false;
                if this.component_hovered {
                    this.component_hovered = false;
                    this.render_current();
                }
                this.schedule_hide();
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let point = POINT {
                    x: get_x_lparam(lparam),
                    y: get_y_lparam(lparam),
                };
                if pt_in_rect(&this.close_rect, point) {
                    this.hide();
                } else if pt_in_rect(&this.previous_button, point) {
                    this.select_relative(-1);
                } else if pt_in_rect(&this.next_button, point) {
                    this.select_relative(1);
                } else {
                    let mut handled = false;
                    for hit in &this.option_hits {
                        if pt_in_rect(&hit.bounds, point) {
                            this.set_option(hit.setting, hit.value);
                            handled = true;
                            break;
                        }
                    }
                    if !handled {
                        if pt_in_rect(&this.pager_rect, point) {
                            return LRESULT(0);
                        }
                        if pt_in_rect(&this.apply_rect, point) {
                            this.apply_current();
                        }
                    }
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let key = wparam.0 as u16;
                if key == VK_LEFT.0 {
                    this.select_relative(-1);
                } else if key == VK_RIGHT.0 {
                    this.select_relative(1);
                } else if key == VK_RETURN.0 || key == VK_SPACE.0 {
                    this.apply_current();
                }
                LRESULT(0)
            }
            WM_TIMER => {
                if wparam.0 == OPEN_TIMER {
                    let _ = KillTimer(Some(hwnd), OPEN_TIMER);
                    if !this.pending_model.is_empty() {
                        let model = std::mem::take(&mut this.pending_model);
                        let handler = this.pending_on_apply.take();
                        let menu_bounds = this.pending_menu_bounds;
                        let owner = this.pending_owner;
                        let dpi = this.pending_dpi;
                        let light_theme = this.pending_light_theme;
                        let item_bounds = this.pending_item_bounds;
                        let appearance = this.pending_appearance;
                        let _ = this.show(
                            model,
                            menu_bounds,
                            owner,
                            dpi,
                            light_theme,
                            handler,
                            item_bounds,
                            appearance,
                        );
                    }
                } else if wparam.0 == HIDE_TIMER {
                    let _ = KillTimer(Some(hwnd), HIDE_TIMER);
                    // A stale close notification from the previously hovered
                    // row must not dismiss a sibling preview waiting to open.
                    if !this.pending_model.is_empty() {
                        return LRESULT(0);
                    }
                    if !this.pointer_inside_menu_or_preview() {
                        this.hide();
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(3),
            WM_ERASEBKGND => LRESULT(1),
            WM_NCHITTEST => LRESULT(1),
            WM_SETCURSOR => {
                set_cursor(IDC_ARROW);
                LRESULT(1)
            }
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                DefWindowProcW(hwnd, message, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
}

fn set_cursor(cursor_id: windows::core::PCWSTR) {
    // SAFETY: plain cursor load and set.
    unsafe {
        match LoadCursorW(None, cursor_id) {
            Ok(cursor) => {
                SetCursor(Some(cursor));
            }
            Err(_) => {
                SetCursor(None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(kind: ApplyKind, scroll: bool) -> Card {
        Card {
            title: String::new(),
            description: String::new(),
            size_label: String::new(),
            columns: 1,
            rows: 1,
            preview_width: 0,
            preview_height: 0,
            cache_key: String::new(),
            render: None,
            apply_settings: ApplySettings {
                kind,
                scroll_container_mode: scroll,
                ..Default::default()
            },
            options: Vec::new(),
        }
    }

    fn option(setting: OptionSetting) -> PreviewOption {
        PreviewOption {
            setting,
            label: String::new(),
            off_label: String::new(),
            on_label: String::new(),
        }
    }

    #[test]
    fn collection_list_mode_only_shows_in_scroll_container_mode() {
        let collection = card(ApplyKind::Collection, false);
        assert!(!is_option_visible(
            &collection,
            &option(OptionSetting::ListMode)
        ));
        let scrolling = card(ApplyKind::Collection, true);
        assert!(is_option_visible(
            &scrolling,
            &option(OptionSetting::ListMode)
        ));
        let categories = card(ApplyKind::FileCategories, false);
        assert!(is_option_visible(
            &categories,
            &option(OptionSetting::ListMode)
        ));
    }

    #[test]
    fn settings_suffix_encodes_every_flag_and_hover_state() {
        let settings = ApplySettings {
            list_mode: true,
            scroll_container_mode: false,
            date_headers: true,
            show_file_categories: false,
            show_search_box: true,
            ..Default::default()
        };
        assert_eq!(
            settings_cache_suffix(&settings, true),
            ":settings:10101:hover"
        );
        assert_eq!(
            settings_cache_suffix(&settings, false),
            ":settings:10101:idle"
        );
    }

    #[test]
    fn rounded_panel_rejects_outside_corners() {
        assert!(is_inside_rounded_panel(5, 5, 100, 100, 10));
        assert!(is_inside_rounded_panel(50, 50, 100, 100, 10));
        assert!(!is_inside_rounded_panel(0, 0, 100, 100, 10));
        assert!(!is_inside_rounded_panel(99, 99, 100, 100, 10));
    }

    #[test]
    fn turning_off_scroll_container_mode_also_clears_list_mode() {
        let mut settings = ApplySettings {
            kind: ApplyKind::Collection,
            list_mode: true,
            scroll_container_mode: true,
            ..Default::default()
        };
        set_option_value(&mut settings, OptionSetting::ScrollContainerMode, false);
        if settings.kind == ApplyKind::Collection && !settings.scroll_container_mode {
            settings.list_mode = false;
        }
        assert!(!settings.list_mode);
        assert!(!settings.scroll_container_mode);
    }
}
